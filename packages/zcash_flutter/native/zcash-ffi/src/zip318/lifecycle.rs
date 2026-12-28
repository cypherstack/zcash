//! Stack selects consent, timing and transport. WalletDb owns the signed
//! plan, the proof, wallet observations and every spend made from it.
use super::*;
use crate::{
    wallet_db::{self, WalletNetwork},
    wallet_recovery::Recovery,
};
use rand_core::Rng;
use rusqlite::Connection;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use zcash_client_backend::data_api::{Account, WalletRead};
use zcash_client_sqlite::{
    pool_migration::orchard_ironwood::PoolMigrations, util::SystemClock, AccountUuid, WalletDb,
};
use zcash_keys::keys::UnifiedSpendingKey;
use zcash_pool_migration::wallet::WalletMigration;
use zcash_pool_migration::{
    engine::{
        self, MigrationCrypto, MigrationPlan, MigrationState, MigrationTransaction,
        MigrationTransferId, MigrationTxState, PoolMigrationRead, PoolMigrationWrite,
        ProvedTransaction,
    },
    pools::crossing::{Crossing, OrchardToIronwood},
    satisfiability::{
        advance_migration, classify_input_observations, AdvanceConfig, DuenessTargets,
        InputObservation, ReorgSettleDepth, ReplanThreshold, StepSatisfiability,
        UnsatisfiableCause,
    },
    state::{AdvanceStep, Blocker},
};
use zcash_primitives::transaction::TxId;
use zcash_protocol::consensus::BranchId;

type ResultOf<T> = Result<T, BuildError>;
type Nf = [u8; 32];

fn invalid() -> BuildError {
    err("invalid_migration", "Invalid migration request or snapshot")
}
fn bytes(v: &Value) -> ResultOf<Nf> {
    let mut out = [0; 32];
    hex::decode_to_slice(v.as_str().ok_or_else(invalid)?, &mut out).map_err(|_| invalid())?;
    Ok(out)
}
fn height(v: &Value) -> ResultOf<BlockHeight> {
    let h = v
        .as_u64()
        .filter(|&v| v > 0 && v < 0xffff_0000)
        .ok_or_else(invalid)?;
    Ok((h as u32).into())
}

// MigrationPlan has private construction and randomized funding assignments.
// Keep only a few short-lived, one-use previews, never spending keys or notes.
struct Preview {
    issued: Instant,
    ticket: Nf,
    network: NetworkType,
    nu63: Option<BlockHeight>,
    notes: Vec<Nf>,
    plan: MigrationPlan,
}
static PREVIEWS: Mutex<VecDeque<Preview>> = Mutex::new(VecDeque::new());
const MAX_AGE: Duration = Duration::from_secs(30 * 60);

fn check_plan<P: Parameters>(params: &P, plan: &MigrationPlan, tip: BlockHeight) -> ResultOf<()> {
    let last = plan
        .schedule()
        .iter()
        .map(|s| s.broadcast_height())
        .chain(plan.prep_schedule().iter().flatten().copied())
        .max()
        .ok_or_else(invalid)?;
    if !params.is_nu_active(NetworkUpgrade::Nu6_3, tip + 1) || !signing_window(params, tip, last) {
        return Err(err(
            "review_required",
            "Schedule crosses an upgrade or fee change. Review a new plan.",
        ));
    }
    Ok(())
}

pub(super) fn retain<P: Parameters>(
    params: &P,
    request: &Value,
    plan: MigrationPlan,
) -> ResultOf<Value> {
    check_plan(params, &plan, height(&request["tip_height"])?)?;
    let notes: Vec<_> = request["nullifiers"]
        .as_array()
        .ok_or_else(invalid)?
        .iter()
        .map(bytes)
        .collect::<ResultOf<_>>()?;
    if notes.len() != request["note_values"].as_array().ok_or_else(invalid)?.len()
        || notes.iter().collect::<HashSet<_>>().len() != notes.len()
    {
        return Err(invalid());
    }
    let mut ticket = [0; 32];
    BuildRng::os().fill_bytes(&mut ticket);
    let mut pending = PREVIEWS.lock().map_err(|_| invalid())?;
    pending.retain(|p| p.issued.elapsed() < MAX_AGE);
    if pending.len() >= 8 {
        pending.pop_front();
    }
    pending.push_back(Preview {
        issued: Instant::now(),
        ticket,
        network: params.network_type(),
        nu63: params.activation_height(NetworkUpgrade::Nu6_3),
        notes,
        plan,
    });
    Ok(json!(hex::encode(ticket)))
}
fn take_preview(req: &Value) -> ResultOf<Preview> {
    let ticket = bytes(&req["ticket"])?;
    let mut pending = PREVIEWS.lock().map_err(|_| invalid())?;
    pending
        .iter()
        .position(|p| p.ticket == ticket)
        .and_then(|i| pending.remove(i))
        .filter(|p| p.issued.elapsed() < MAX_AGE)
        .ok_or_else(|| {
            err(
                "unknown_preview",
                "Review a fresh migration plan before signing",
            )
        })
}

struct Store {
    state: Option<MigrationState>,
    tip: BlockHeight,
    notes: HashMap<Nf, BlockHeight>,
    #[cfg(test)]
    spent: HashMap<Nf, TxId>,
    mined: HashMap<TxId, BlockHeight>,
}
impl Store {
    fn new(tip: BlockHeight, state: Option<MigrationState>) -> Self {
        Self {
            tip,
            state,
            notes: HashMap::new(),
            #[cfg(test)]
            spent: HashMap::new(),
            mined: HashMap::new(),
        }
    }
    // Limit observations to this signed plan, at the same fully scanned
    // tip as advance_migration. Unmined holds are not chain spends.
    fn read(&mut self, wallet: &mut Wallet, state: &MigrationState) -> ResultOf<bool> {
        let db =
            WalletDb::from_connection(&*wallet.conn, wallet.params, SystemClock, BuildRng::os());
        let ledger =
            PoolMigrations::for_account(wallet.params, SystemClock, &*wallet.conn, wallet.account)
                .map_err(|_| invalid())?;
        let mut conflict = false;
        for tx in state.transactions() {
            if let Some(id) = tx.txid() {
                if let Some(h) = ledger.mined_height(id).map_err(|_| invalid())? {
                    self.mined.insert(id, h);
                    continue;
                }
            }
            if matches!(
                ledger
                    .check_step_satisfiability(tx, ReorgSettleDepth::new(3))
                    .map_err(|_| invalid())?,
                StepSatisfiability::Unsatisfiable {
                    cause: UnsatisfiableCause::InputsSpent { .. },
                    ..
                }
            ) {
                conflict = true;
            }
            for &nf in tx.spend_nullifiers() {
                let Some((owner, id)) = db
                    .note_id_for_nullifier(zcash_protocol::ShieldedPool::Orchard, nf)
                    .map_err(|_| invalid())?
                else {
                    continue;
                };
                if owner != wallet.account {
                    return Err(invalid());
                }
                if let Some(h) = ledger.mined_height(*id.txid()).map_err(|_| invalid())? {
                    self.notes.insert(nf, h);
                }
            }
        }
        Ok(conflict)
    }
    #[cfg(test)]
    fn observe(&mut self, req: &Value) -> ResultOf<()> {
        for row in req["notes"].as_array().ok_or_else(invalid)? {
            let h = height(&row[1])?;
            if h > self.tip || self.notes.insert(bytes(&row[0])?, h).is_some() {
                return Err(invalid());
            }
        }
        for row in req["spent"].as_array().ok_or_else(invalid)? {
            let h = height(&row[2])?;
            let spender = TxId::from_bytes(bytes(&row[1])?);
            if h > self.tip || self.spent.insert(bytes(&row[0])?, spender).is_some() {
                return Err(invalid());
            }
            // The scan stores protocol bytes. A display txid would be reversed.
            if self.mined.insert(spender, h).is_some_and(|old| old != h) {
                return Err(invalid());
            }
        }
        Ok(())
    }
}
impl PoolMigrationRead for Store {
    type Error = BuildError;
    type Crossing = OrchardToIronwood;
    fn get_migration(&self) -> ResultOf<Option<MigrationState>> {
        Ok(self.state.clone())
    }
    fn mined_height(&self, id: TxId) -> ResultOf<Option<BlockHeight>> {
        Ok(self.mined.get(&id).copied())
    }
    fn check_step_satisfiability(
        &self,
        tx: &MigrationTransaction,
        _: ReorgSettleDepth,
    ) -> ResultOf<StepSatisfiability> {
        if tx.spend_nullifiers().is_empty() {
            return Err(invalid());
        }
        let inputs: Vec<_> = tx
            .spend_nullifiers()
            .iter()
            .map(|nf| {
                #[cfg(test)]
                if self.spent.contains_key(nf) {
                    return (*nf, InputObservation::SeenSpent);
                }
                let observed = if self.notes.contains_key(nf) {
                    InputObservation::Unspent
                } else {
                    InputObservation::Unknown
                };
                (*nf, observed)
            })
            .collect();
        Ok(classify_input_observations(
            self.tip,
            self.tip >= tx.expiry_height(),
            &inputs,
        ))
    }
}
impl PoolMigrationWrite for Store {
    fn replace_migration(&mut self, state: &MigrationState) -> ResultOf<()> {
        self.state = Some(state.clone());
        Ok(())
    }
    fn update_transaction(
        &mut self,
        id: MigrationTransferId,
        next: MigrationTxState,
    ) -> ResultOf<()> {
        let state = self.state.as_mut().ok_or_else(invalid)?;
        match next {
            MigrationTxState::Broadcast { .. } => state.mark_broadcast(id),
            MigrationTxState::Mined { height, .. } => state.mark_mined(id, height),
            _ => return Err(invalid()),
        }
        if !state
            .transactions()
            .iter()
            .any(|tx| tx.id() == id && tx.state() == next)
        {
            return Err(invalid());
        }
        Ok(())
    }
    fn store_proved_transaction(
        &mut self,
        state: &mut MigrationState,
        proved: ProvedTransaction,
    ) -> ResultOf<()> {
        proved.apply(state);
        self.replace_migration(state)
    }
}

struct Wallet<'a> {
    conn: &'a mut Connection,
    params: WalletNetwork,
    account: AccountUuid,
}
impl Wallet<'_> {
    fn store(&mut self) -> ResultOf<PoolMigrations<&mut Connection, WalletNetwork, SystemClock>> {
        PoolMigrations::for_account(self.params, SystemClock, &mut *self.conn, self.account)
            .map_err(|_| invalid())
    }
    fn load(&mut self) -> ResultOf<MigrationState> {
        self.store()?
            .latest_migration()
            .map_err(|_| invalid())?
            .ok_or_else(invalid)
    }
    fn instance(&mut self) -> ResultOf<String> {
        let rows = self.store()?.list_migrations().map_err(|_| invalid())?;
        Ok(rows
            .first()
            .ok_or_else(invalid)?
            .id()
            .expose_uuid()
            .to_string())
    }
    fn persist(&mut self, state: &MigrationState) -> ResultOf<()> {
        self.store()?
            .replace_migration(state)
            .map_err(|_| invalid())
    }
    fn recovery(&mut self) -> ResultOf<Recovery<'_, WalletNetwork>> {
        Recovery::open(self.conn, self.params, self.account).map_err(|_| invalid())
    }
    fn sign(
        &mut self,
        req: &Value,
        tip: BlockHeight,
        previous: Option<(MigrationState, MigrationTransferId)>,
    ) -> ResultOf<MigrationState> {
        let db = WalletDb::from_connection(&*self.conn, self.params, SystemClock, BuildRng::os());
        let account = db
            .get_account(self.account)
            .map_err(|_| invalid())?
            .ok_or_else(invalid)?;
        let ufvk = account.ufvk().ok_or_else(invalid)?;
        let seed = hex::decode(req["seed"].as_str().ok_or_else(invalid)?).map_err(|_| invalid())?;
        let usk = UnifiedSpendingKey::from_seed(&self.params, &seed, AccountId::ZERO)
            .map_err(|_| invalid())?;
        if usk
            .to_unified_full_viewing_key()
            .encode(&self.params)
            .map_err(|_| invalid())?
            != ufvk.encode(&self.params).map_err(|_| invalid())?
            || !self.params.is_nu_active(NetworkUpgrade::Nu6_3, tip + 1)
        {
            return Err(invalid());
        }
        let sk = usk.orchard().ok_or_else(invalid)?;
        let mut source =
            WalletMigration::new(&db, self.account, ufvk.clone(), Store::new(tip, None));
        let mut rng = BuildRng::os();
        if let Some((mut state, id)) = previous {
            engine::rebuild_expired_transfer(&self.params, &source, sk, &mut state, id, &mut rng)
                .map_err(|_| err("rebuild_failed", "Could not renew the expired transfer"))?;
            return Ok(state);
        }
        let preview = take_preview(req)?;
        check_plan(&self.params, &preview.plan, tip)?;
        if preview.network != self.params.network_type()
            || preview.nu63 != self.params.activation_height(NetworkUpgrade::Nu6_3)
        {
            return Err(invalid());
        }
        let fvk = ufvk.orchard().ok_or_else(invalid)?;
        // WalletMigration orders inputs by commitment position and includes
        // new receipts above our anchor. Verify only the reviewed positions.
        // An insertion or replacement at any of those positions still fails.
        wallet_db::verify_notes(
            &db,
            self.account,
            (tip + 1).into(),
            preview
                .notes
                .iter()
                .map(|nf| (zcash_protocol::ShieldedPool::Orchard, *nf)),
            preview.notes.iter().copied().collect(),
        )
        .map_err(|_| invalid())?;
        for (index, nf) in preview.notes.iter().enumerate() {
            let note = source.resolve_wallet_note(index).map_err(|_| invalid())?;
            if note.nullifier(fvk).to_bytes() != *nf {
                return Err(invalid());
            }
        }
        engine::commit_preparation(
            &self.params,
            tip + 1,
            &mut source,
            sk,
            &preview.plan,
            &mut rng,
            ReplanThreshold::DEFAULT,
        )
        .map_err(|_| {
            err(
                "commit_failed",
                "Migration signing failed. Review a fresh plan.",
            )
        })
    }
}

fn at(state: &MigrationState, id: MigrationTransferId) -> ResultOf<&MigrationTransaction> {
    state
        .transactions()
        .iter()
        .find(|row| row.id() == id)
        .ok_or_else(invalid)
}

fn pczt(tx: &MigrationTransaction) -> ResultOf<pczt::Pczt> {
    pczt::Pczt::parse(tx.pczt().ok_or_else(invalid)?).map_err(|_| invalid())
}

// Stack waits through the last ten blocks of a branch before building.
// The fee change on mainnet is independent of upgrade activation.
fn signing_window<P: Parameters>(params: &P, tip: BlockHeight, last: BlockHeight) -> bool {
    use zcash_primitives::transaction::fees::zip317::marginal_fee;

    let target = tip.max(last) + 1;
    BranchId::for_height(params, tip + 1)
        .height_bounds(params)
        .is_some_and(|(_, end)| end.is_none_or(|h| h > target + 10))
        && marginal_fee(params, tip + 1) == marginal_fee(params, target)
}

// A proved transfer can wait offline past the anchor age cap. Only a
// deferred proof can move to a new checkpoint under the same signature.
fn boundary_in_window(grid: AnchorGrid, tip: BlockHeight, anchor: BlockHeight) -> bool {
    let mut boundary = grid.boundary_at_or_below(tip);
    for _ in 0..zcash_protocol::zip318::ANCHOR_AGE_CAP {
        let Some(older) = grid.boundary_before(boundary) else {
            return false;
        };
        if older == anchor {
            return true;
        }
        boundary = older;
    }
    false
}

fn needs_review<P: Parameters>(params: &P, tip: BlockHeight, row: &Value) -> ResultOf<bool> {
    let until = height(&row["until"])?;
    let transfer = row["kind"] == "transfer";
    let sent = row["state"] == "broadcast";
    let release = tip.max(height(&row["height"])?);
    if until <= tip || (!sent && until <= release) {
        // Leave an ordinary transfer expiry to the engine's rebuild path.
        return Ok(!transfer || until < height(&row["expiry"])?);
    }
    if sent {
        return Ok(false);
    }
    if row["state"] == "signed" && !signing_window(params, tip, release) {
        return Ok(true);
    }
    if transfer && row["state"] == "proved" {
        let grid = AnchorGrid::new(
            SchedulingParams::ZIP_318.anchor_bucket_interval(),
            BlockSpacing::for_network(params),
        );
        if !boundary_in_window(grid, release, height(&row["anchor"])?) {
            return Ok(true);
        }
    }
    let shape = if transfer {
        OrchardToIronwood::TRANSFER_SHAPE
    } else {
        OrchardToIronwood::PREPARATION_SHAPE
    };
    let fee = shape
        .zip317_fee(params, release + 1)
        .map_err(|_| invalid())?;
    Ok(row["fee"] != u64::from(fee))
}

// Boundaries can shift before the proof is made. Rebind only a deferred
// anchor, preserving the signed PCZT and all cached spend identities.
fn fresh_boundary<P: Parameters>(
    params: &P,
    state: &mut MigrationState,
    id: MigrationTransferId,
    store: &Store,
) -> ResultOf<bool> {
    let row = at(state, id)?;
    let Some(prior) = row.anchor_boundary() else {
        return Ok(true);
    };
    let [nf] = row.spend_nullifiers().as_slice() else {
        return Err(invalid());
    };
    let Some(&funded) = store.notes.get(nf) else {
        return Ok(false);
    };
    let grid = AnchorGrid::new(
        state.anchor_bucket_interval(),
        BlockSpacing::for_network(params),
    );
    let activation = params
        .activation_height(NetworkUpgrade::Nu6_3)
        .ok_or_else(invalid)?;
    if prior >= funded && prior > activation && boundary_in_window(grid, store.tip, prior) {
        return Ok(true);
    }
    let Some(boundary) =
        draw_anchor_boundary(grid, activation, funded, store.tip, &mut BuildRng::os())
    else {
        return Ok(false);
    };
    if row.state() != MigrationTxState::Signed {
        return Err(invalid());
    }
    spacing::adjust(state, |tx| {
        (tx.id() == id).then_some((tx.scheduled_height(), Some(boundary)))
    })?;
    Ok(true)
}

fn describe<P: Parameters>(params: &P, row: &MigrationTransaction) -> ResultOf<Value> {
    let artifact = pczt(row)?;
    let branch =
        BranchId::try_from(*artifact.global().consensus_branch_id()).map_err(|_| invalid())?;
    let (start, end) = branch.height_bounds(params).ok_or_else(invalid)?;
    let until = end.map_or(row.expiry_height(), |h| (h - 1u32).min(row.expiry_height()));
    let (from, negative) = *artifact.orchard().value_sum();
    let (to, positive) = *artifact.ironwood().value_sum();
    if negative || (to != 0 && !positive) || from <= to {
        return Err(invalid());
    }
    Ok(
        json!({"id":u32::from(row.id()), "txid":row.txid().ok_or_else(invalid)?.to_string(),
        "kind":row.kind().as_ref(), "height":u32::from(row.scheduled_height()),"from":u32::from(start),
        "until":u32::from(until), "expiry":u32::from(row.expiry_height()), "amount":to, "fee":from-to,
        "anchor":row.anchor_boundary().map(u32::from),"state":row.state().as_ref(),
        "mined":row.state().mined_height().map(u32::from),"dead":row.unsatisfiable().is_some(),
        "spends":row.spend_nullifiers().iter().map(hex::encode).collect::<Vec<_>>()}),
    )
}

fn drive<P: Parameters>(
    params: &P,
    mut wallet: Option<&mut Wallet>,
    store: &mut Store,
    state: &mut MigrationState,
    respace_from: Option<BlockHeight>,
) -> ResultOf<(String, Option<MigrationTransferId>)> {
    let target = store.tip + 1;
    let spacing = BlockSpacing::for_network(params);
    spacing::respace(state, spacing, store.tip, respace_from, |row| {
        row.txid().is_some_and(|id| store.mined.contains_key(&id))
    })?;
    let config = AdvanceConfig::new(ReorgSettleDepth::new(3), spacing);
    let targets = DuenessTargets::new(target, target);
    let action = match wallet.as_mut() {
        Some(w) => advance_migration(
            &mut w.store()?,
            state,
            targets,
            &config,
            &mut BuildRng::os(),
        )
        .map_err(|_| invalid())?,
        #[cfg(test)]
        None => advance_migration(store, state, targets, &config, &mut BuildRng::os())?,
        #[cfg(not(test))]
        None => return Err(invalid()),
    };
    let (kind, id) = match action.step() {
        AdvanceStep::Prove { transactions } => {
            // One proof per sync. A transfer waits until its scheduled tip,
            // keeping the anchor fresh even across a long suspension.
            let candidate = transactions.iter().map(|tx| tx.id()).find(|id| {
                at(state, *id).is_ok_and(|row| {
                    row.scheduled_height() <= store.tip
                        && row.spend_nullifiers().iter().all(|nf| {
                            store.notes.get(nf).is_some_and(|h| {
                                row.anchor_boundary().is_some() || *h + 3 <= store.tip
                            })
                        })
                })
            });
            match candidate {
                Some(id) if fresh_boundary(params, state, id, store)? => ("prove", Some(id)),
                _ => ("wait", None),
            }
        }
        AdvanceStep::Broadcast { id } => ("broadcast", Some(*id)),
        AdvanceStep::Rebuild { id } => ("rebuild", Some(*id)),
        AdvanceStep::Replan => ("replan", None),
        AdvanceStep::Reevaluate => ("sync", None),
        AdvanceStep::Waiting => ("wait", None),
        AdvanceStep::Complete => ("complete", None),
    };
    Ok((kind.to_owned(), id))
}

fn chosen(req: &Value) -> ResultOf<MigrationTransferId> {
    let id = req["id"]
        .as_u64()
        .and_then(|v| u32::try_from(v).ok())
        .ok_or_else(invalid)?;
    Ok(MigrationTransferId::new(id))
}

#[cfg(test)]
#[path = "fixture.rs"]
mod fixture;

pub(super) fn run(req: &Value) -> ResultOf<Value> {
    // ZIP 318 migration authorizations currently bind the primary account.
    if wallet_db::accounts::index(req).map_err(|_| invalid())? != 0 {
        return Err(invalid());
    }
    let network = read_network(req)?;
    let nu63 = crate::staged_regtest::read_activation_height(req, network)?;
    #[cfg(test)]
    if req.get("handle").is_none() {
        return match network {
            NetworkType::Main => run_for(Network::MainNetwork, req, None),
            NetworkType::Test => run_for(Network::TestNetwork, req, None),
            NetworkType::Regtest => run_for(regtest_params(nu63), req, None),
        };
    }
    let handle = req["handle"].as_str().ok_or_else(invalid)?;
    wallet_db::with_wallet(handle, |conn, params, account, delivery| {
        if delivery.is_some()
            || params.network_type() != network
            || (network == NetworkType::Regtest
                && params.activation_height(NetworkUpgrade::Nu6_3)
                    != regtest_params(nu63).activation_height(NetworkUpgrade::Nu6_3))
        {
            return Err(wallet_db::Unavailable);
        }
        let db = WalletDb::from_connection(&*conn, params, SystemClock, BuildRng::os());
        let tip = db
            .block_fully_scanned()?
            .map(|b| b.block_height())
            .ok_or(wallet_db::Unavailable)?;
        if req["engine"] != "cancel"
            && req["engine"] != "current"
            && (db.chain_height()? != Some(tip) || req["tip_height"] != u32::from(tip))
        {
            return Err(wallet_db::Unavailable);
        }
        let mut w = Wallet {
            conn,
            params,
            account,
        };
        if req["engine"] == "current" {
            let mut current = req.clone();
            current["tip_height"] = json!(u32::from(tip));
            return Ok(run_for(params, &current, Some(&mut w)));
        }
        Ok(run_for(params, req, Some(&mut w)))
    })
    .map_err(|_| invalid())?
}

fn run_for<P: Parameters + Copy>(
    params: P,
    req: &Value,
    mut wallet: Option<&mut Wallet>,
) -> ResultOf<Value> {
    let op = req["engine"].as_str().ok_or_else(invalid)?;
    let tip = height(&req["tip_height"])?;
    let chain = json!([
        req["network"],
        params
            .activation_height(NetworkUpgrade::Nu6_3)
            .map(u32::from)
    ]);
    let prev = &req["snapshot"];
    let mut state = if op == "current" {
        let w = wallet.as_deref_mut().ok_or_else(invalid)?;
        let Some(state) = w.store()?.get_migration().map_err(|_| invalid())? else {
            return Ok(json!({"snapshot":null}));
        };
        state
    } else if op == "commit" {
        if !prev.is_null() {
            return Err(invalid());
        }
        match wallet.as_deref_mut() {
            Some(w) => {
                if w.store()?.get_migration().map_err(|_| invalid())?.is_some() {
                    return Err(invalid());
                }
                let state = w.sign(req, tip, None)?;
                w.persist(&state)?;
                state
            }
            #[cfg(test)]
            None => fixture::sign(params, req, tip, Some(take_preview(req)?), None)?,
            #[cfg(not(test))]
            None => return Err(invalid()),
        }
    } else {
        if prev["chain"] != chain {
            return Err(invalid());
        }
        match wallet.as_deref_mut() {
            Some(w) => {
                if prev["state"]["instance"] != w.instance()? {
                    return Err(invalid());
                }
                w.load()?
            }
            #[cfg(test)]
            None => storage::decode(&prev["state"])?,
            #[cfg(not(test))]
            None => return Err(invalid()),
        }
    };
    let mut store = Store::new(tip, None);
    let mut built = Value::Null;
    let (mut action, mut id) = match op {
        "commit" | "current" => ("wait".to_owned(), None),
        "advance" | "cancel" if state.is_terminal() && wallet.is_some() => {
            ("complete".to_owned(), None)
        }
        _ if state.is_terminal() && wallet.is_some() => return Err(invalid()),
        "cancel" => {
            if let Some(w) = wallet.as_deref_mut() {
                w.recovery()?.cancel().map_err(|_| invalid())?;
                state = w.load()?;
            } else {
                state.mark_cancelled();
            }
            ("complete".to_owned(), None)
        }
        "broadcast" | "refused" => {
            let id = chosen(req)?;
            let row = at(&state, id)?;
            if prev["action"] != "broadcast"
                || prev["id"] != req["id"]
                || prev["tip"] != req["tip_height"]
                || row.state() != MigrationTxState::Proved
                || row.scheduled_height() > tip
                || row.expiry_height() <= tip
                || needs_review(&params, tip, &describe(&params, row)?)?
                || req["txid"] != row.txid().ok_or_else(invalid)?.to_string()
            {
                return Err(invalid());
            }
            if op == "broadcast" {
                state.mark_broadcast(id)
            } else {
                state.report_broadcast_failure(id, tip);
                if let Some(w) = wallet.as_deref_mut() {
                    w.persist(&state)?;
                }
            }
            ("wait".to_owned(), None)
        }
        "advance" | "prove" | "rebuild" => {
            let conflict = match wallet.as_deref_mut() {
                Some(w) => store.read(w, &state)?,
                #[cfg(test)]
                None => {
                    store.observe(req)?;
                    state.transactions().iter().any(|tx| {
                        tx.spend_nullifiers().iter().any(|nf| {
                            store
                                .spent
                                .get(nf)
                                .is_some_and(|spender| Some(*spender) != tx.txid())
                        })
                    })
                }
                #[cfg(not(test))]
                None => return Err(invalid()),
            };
            // A missing inclusion after rewind is different from a spent input.
            // Sweep the remaining mined transactions again on the current fork.
            let mut rewind = tip;
            if let Some(h) = req.get("rewind") {
                rewind = rewind.min(BlockHeight::from_u32(
                    h.as_u64()
                        .and_then(|n| n.try_into().ok())
                        .ok_or_else(invalid)?,
                ));
            }
            for row in state.transactions() {
                if let MigrationTxState::Mined { height, txid } = row.state() {
                    if store.mined_height(txid)? != Some(height) {
                        rewind = rewind.min(height - 1u32)
                    }
                }
            }
            state.truncate_to_height(rewind);
            let respace_from = req.get("respace_from").map(height).transpose()?;
            let mut next = drive(
                &params,
                wallet.as_deref_mut(),
                &mut store,
                &mut state,
                respace_from,
            )?;
            // The wallet promises to stop the entire schedule when any
            // planned input is spent elsewhere, including a later layer.
            if conflict
                || state.transactions().iter().any(|tx| {
                    // A fully scanned fork can also have lost a deposit outright.
                    // Wait for any producer inside the plan to settle first.
                    let funded = tx.depends_on().iter().all(|&parent| {
                        at(&state, parent)
                            .ok()
                            .and_then(|p| p.state().mined_height())
                            .is_some_and(|h| h + 3 <= tip)
                    });
                    funded
                        && match tx.state() {
                            MigrationTxState::Mined { .. } => false,
                            MigrationTxState::Broadcast { .. } => tx.expiry_height() <= tip,
                            _ => true,
                        }
                        && tx
                            .spend_nullifiers()
                            .iter()
                            .any(|nf| !store.notes.contains_key(nf))
                })
            {
                next = ("replan".into(), None);
            }
            if op != "advance" {
                let id = chosen(req)?;
                if next.0 != op || next.1 != Some(id) {
                    return Err(invalid());
                }
                if op == "prove" {
                    if needs_review(&params, tip, &describe(&params, at(&state, id)?)?)? {
                        return Err(invalid());
                    }
                    if let Some(w) = wallet.as_deref_mut() {
                        let tx = at(&state, id)?.txid().ok_or_else(invalid)?;
                        w.persist(&state)?;
                        w.recovery()?
                            .prove(tx)
                            .map_err(|_| err("prove_failed", "Wallet proof unavailable"))?;
                        state = w.load()?;
                        let instance = w.instance()?.parse().map_err(|_| invalid())?;
                        let (anchor, hash) = w
                            .recovery()?
                            .proof_anchor(instance, tx)
                            .map_err(|_| invalid())?
                            .ok_or_else(invalid)?;
                        built = json!({"id":u32::from(id),"anchor_height":anchor,"anchor_hash":hex::encode(hash)});
                    } else {
                        #[cfg(test)]
                        {
                            built = fixture::prove(&params, req, &mut store, &mut state, id)?;
                        }
                    }
                } else {
                    state = match wallet.as_deref_mut() {
                        Some(w) => w.sign(req, tip, Some((state, id)))?,
                        #[cfg(test)]
                        None => fixture::sign(params, req, tip, None, Some((state, id)))?,
                        #[cfg(not(test))]
                        None => return Err(invalid()),
                    };
                }
                next = drive(&params, wallet.as_deref_mut(), &mut store, &mut state, None)?;
            }
            // advance_migration persists terminal transitions. A second write
            // would create a different plan because no pending row remains.
            if !state.is_terminal() {
                if let Some(w) = wallet.as_deref_mut() {
                    w.persist(&state)?;
                }
            }
            next
        }
        _ => return Err(invalid()),
    };
    let mut rows = state
        .transactions()
        .iter()
        .map(|tx| describe(&params, tx))
        .collect::<ResultOf<Vec<_>>>()?;
    // The UI projection can lag any committed step. Only the native
    // receipt and proof checkpoint can establish the handoff and anchor.
    if let Some(w) = wallet.as_deref_mut() {
        let instance = w.instance()?.parse().map_err(|_| invalid())?;
        let recovery = w.recovery()?;
        for (row, tx) in rows.iter_mut().zip(state.transactions()) {
            if !matches!(
                tx.state(),
                MigrationTxState::Proved | MigrationTxState::Broadcast { .. }
            ) {
                continue;
            }
            let txid = tx.txid().ok_or_else(invalid)?;
            row["delivery"] = json!(recovery.status(txid).map_err(|_| invalid())?);
            if let Some((height, hash)) = recovery
                .proof_anchor(instance, txid)
                .map_err(|_| invalid())?
            {
                row["proof"] = json!([height, hex::encode(hash)]);
            }
        }
    }
    // An upgrade can invalidate a signature sooner than its wire expiry.
    // A new run requires review. Never reprice an already submitted tx.
    if !state.is_terminal() {
        for row in &rows {
            if row["state"] == "mined" || row["dead"] == true {
                continue;
            }
            let until = height(&row["until"])?;
            if needs_review(&params, tip, row)? {
                action = "replan".into();
                id = None;
                break;
            }
            if id.is_some_and(|n| row["id"] == u32::from(n))
                && action != "rebuild"
                && (height(&row["height"])? > tip
                    || height(&row["from"])? > tip + 1
                    || until <= tip)
            {
                action = "wait".into();
                id = None;
            }
        }
    }
    let reference = match wallet {
        Some(w) => json!({"version":1,"instance":w.instance()?}),
        #[cfg(test)]
        None => storage::encode(&state),
        #[cfg(not(test))]
        None => return Err(invalid()),
    };
    let residual = state
        .preparation()
        .residual_notes()
        .iter()
        .map(|v| u64::from(*v))
        .sum::<u64>();
    Ok(json!({"snapshot":{"chain":chain,"state":reference,
        "residual":residual, "status":state.status().as_ref(),
        "upcoming":upcoming(&state, tip, id),
        "tip":u32::from(tip),"rows":rows,"action":action,"id":id.map(u32::from)},"built":built}))
}

pub(super) fn upcoming(
    state: &MigrationState,
    tip: BlockHeight,
    id: Option<MigrationTransferId>,
) -> Option<Value> {
    // This is the next proof to display, never permission to send. Prefer
    // the driver's choice, then transactions whose own producers have mined.
    state
        .transaction_statuses(DuenessTargets::at(tip + 1))
        .into_iter()
        .filter(|tx| tx.state() == MigrationTxState::Signed)
        .filter_map(|tx| {
            let waits = match tx.blocked_on() {
                Some(Blocker::Dependencies) => true,
                None | Some(Blocker::Schedule | Blocker::AnchorBoundary) => false,
                _ => return None,
            };
            Some((
                id != Some(tx.id()),
                waits,
                tx.scheduled_height(),
                u32::from(tx.id()),
            ))
        })
        .min()
        .map(|(_, waits, _, id)| json!({"id": id, "waits": waits}))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preview_cannot_offer_a_schedule_that_cannot_be_signed() {
        let req = json!({"engine":"preview","network":"regtest","tip_height":117,
            "regtest_nu63_activation_height":122,
            "note_values":[1_015_000],"nullifiers":["01".repeat(32)]});
        assert!(
            matches!(plan_zip318_migration_json(&req), Err((category, _)) if category == "review_required")
        );
    }

    #[test]
    fn signing_uses_only_reviewed_mature_notes_even_when_more_arrive() {
        use zcash_client_backend::data_api::testing::{
            orchard::OrchardPoolTester, pool::ShieldedPoolTester, AddressType, TestBuilder,
        };
        use zcash_client_sqlite::testing::{db::TestDbFactory, BlockCache};
        use zcash_primitives::block::BlockHash;
        let params = WalletNetwork::regtest(100_000);
        let mut sim = TestBuilder::new()
            .with_network(
                TestBuilder::<(), ()>::DEFAULT_NETWORK
                    .activating_through(NetworkUpgrade::Nu6_3, 100_000u32.into())
                    .unwrap(),
            )
            .with_data_store_factory(TestDbFactory::file_backed())
            .with_block_cache(BlockCache::new())
            .with_account_from_sapling_activation(BlockHash([0; 32]))
            .build();
        let key = OrchardPoolTester::test_account_fvk(&sim);
        let amount = Zatoshis::const_from_u64(100_015_000);
        let (first, _, mature) =
            sim.generate_next_block(&key, AddressType::DefaultExternal, amount);
        sim.scan_cached_blocks(first, 1);
        sim.generate_and_scan_empty_blocks(3);
        let (tip, _, recent) = sim.generate_next_block(&key, AddressType::DefaultExternal, amount);
        sim.scan_cached_blocks(tip, 1);
        let mut conn = Connection::open(sim.wallet().conn().path().unwrap()).unwrap();
        rusqlite::vtab::array::load_module(&conn).unwrap();
        let mut wallet = Wallet {
            conn: &mut conn,
            params,
            account: sim.test_account().unwrap().id(),
        };
        let mut sign = |notes: Vec<Nf>| {
            let preview = plan_zip318_migration_json(&json!({
                "engine":"preview", "network":"regtest", "tip_height":u32::from(tip),
                "regtest_nu63_activation_height":100_000, "note_values":vec![100_015_000; notes.len()],
                "nullifiers":notes.iter().map(hex::encode).collect::<Vec<_>>()
            })).unwrap();
            wallet.sign(
                &json!({"seed":"00".repeat(32),"ticket":preview["ticket"]}),
                tip,
                None,
            )
        };
        let a = mature.to_bytes();
        let b = recent.to_bytes();
        assert!(
            sign(vec![b]).is_err(),
            "equal amounts cannot substitute another note"
        );
        assert!(
            sign(vec![a]).is_ok(),
            "an unrelated receipt cannot block signing"
        );
        assert!(
            sign(vec![a, b]).is_err(),
            "recent funding must wait for its anchor"
        );
        let state = sign(vec![a]).unwrap();
        wallet.persist(&state).unwrap();
        let mut req = json!({"engine":"current", "network":"regtest", "tip_height":u32::from(tip)});
        let loaded = run_for(params, &req, Some(&mut wallet)).unwrap();
        req["engine"] = json!("advance");
        req["snapshot"] = loaded["snapshot"].clone();
        // No Dart note set or spend index. The plan's funding is in WalletDb.
        let result = run_for(params, &req, Some(&mut wallet)).unwrap();
        assert_ne!(result["snapshot"]["action"], "replan");
        assert_eq!(result["snapshot"]["state"], req["snapshot"]["state"]);
    }

    #[test]
    fn rejects_unissued_preview_before_signing() {
        let bad = json!({"engine": "commit", "network": "regtest", "tip_height": 200,
                     "ticket":"00".repeat(32)});
        let e = plan_zip318_migration_json(&bad).unwrap_err();
        assert_eq!(e.0, "unknown_preview");
    }

    #[test]
    fn signing_observes_the_branch_margin_and_the_separate_fee_reduction() {
        let main = Network::MainNetwork;
        let nu8 = main.activation_height(NetworkUpgrade::Nu8).unwrap();
        let tip = nu8 - 100u32;
        assert!(signing_window(&main, tip, nu8 - 12u32));
        assert!(!signing_window(&main, tip, nu8 - 11u32));
        assert!(!signing_window(&main, tip, nu8));
        assert!(signing_window(&main, nu8 - 1u32, nu8));
        let fee_change = BlockHeight::from_u32(3_590_000);
        assert!(signing_window(&main, fee_change - 20u32, fee_change - 2u32));
        assert!(!signing_window(
            &main,
            fee_change - 20u32,
            fee_change - 1u32
        ));
        let regtest = regtest_params(Some(122));
        assert!(!signing_window(&regtest, 120.into(), 600.into()));
        assert!(signing_window(&regtest, 121.into(), 600.into()));
    }

    #[test]
    fn a_shift_over_the_fee_reduction_requires_review_before_proving() {
        let mut row = json!({"kind":"preparation","state":"signed","height":3_589_999,
        "until":3_600_000,"expiry":3_600_000,"fee":80_000});
        assert!(needs_review(&Network::MainNetwork, 3_589_998.into(), &row).unwrap());
        row["state"] = json!("proved");
        assert!(needs_review(&Network::MainNetwork, 3_589_999.into(), &row).unwrap());
        row["state"] = json!("broadcast");
        assert!(!needs_review(&Network::MainNetwork, 3_589_999.into(), &row).unwrap());
    }

    #[test]
    fn only_the_first_handoff_requires_an_in_window_boundary() {
        let params = regtest_params(Some(1));
        let mut row = json!({"kind":"transfer","state":"proved","height":300,
        "until":2000,"expiry":2000,"fee":15_000,"anchor":144});
        assert!(!needs_review(&params, 720.into(), &row).unwrap());
        assert!(needs_review(&params, 864.into(), &row).unwrap());
        row["state"] = json!("broadcast");
        assert!(!needs_review(&params, 864.into(), &row).unwrap());
    }
}
