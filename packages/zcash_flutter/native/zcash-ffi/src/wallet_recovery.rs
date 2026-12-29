/// Installed by the encrypted wallet's external schema migration.
pub const WALLET_RECOVERY_SCHEMA: &str = "
    CREATE TABLE ext_wallet_delivery (
        account BLOB NOT NULL,
        migration BLOB,
        step INTEGER,
        txid BLOB PRIMARY KEY NOT NULL CHECK(length(txid) = 32),
        raw BLOB,
        auth BLOB CHECK(length(auth) = 32),
        attempt BLOB UNIQUE CHECK(length(attempt) = 32),
        status TEXT NOT NULL DEFAULT 'unknown' CHECK(status IN ('unknown','accepted','refused')),
        CHECK((status='refused') = (raw IS NULL)),
        CHECK((status='refused') = (auth IS NULL)),
        CHECK((status='refused') = (attempt IS NULL)),
        CHECK((migration IS NULL) = (step IS NULL))
    );
    CREATE TABLE ext_wallet_proofs (
        account BLOB NOT NULL,
        migration BLOB NOT NULL,
        txid BLOB NOT NULL CHECK(length(txid)=32),
        height INTEGER NOT NULL CHECK(height BETWEEN 0 AND 4294967295),
        hash BLOB NOT NULL CHECK(length(hash)=32),
        PRIMARY KEY(account,migration,txid)
    );";

use crate::prover_shims::BuildRng;
use rusqlite::{Connection, OptionalExtension};
use uuid::Uuid;
use zcash_client_backend::data_api::{
    locking::LockOwner, wallet::extract_and_store_transaction_from_pczt,
};
use zcash_client_backend::data_api::{Account, WalletRead};
use zcash_client_sqlite::{
    error::SqliteClientError,
    pool_migration::{
        orchard_ironwood::{Error as StoreError, PoolMigrations},
        MigrationUuid,
    },
    util::SystemClock,
    AccountUuid, ReceivedNoteId, WalletDb,
};
use zcash_pool_migration::{
    engine::{
        self, MigrationState, MigrationTxState, PoolMigrationRead, PoolMigrationWrite, ProveOutcome,
    },
    satisfiability::{
        advance_migration, AdvanceConfig, DuenessTargets, ReorgSettleDepth, StepSatisfiability,
    },
    state::AdvanceStep,
    wallet::WalletMigrationProver,
};
use zcash_primitives::transaction::{Transaction, TxId};
use zcash_protocol::consensus::{BlockHeight, BranchId, Parameters};
use zcash_protocol::zip318::BlockSpacing;

/// Keep wallet contents and SQL errors out of application logs.
#[derive(Debug, PartialEq, Eq)]
pub enum RecoveryError {
    Storage,
    NotReady,
    /// The wallet checked the payment's inputs and cannot replay it on this chain.
    ReplayIneligible,
    Proving,
    Unresolved,
}

type Result<T> = std::result::Result<T, RecoveryError>;

impl From<rusqlite::Error> for RecoveryError {
    fn from(_: rusqlite::Error) -> Self {
        Self::Storage
    }
}
impl From<SqliteClientError> for RecoveryError {
    fn from(_: SqliteClientError) -> Self {
        Self::Storage
    }
}
impl From<StoreError> for RecoveryError {
    fn from(_: StoreError) -> Self {
        Self::Storage
    }
}

pub struct Recovery<'a, P> {
    conn: &'a mut Connection,
    params: P,
    account: AccountUuid,
}

impl<'a, P: Parameters + Copy> Recovery<'a, P> {
    pub fn open(conn: &'a mut Connection, params: P, account: AccountUuid) -> Result<Self> {
        // The top-level upstream commits cannot be nested in an outer
        // transaction. Keep the writer lock between them until close.
        conn.execute_batch(
            "PRAGMA foreign_keys=ON; PRAGMA locking_mode=EXCLUSIVE; BEGIN EXCLUSIVE; COMMIT;",
        )?;
        Ok(Self {
            conn,
            params,
            account,
        })
    }

    fn store(&mut self) -> Result<PoolMigrations<&mut Connection, P, SystemClock>> {
        Ok(PoolMigrations::for_account(
            self.params,
            SystemClock,
            &mut *self.conn,
            self.account,
        )?)
    }

    fn db(&mut self) -> WalletDb<&mut Connection, P, SystemClock, BuildRng> {
        WalletDb::from_connection(&mut *self.conn, self.params, SystemClock, BuildRng::os())
    }

    fn active(&mut self) -> Result<Uuid> {
        self.store()?
            .list_migrations()?
            .iter()
            .find(|m| !m.status().is_terminal())
            .map(|m| m.id().expose_uuid())
            .ok_or(RecoveryError::NotReady)
    }

    /// An unanswered attempt may still be mined. Cancel the plan together
    /// with classifying all these holds, including the ones the node did
    /// not acknowledge. Only proved steps that never left local storage
    /// release their locks when the engine persists a terminal state.
    pub fn cancel(&mut self) -> Result<MigrationState> {
        let migration = self.active()?;
        let mut state = self
            .store()?
            .get_migration()?
            .ok_or(RecoveryError::NotReady)?;
        let mut sent = Vec::new();
        for row in state.transactions() {
            if !matches!(row.state(), MigrationTxState::Proved) {
                continue;
            }
            let txid = row.txid().ok_or(RecoveryError::Unresolved)?;
            if self.conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM ext_wallet_delivery
                 WHERE account=? AND migration=? AND txid=? AND step=? AND status<>'refused')",
                (
                    self.account.expose_uuid(),
                    migration,
                    txid.as_ref(),
                    u32::from(row.id()),
                ),
                |r| r.get::<_, bool>(0),
            )? {
                sent.push(row.id());
            }
        }
        for id in sent {
            state.mark_broadcast(id);
        }
        state.mark_cancelled();
        self.store()?.replace_migration(&state)?;
        Ok(state)
    }

    /// Bind the proof checkpoint to this plan, even if the process was
    /// interrupted before returning proof metadata to the caller.
    pub fn proof_anchor(&self, instance: Uuid, txid: TxId) -> Result<Option<(u32, [u8; 32])>> {
        Ok(self
            .conn
            .query_row(
                "SELECT height,hash FROM ext_wallet_proofs
                 WHERE account=? AND migration=? AND txid=?",
                (self.account.expose_uuid(), instance, txid.as_ref()),
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?)
    }

    /// Store each proof in the exact transaction acquiring its lock. A
    /// crash before commit rolls back both with no owner recovery needed.
    pub fn prove(&mut self, approved: TxId) -> Result<()> {
        let account = self.account;
        let params = self.params;
        let migration = self.active()?;
        let tip = self.target()? - 1;
        let mut state = self
            .store()?
            .get_migration()?
            .ok_or(RecoveryError::NotReady)?;
        let cfg = AdvanceConfig::new(ReorgSettleDepth::new(3), BlockSpacing::for_network(&params));
        let action = advance_migration(
            &mut self.store()?,
            &mut state,
            DuenessTargets::new(tip + 1, tip + 1),
            &cfg,
            &mut BuildRng::os(),
        )?;
        let AdvanceStep::Prove { transactions } = action.step() else {
            return Err(RecoveryError::NotReady);
        };
        let row = state
            .transactions()
            .iter()
            .find(|t| t.txid() == Some(approved))
            .ok_or(RecoveryError::NotReady)?;
        let id = row.id();
        if !transactions.iter().any(|t| t.id() == id)
            || tip < row.scheduled_height()
            || tip >= row.expiry_height()
        {
            return Err(RecoveryError::NotReady);
        }
        check_branch(row, &params, tip)?;
        let transfer = row.kind().transfer_crossing().is_some();
        let fvk = self
            .db()
            .get_account(account)?
            .and_then(|a| a.ufvk()?.orchard().cloned())
            .ok_or(RecoveryError::NotReady)?;
        let preparation_anchor = tip.saturating_sub(3);
        let proved = self
            .db()
            .transactionally_with_extension(|db, ext| -> Result<_> {
                let mut prover = WalletMigrationProver::new(db, BuildRng::os(), account, fvk);
                let result = if transfer {
                    engine::prove_transfer(
                        &params,
                        &mut prover,
                        &mut state,
                        id,
                        tip,
                        &mut BuildRng::os(),
                    )
                } else {
                    engine::prove_preparation(&mut prover, &mut state, id, preparation_anchor)
                }
                .map_err(|_| RecoveryError::Proving)?;
                let proved = if let ProveOutcome::Proved(proof) = result {
                    proof.lock_owner().ok_or(RecoveryError::NotReady)?;
                    proof.apply(&mut state);
                    // Transfer proving may redraw its boundary if a dependency
                    // was mined late. Bind the checkpoint the proof actually used.
                    let anchor = state
                        .transactions()
                        .iter()
                        .find(|t| t.id() == id && t.txid() == Some(approved))
                        .ok_or(RecoveryError::NotReady)?
                        .anchor_boundary()
                        .unwrap_or(preparation_anchor);
                    let hash = db.get_block_hash(anchor)?.ok_or(RecoveryError::NotReady)?;
                    ext.execute(
                        "INSERT INTO ext_wallet_proofs(account,migration,txid,height,hash)
                         VALUES (?,?,?,?,?)
                         ON CONFLICT(account,migration,txid) DO UPDATE
                         SET height=excluded.height, hash=excluded.hash",
                        (
                            account.expose_uuid(),
                            migration,
                            approved.as_ref(),
                            u32::from(anchor),
                            hash.0,
                        ),
                    )?;
                    true
                } else {
                    false
                };
                db.replace_orchard_migration(account, MigrationUuid::from_uuid(migration), &state)?;
                Ok(proved)
            })?;
        proved.then_some(()).ok_or(RecoveryError::NotReady)
    }

    /// Consume only the transaction selected by the upstream engine. Extraction
    /// randomizes binding signatures, so an unanswered handoff must reuse raw.
    pub fn begin(&mut self, approved: TxId) -> Result<Delivery> {
        self.migration_delivery(approved, false)
    }

    /// A projection can survive a crash between the native outcome and
    /// its own checkpoint. A retry must never acquire a new reservation.
    pub fn retry_migration(&mut self, approved: TxId) -> Result<Delivery> {
        self.migration_delivery(approved, true)
    }

    fn migration_delivery(&mut self, approved: TxId, retry_only: bool) -> Result<Delivery> {
        let replay = match self.status(approved)? {
            "absent" if !retry_only => false,
            "accepted" | "unknown" => true,
            _ => return Err(RecoveryError::NotReady),
        };
        let migration = self.active()?;
        let (height, expected) = self
            .proof_anchor(migration, approved)?
            .ok_or(RecoveryError::NotReady)?;
        if self.db().get_block_hash(height.into())?.map(|hash| hash.0) != Some(expected) {
            return Err(RecoveryError::NotReady);
        }
        let tip = self.target()? - 1;
        let mut state = self
            .store()?
            .get_migration()?
            .ok_or(RecoveryError::NotReady)?;
        let cfg = AdvanceConfig::new(
            ReorgSettleDepth::new(3),
            BlockSpacing::for_network(&self.params),
        );
        let step = advance_migration(
            &mut self.store()?,
            &mut state,
            DuenessTargets::new(tip + 1, tip + 1),
            &cfg,
            &mut BuildRng::os(),
        )?;
        let row = state
            .transactions()
            .iter()
            .find(|t| {
                !state.is_terminal()
                    && t.txid() == Some(approved)
                    && t.unsatisfiable().is_none()
                    && tip >= t.scheduled_height()
                    && tip < t.expiry_height()
            })
            .ok_or(RecoveryError::NotReady)?;
        let id = row.id();
        check_branch(row, &self.params, tip)?;
        let key = Some((migration, u32::from(id)));
        if matches!(row.state(), MigrationTxState::Broadcast { txid } if txid == approved) {
            // The approved transaction is already in flight. Stack controls
            // spacing. The engine must still consider the inputs satisfiable.
            if !matches!(
                self.store()?
                    .check_step_satisfiability(row, ReorgSettleDepth::new(3))?,
                StepSatisfiability::Satisfiable { .. }
            ) {
                return Err(RecoveryError::NotReady);
            }
            return self.replay(approved, key);
        }
        if !matches!(step.step(), AdvanceStep::Broadcast { id: due } if *due == id) {
            return Err(RecoveryError::NotReady);
        }
        if replay {
            return self.replay(approved, key);
        }
        let mut delivery = Delivery::new(self.account, approved, key);
        self.store()?
            .take_transaction_for_broadcast_with_extension(
                BuildRng::os(),
                &state,
                id,
                |ext, tx| {
                    if tx.txid() != approved || tx.expiry_height() != row.expiry_height() {
                        return Err(StoreError::Corrupt("migration identity"));
                    }
                    delivery.initial = Some(delivery.record(ext, tx)?);
                    Ok(())
                },
            )?;
        delivery.changes = self.conn.total_changes();
        Ok(delivery)
    }

    fn target(&mut self) -> Result<BlockHeight> {
        let tip = self
            .db()
            .block_fully_scanned()?
            .ok_or(RecoveryError::NotReady)?
            .block_height();
        if tip == BlockHeight::from(u32::MAX) || self.db().chain_height()? != Some(tip) {
            return Err(RecoveryError::NotReady);
        }
        Ok(tip + 1)
    }

    /// This local result is independent of node status. A missing receipt
    /// cannot supersede an unanswered one, even if a server has no record.
    pub fn status(&self, txid: TxId) -> Result<&'static str> {
        let status: Option<String> = self
            .conn
            .query_row(
                "SELECT status FROM ext_wallet_delivery WHERE txid=? AND account=?",
                (txid.as_ref(), self.account.expose_uuid()),
                |row| row.get(0),
            )
            .optional()?;
        match status.as_deref() {
            None => Ok("absent"),
            Some("refused") => Ok("refused"),
            Some("unknown") => Ok("unknown"),
            Some("accepted") => Ok("accepted"),
            _ => Err(RecoveryError::Storage),
        }
    }

    /// The user's Retry action permits the engine to reconsider only these
    /// steps of the current plan. No retry token can be minted by this call.
    pub fn reauthorize_migration(&mut self, txids: &[TxId]) -> Result<()> {
        let migration = self.active()?;
        let account = self.account.expose_uuid();
        let state = self
            .store()?
            .get_migration()?
            .ok_or(RecoveryError::NotReady)?;
        self.db()
            .transactionally_with_extension(|_, ext| -> Result<()> {
                for txid in txids {
                    let row = state
                        .transactions()
                        .iter()
                        .find(|r| r.txid() == Some(*txid))
                        .ok_or(RecoveryError::NotReady)?;
                    ext.execute(
                        "DELETE FROM ext_wallet_delivery WHERE account=? AND migration=?
                         AND step=? AND txid=? AND status='refused'",
                        (account, migration, u32::from(row.id()), txid.as_ref()),
                    )?;
                }
                Ok(())
            })
    }

    pub(crate) fn retry_payment(&mut self, approved: TxId) -> Result<Delivery> {
        self.replay(approved, None)
    }

    /// The extraction call owns the spend write. Capture the live refusal
    /// evidence first, then read the exact authorization it stored in this
    /// transaction. A second extraction could randomize binding signatures.
    pub(crate) fn extract_payment(
        &mut self,
        approved: TxId,
        signed: pczt::Pczt,
        sapling: Option<(
            sapling::circuit::SpendVerifyingKey,
            sapling::circuit::OutputVerifyingKey,
        )>,
    ) -> Result<Delivery> {
        let target = self.target()?;
        let branch = BranchId::for_height(&self.params, target);
        let mut delivery = Delivery::new(self.account, approved, None);
        delivery.initial = Some(self.db().transactionally_with_extension(
            |db, ext| -> Result<_> {
                let initial = ext.initial_send(approved)?;
                let id = extract_and_store_transaction_from_pczt::<_, ReceivedNoteId>(
                    db,
                    &SystemClock,
                    &mut BuildRng::os(),
                    signed,
                    sapling.as_ref().map(|(s, o)| (s, o)),
                    None,
                )
                .map_err(|_| RecoveryError::Proving)?;
                let tx = db.get_transaction(id)?.ok_or(RecoveryError::Storage)?;
                if id != approved
                    || tx.txid() != approved
                    || tx.expiry_height() < target
                    || tx.consensus_branch_id() != branch
                {
                    return Err(RecoveryError::NotReady);
                }
                delivery.store(ext, &tx)?;
                Ok(initial)
            },
        )?);
        delivery.changes = self.conn.total_changes();
        Ok(delivery)
    }

    fn replay(&mut self, approved: TxId, step: Option<(Uuid, u32)>) -> Result<Delivery> {
        let target = self.target()?;
        if self.db().get_tx_height(approved)?.is_some() {
            return Err(RecoveryError::NotReady);
        }
        let tx = self
            .db()
            .get_transaction(approved)?
            .ok_or(RecoveryError::Unresolved)?;
        if tx.txid() != approved
            || tx.expiry_height() < target
            || tx.consensus_branch_id() != BranchId::for_height(&self.params, target)
        {
            return Err(RecoveryError::NotReady);
        }
        let account = self.account;
        if !self
            .db()
            .has_replayable_inputs(account, &tx, target.into())?
        {
            return Err(if step.is_none() {
                RecoveryError::ReplayIneligible
            } else {
                RecoveryError::NotReady
            });
        }
        let mut delivery = Delivery::new(self.account, approved, step);
        let (migration, id) = step.unzip();
        // An implicit UPDATE RETURNING can yield a row before its commit
        // fails. Let the explicit transaction finish before returning bytes.
        let account = self.account.expose_uuid();
        delivery.raw = self
            .db()
            .transactionally_with_extension(|_, ext| -> Result<_> {
                let (raw, auth): (Vec<u8>, [u8; 32]) = ext.query_row(
                    "UPDATE ext_wallet_delivery SET attempt=?1
                 WHERE account=?2 AND txid=?3 AND migration IS ?4 AND step IS ?5
                 AND status<>'refused' RETURNING raw, auth",
                    (&delivery.attempt, account, approved.as_ref(), migration, id),
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )?;
                // A chain observation can replace the wallet's transaction with
                // another authorization of the same effects. Verify our saved
                // encoding against its own original authorizing-data commitment.
                let mut bytes = raw.as_slice();
                let original = Transaction::read(&mut bytes, tx.consensus_branch_id())
                    .map_err(|_| RecoveryError::Unresolved)?;
                if !bytes.is_empty()
                    || original.txid() != approved
                    || original
                        .auth_commitment(&())
                        .map_err(|_| RecoveryError::Unresolved)?
                        .as_bytes()
                        != auth
                {
                    return Err(RecoveryError::Unresolved);
                }
                Ok(raw)
            })?;
        Ok(delivery)
    }

    /// Consumes the only live authority to classify a first dispatch as
    /// definitely unsent. Any other write, restart or retry invalidates it.
    pub fn refused(&mut self, delivery: Delivery) -> Result<()> {
        let (migration, id) = delivery.migration_step.unzip();
        if delivery.account != self.account || self.conn.total_changes() != delivery.changes {
            return Err(RecoveryError::Unresolved);
        }
        let initial = delivery.initial.ok_or(RecoveryError::Unresolved)?;
        let reservation = if let Some((plan, step)) = delivery.migration_step {
            if self.active()? != plan {
                return Err(RecoveryError::Unresolved);
            }
            let state = self
                .store()?
                .get_migration()?
                .ok_or(RecoveryError::Unresolved)?;
            let owner = state
                .transactions()
                .iter()
                .find(|r| {
                    u32::from(r.id()) == step
                        && r.txid() == Some(delivery.txid)
                        && matches!(r.state(), MigrationTxState::Proved)
                })
                .and_then(|r| r.lock_owner())
                .ok_or(RecoveryError::Unresolved)?;
            Some(LockOwner::new(*owner.as_bytes()))
        } else {
            None
        };
        self.db()
            .transactionally_with_extension(|db, ext| -> Result<()> {
                db.abandon_initial_send(
                    initial,
                    delivery.account,
                    &delivery.raw,
                    delivery.changes,
                    reservation,
                )?;
                if ext.execute(
                    "UPDATE ext_wallet_delivery SET status='refused', raw=NULL, auth=NULL, attempt=NULL
                     WHERE account=? AND txid=? AND migration IS ? AND step IS ?
                     AND attempt=? AND raw=? AND status='unknown'",
                    (
                        delivery.account.expose_uuid(),
                        delivery.txid.as_ref(),
                        migration,
                        id,
                        &delivery.attempt,
                        &delivery.raw,
                    ),
                )? != 1
                {
                    return Err(RecoveryError::Unresolved);
                }
                Ok(())
            })
    }

    /// Record a positive result. If interrupted, chain scanning can still
    /// reconcile mining independently of the RPC response.
    pub fn accepted(&mut self, delivery: Delivery) -> Result<()> {
        if delivery.account != self.account {
            return Err(RecoveryError::Unresolved);
        }
        let (migration, id) = delivery.migration_step.unzip();
        let key = (
            delivery.account.expose_uuid(),
            delivery.txid.as_ref(),
            migration,
            id,
            &delivery.attempt,
            &delivery.raw,
        );
        let mut update = None;
        if let Some((plan, step)) = delivery.migration_step {
            if self.active()? != plan {
                return Err(RecoveryError::Unresolved);
            }
            let mut state = self
                .store()?
                .get_migration()?
                .ok_or(RecoveryError::Unresolved)?;
            let row = state
                .transactions()
                .iter()
                .find(|r| u32::from(r.id()) == step && r.txid() == Some(delivery.txid))
                .ok_or(RecoveryError::Unresolved)?;
            if matches!(row.state(), MigrationTxState::Proved) {
                state.mark_broadcast(row.id());
                update = Some((MigrationUuid::from_uuid(plan), state));
            }
        }
        self.db()
            .transactionally_with_extension(|db, ext| -> Result<()> {
                if ext.execute(
                    "UPDATE ext_wallet_delivery SET status='accepted'
                     WHERE account=? AND txid=? AND migration IS ? AND step IS ? AND attempt=? AND raw=?",
                    key,
                )? != 1
                {
                    return Err(RecoveryError::Unresolved);
                }
                if let Some((plan, state)) = update {
                    db.replace_orchard_migration(delivery.account, plan, &state)?;
                }
                Ok(())
            })
    }
}

fn check_branch<P: Parameters>(
    row: &engine::MigrationTransaction,
    params: &P,
    tip: BlockHeight,
) -> Result<()> {
    let pczt = pczt::Pczt::parse(row.pczt().ok_or(RecoveryError::NotReady)?)
        .map_err(|_| RecoveryError::Storage)?;
    let branch = BranchId::try_from(*pczt.global().consensus_branch_id())
        .map_err(|_| RecoveryError::Storage)?;
    if u32::from(tip) == u32::MAX || BranchId::for_height(params, tip + 1) != branch {
        return Err(RecoveryError::NotReady);
    }
    Ok(())
}

/// A live attempt. Only the wallet holding this value may record a definitive
/// refusal. A restart drops the authority to classify the outcome as unsent.
pub struct Delivery {
    pub raw: Vec<u8>,
    pub attempt: [u8; 32],
    account: AccountUuid,
    txid: TxId,
    migration_step: Option<(Uuid, u32)>,
    initial: Option<zcash_client_sqlite::InitialSend>,
    changes: u64,
}

impl Delivery {
    fn new(account: AccountUuid, txid: TxId, migration_step: Option<(Uuid, u32)>) -> Self {
        let mut attempt = [0; 32];
        rand_core::Rng::fill_bytes(&mut BuildRng::os(), &mut attempt);
        Self {
            account,
            txid,
            migration_step,
            attempt,
            raw: Vec::new(),
            initial: None,
            changes: 0,
        }
    }

    pub fn is_initial(&self) -> bool {
        self.initial.is_some()
    }

    pub(crate) fn owner(&self) -> AccountUuid {
        self.account
    }

    pub fn txid(&self) -> TxId {
        self.txid
    }

    fn record(
        &mut self,
        ext: &zcash_client_sqlite::ExtensionTransaction,
        tx: &Transaction,
    ) -> rusqlite::Result<zcash_client_sqlite::InitialSend> {
        let initial = ext
            .initial_send(self.txid)
            .map_err(|_| rusqlite::Error::QueryReturnedNoRows)?;
        self.store(ext, tx)?;
        Ok(initial)
    }

    fn store(
        &mut self,
        ext: &zcash_client_sqlite::ExtensionTransaction,
        tx: &Transaction,
    ) -> rusqlite::Result<()> {
        tx.write(&mut self.raw)
            .map_err(|_| rusqlite::Error::InvalidQuery)?;
        let (migration, id) = self.migration_step.unzip();
        if migration.is_none() {
            // Only a newly confirmed ordinary send can supersede this marker.
            ext.execute(
                "DELETE FROM ext_wallet_delivery WHERE account=? AND txid=?
                 AND migration IS NULL AND status='refused'",
                (self.account.expose_uuid(), self.txid.as_ref()),
            )?;
        }
        ext.execute(
            "INSERT INTO ext_wallet_delivery(account,migration,step,txid,raw,auth,attempt)
             VALUES(?,?,?,?,?,?,?)",
            (
                self.account.expose_uuid(),
                migration,
                id,
                self.txid.as_ref(),
                &self.raw,
                tx.auth_commitment(&())
                    .map_err(|_| rusqlite::Error::InvalidQuery)?
                    .as_bytes(),
                &self.attempt,
            ),
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
