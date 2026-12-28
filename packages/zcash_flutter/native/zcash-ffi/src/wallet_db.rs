//! A native handle owns one encrypted wallet and its exclusive writer lease.
//! Closing the handle revokes access and waits for any active call to finish.
pub(crate) mod accounts;
pub(crate) mod selection;
#[cfg(test)]
mod sync_tests;
#[cfg(test)]
mod transparent_tests;
mod views;
use crate::wallet_recovery::{Delivery, Recovery};
use base64::{engine::general_purpose::STANDARD, Engine};
use prost::Message;
use rand_core::TryRng;
use rusqlite::{ffi, Connection, OpenFlags};
use schemerz_rusqlite::RusqliteMigration;
pub(crate) use selection::verify_notes;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    sync::{Arc, LazyLock, Mutex},
};
use std::{collections::HashSet, fs, path::Path};
use uuid::Uuid;
use zcash_client_backend::{
    data_api::chain::{self, BlockSource},
    proto::compact_formats::CompactBlock,
};
use zcash_client_backend::{
    data_api::{
        Account, AccountBirthday, AccountPurpose, OutputStatusFilter, TransactionDataRequest,
        WalletRead, WalletWrite,
    },
    proto::service::TreeState,
};
use zcash_client_sqlite::{error::SqliteClientError, AccountUuid};
use zcash_client_sqlite::{
    util::SystemClock,
    wallet::init::{WalletMigrationError, WalletMigrator},
    WalletDb,
};
use zcash_keys::address::TransparentReceiver;
use zcash_primitives::transaction::Transaction;
use zcash_protocol::consensus::NetworkUpgrade;
use zcash_protocol::consensus::{BlockHeight, BranchId};
use zcash_protocol::consensus::{MainNetwork, NetworkType, Parameters, TestNetwork};

pub(crate) fn confirmations() -> zcash_client_backend::data_api::wallet::ConfirmationsPolicy {
    // Stack uses the same anchor for preview, confirmation, and balances.
    zcash_client_backend::data_api::wallet::ConfirmationsPolicy::new_symmetrical(
        std::num::NonZeroU32::new(4).unwrap(),
        false,
    )
}

/// What the tables of a wallet's file hold. A file of another format is
/// refused: one of format 2 was scanned without the transparent data of the
/// blocks, and would show too little money.
const FORMAT: u32 = 3;

struct WalletIdentity;

impl schemerz::Migration<Uuid> for WalletIdentity {
    fn id(&self) -> Uuid {
        Uuid::from_u128(0x63deee57_0b23_41b7_8937_f2f8dd811312)
    }
    fn dependencies(&self) -> HashSet<Uuid> {
        HashSet::new()
    }
    fn description(&self) -> &'static str {
        "Bind this wallet to the app instance and network."
    }
}

impl RusqliteMigration for WalletIdentity {
    type Error = WalletMigrationError;
    fn up(&self, tx: &rusqlite::Transaction) -> Result<(), Self::Error> {
        tx.execute_batch(
            "CREATE TABLE ext_stack_identity(
             id INTEGER PRIMARY KEY CHECK(id = 1),
             wallet TEXT NOT NULL, network TEXT NOT NULL, format INTEGER NOT NULL,
             fingerprint TEXT NOT NULL, activation INTEGER, birthday BLOB
        );
        CREATE TABLE ext_stack_data(
            kind TEXT PRIMARY KEY NOT NULL,
            revision INTEGER NOT NULL DEFAULT 0,
            value TEXT
        );
        INSERT INTO ext_stack_data (kind) VALUES ('pending')",
        )?;
        tx.execute_batch(crate::wallet_recovery::WALLET_RECOVERY_SCHEMA)?;
        Ok(())
    }
}

// Errors from SQL, the file system and key decoding can contain wallet data.
#[derive(Debug)]
pub struct Unavailable;
type ResultOf<T> = Result<T, Unavailable>;

fn string<'a>(req: &'a Value, name: &str) -> ResultOf<&'a str> {
    req[name]
        .as_str()
        .filter(|v| !v.is_empty() && !v.contains('\0'))
        .ok_or(Unavailable)
}

fn database_path(req: &Value) -> ResultOf<std::path::PathBuf> {
    let path = Path::new(string(req, "path")?);
    // Platform APIs can return a system alias, including Android's primary
    // user directory. Check its precise destination. Every remaining path
    // component still has to pass the no-link checks.
    #[cfg(any(target_vendor = "apple", target_os = "android"))]
    for (alias, physical) in [
        #[cfg(target_vendor = "apple")]
        ("/var", "/private/var"),
        #[cfg(target_vendor = "apple")]
        ("/tmp", "/private/tmp"),
        #[cfg(target_os = "android")]
        ("/data/user/0", "/data/data"),
    ] {
        if let Ok(suffix) = path.strip_prefix(alias) {
            if fs::canonicalize(alias).is_ok_and(|p| p == Path::new(physical)) {
                return Ok(Path::new(physical).join(suffix));
            }
        }
    }
    Ok(path.to_path_buf())
}

fn lease(path: &Path) -> ResultOf<fs::File> {
    let parent = path.parent().ok_or(Unavailable)?;
    if !path.is_absolute()
        || path
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
        || !parent
            .ancestors()
            .all(|d| d.symlink_metadata().is_ok_and(|m| m.is_dir()))
    {
        return Err(Unavailable);
    }
    let lock_path = path.as_os_str().to_str().ok_or(Unavailable)?.to_owned() + ".lock";
    let mut options = fs::OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    if Path::new(&lock_path).is_symlink() {
        return Err(Unavailable);
    }
    let lock = options.open(&lock_path).map_err(|_| Unavailable)?;
    lock.try_lock().map_err(|_| Unavailable)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let m = lock.metadata().map_err(|_| Unavailable)?;
        let current = fs::symlink_metadata(&lock_path).map_err(|_| Unavailable)?;
        if !m.is_file() || m.nlink() != 1 || (m.dev(), m.ino()) != (current.dev(), current.ino()) {
            return Err(Unavailable);
        }
    }
    Ok(lock)
}

// Deletion is also used after an interrupted creation when no key exists.
fn delete(req: &Value) -> ResultOf<Value> {
    let path = database_path(req)?;
    let wallet = string(req, "wallet")?;
    let parent = path.parent().ok_or(Unavailable)?;
    if wallet.contains(['/', '\\', ':'])
        || matches!(wallet, "." | "..")
        || path.file_name().and_then(|s| s.to_str()) != Some(&format!("{wallet}.db"))
        || parent.file_name().and_then(|s| s.to_str()) != Some("zcash")
    {
        return Err(Unavailable);
    }
    let _guard = lease(&path)?;
    let mut files = Vec::new();
    for suffix in ["-wal", "-shm", "-journal", "", ".lock"] {
        let mut p = path.as_os_str().to_owned();
        p.push(suffix);
        match fs::symlink_metadata(&p) {
            Ok(m) if m.is_file() => files.push(p),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            _ => return Err(Unavailable),
        }
    }
    for file in files {
        fs::remove_file(file).map_err(|_| Unavailable)?;
    }
    Ok(json!({}))
}

fn open(path: &Path, key: &[u8; 32], create: bool) -> ResultOf<Connection> {
    for suffix in ["-wal", "-shm", "-journal"] {
        let mut sidecar = path.as_os_str().to_owned();
        sidecar.push(suffix);
        match fs::symlink_metadata(sidecar) {
            Ok(m) if !create && m.is_file() => (),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            _ => return Err(Unavailable),
        }
    }
    if create {
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        options.open(path).map_err(|_| Unavailable)?;
    } else if !path
        .symlink_metadata()
        .is_ok_and(|m| m.is_file() && m.len() > 0)
    {
        return Err(Unavailable);
    }
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )
    .map_err(|_| Unavailable)?;
    // sqlite3_key copies the 32 bytes synchronously. No key goes into SQL text.
    if unsafe { ffi::sqlite3_key(conn.handle(), key.as_ptr().cast(), 32) } != ffi::SQLITE_OK {
        return Err(Unavailable);
    }
    let version: String = conn
        .query_row("PRAGMA cipher_version", [], |r| r.get(0))
        .map_err(|_| Unavailable)?;
    if version.is_empty() {
        return Err(Unavailable);
    }
    conn.query_row("SELECT count(*) FROM sqlite_master", [], |_| Ok(()))
        .map_err(|_| Unavailable)?;
    conn.execute_batch(
        "PRAGMA temp_store = MEMORY; PRAGMA foreign_keys = ON; PRAGMA synchronous = FULL; PRAGMA locking_mode = EXCLUSIVE; BEGIN EXCLUSIVE; COMMIT;",
    )
    .map_err(|_| Unavailable)?;
    rusqlite::vtab::array::load_module(&conn).map_err(|_| Unavailable)?;
    Ok(conn)
}

#[derive(Clone, Copy)]
pub(crate) struct WalletNetwork {
    kind: NetworkType,
    activation: Option<u32>,
}

#[cfg(test)]
impl WalletNetwork {
    pub(crate) fn regtest(activation: u32) -> Self {
        Self {
            kind: NetworkType::Regtest,
            activation: Some(activation),
        }
    }
}

impl Parameters for WalletNetwork {
    fn network_type(&self) -> NetworkType {
        self.kind
    }
    fn activation_height(&self, nu: NetworkUpgrade) -> Option<BlockHeight> {
        match self.kind {
            NetworkType::Main => MainNetwork.activation_height(nu),
            NetworkType::Test => TestNetwork.activation_height(nu),
            NetworkType::Regtest => {
                crate::staged_regtest::params(self.activation).activation_height(nu)
            }
        }
    }
}

struct Wallet {
    conn: Connection,
    opened: fs::Metadata,
    params: WalletNetwork,
    account: Option<AccountUuid>,
    secondary: Vec<AccountUuid>,
    delivery: Option<Delivery>,
    prepared: Option<crate::wallet_delivery::Prepared>,
    // Drop this last, after SQLite closes the database and any hot journal.
    _lease: fs::File,
}

type Session = Arc<Mutex<Option<Wallet>>>;
static SESSIONS: LazyLock<Mutex<HashMap<String, Session>>> = LazyLock::new(Mutex::default);

fn session(handle: &str) -> ResultOf<Session> {
    SESSIONS
        .lock()
        .map_err(|_| Unavailable)?
        .get(handle)
        .cloned()
        .ok_or(Unavailable)
}

pub(crate) fn with_wallet<T>(
    request: &Value,
    f: impl FnOnce(&mut Connection, WalletNetwork, AccountUuid, &mut Option<Delivery>) -> ResultOf<T>,
) -> ResultOf<T> {
    with_payment(request, |conn, params, account, delivery, _| {
        f(conn, params, account, delivery)
    })
}

pub(crate) fn with_payment<T>(
    request: &Value,
    f: impl FnOnce(
        &mut Connection,
        WalletNetwork,
        AccountUuid,
        &mut Option<Delivery>,
        &mut Option<crate::wallet_delivery::Prepared>,
    ) -> ResultOf<T>,
) -> ResultOf<T> {
    let session = session(string(request, "handle")?)?;
    let mut guard = session.lock().map_err(|_| Unavailable)?;
    let wallet = guard.as_mut().ok_or(Unavailable)?;
    wallet.check_file()?;
    // Check the original request under the writer lock before applying any
    // single-account defaults, including for ZIP 318 and retry attempts.
    if request.get("account_index").is_none() && !wallet.secondary.is_empty() {
        return Err(Unavailable);
    }
    let owner = wallet.account_at(accounts::index(request)?)?;
    if wallet.delivery.as_ref().is_some_and(|d| d.owner() != owner)
        || wallet.prepared.as_ref().is_some_and(|p| p.owner != owner)
    {
        return Err(Unavailable);
    }
    f(
        &mut wallet.conn,
        wallet.params,
        owner,
        &mut wallet.delivery,
        &mut wallet.prepared,
    )
}

impl Wallet {
    // An exclusive SQLite connection may answer from its cache after file
    // replacement or truncation. Such a wallet must not authorize a spend.
    fn check_file(&self) -> ResultOf<()> {
        let path = self.conn.path().ok_or(Unavailable)?;
        let current = fs::symlink_metadata(path).map_err(|_| Unavailable)?;
        if !current.is_file() || current.len() < 4096 {
            return Err(Unavailable);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if current.nlink() != 1
                || (current.dev(), current.ino()) != (self.opened.dev(), self.opened.ino())
            {
                return Err(Unavailable);
            }
        }
        #[cfg(not(unix))]
        if self.opened.created().ok() != current.created().ok() {
            return Err(Unavailable);
        }
        Ok(())
    }
    fn db(
        &mut self,
    ) -> WalletDb<
        &mut Connection,
        WalletNetwork,
        SystemClock,
        rand_core::UnwrapErr<rand::rngs::SysRng>,
    > {
        use zcash_keys::keys::transparent::gap_limits::GapLimits;

        // A scan finds what pays an address it watches: those through this many
        // past the last one used, on both BIP 44 branches. The usual gap is 20.
        // Payments need not be mined in the order in which their addresses were
        // handed out, and one that is mined before its address is watched takes
        // a rescan to find. No server learns of these addresses.
        let gap = std::num::NonZeroU32::new(200).unwrap();
        let defaults = GapLimits::default();
        WalletDb::from_connection(
            &mut self.conn,
            self.params,
            SystemClock,
            rand_core::UnwrapErr(rand::rngs::SysRng),
        )
        .with_gap_limits(GapLimits::new(
            gap,
            gap,
            defaults.ephemeral(),
            defaults.pq_external(),
        ))
    }

    fn connect(req: &Value, key: &[u8; 32], create: bool) -> ResultOf<Self> {
        let path = database_path(req)?;
        let wallet = string(req, "wallet")?;
        let network = string(req, "network")?;
        let fingerprint = string(req, "fingerprint")?;
        let kind = crate::parse_network_type_label(network).ok_or(Unavailable)?;
        let activation =
            crate::staged_regtest::read_activation_height(req, kind).map_err(|_| Unavailable)?;
        let lease = lease(&path)?;
        #[cfg(target_vendor = "apple")]
        crate::backup::exclude_directory(path.parent().ok_or(Unavailable)?)?;
        let mut instance = Self {
            conn: open(&path, key, create)?,
            opened: fs::symlink_metadata(&path).map_err(|_| Unavailable)?,
            params: WalletNetwork { kind, activation },
            account: None,
            secondary: Vec::new(),
            delivery: None,
            prepared: None,
            _lease: lease,
        };
        let migrate = |instance: &mut Self| {
            WalletMigrator::new()
                .with_external_migrations(vec![
                    Box::new(WalletIdentity),
                    Box::new(accounts::AccountsMigration),
                ])
                .init_or_migrate(&mut instance.db())
                .map_err(|_| Unavailable)
        };
        if create {
            migrate(&mut instance)?;
            instance.conn.execute(
                "INSERT INTO ext_stack_identity VALUES(1,?,?,?,?,?,NULL)",
                (wallet, network, FORMAT, fingerprint, activation),
            )?;
        }
        let birthday:Option<Vec<u8>>=instance.conn.query_row(
            "SELECT birthday FROM ext_stack_identity WHERE id=1 AND wallet=? AND network=? AND format=? AND fingerprint=? AND activation IS ?",
            (wallet,network,FORMAT,fingerprint,activation), |r|r.get(0))?;
        if !create {
            // A store made by an earlier release takes the schema migrations
            // added since, once it is known to be this wallet's. A change that
            // the migrator cannot carry needs a new `FORMAT`.
            migrate(&mut instance)?;
        }
        instance.verify_accounts(birthday)?;
        instance.check_file()?;
        Ok(instance)
    }

    fn verify_ufvk(&self, ufvk: &str) -> ResultOf<()> {
        let network = crate::network_type_label(self.params.kind);
        let digest = Sha256::digest(format!(
            "zcash-account-fingerprint-v1\0{network}\0{}\0{ufvk}",
            0
        ));
        self.conn.query_row(
            "SELECT 1 FROM ext_stack_identity WHERE fingerprint=?",
            [hex::encode(digest)],
            |_| Ok(()),
        )?;
        Ok(())
    }

    fn initialize(&mut self, req: &Value) -> ResultOf<Value> {
        let encoded = string(req, "ufvk")?;
        self.verify_ufvk(encoded)?;
        let ufvk = crate::ufvk_for_network_type(encoded, self.params.kind).ok_or(Unavailable)?;
        let prior = tree_state(
            &req["birthday"],
            crate::network_type_label(self.params.kind),
        )?;
        let bytes = prior.encode_to_vec();
        let birthday = AccountBirthday::from_treestate(prior, None).map_err(|_| Unavailable)?;
        let existing = self.account;
        let id = self
            .db()
            .transactionally_with_extension(|db, ext| -> ResultOf<_> {
                if let Some(id) = existing {
                    ext.query_row(
                        "SELECT 1 FROM ext_stack_identity WHERE birthday=?",
                        [&bytes],
                        |_| Ok(()),
                    )?;
                    return Ok(id);
                }
                let imported = db.import_account_ufvk(
                    "Stack",
                    &ufvk,
                    &birthday,
                    AccountPurpose::Spending { derivation: None },
                    None,
                )?;
                if ext.execute(
                    "UPDATE ext_stack_identity SET birthday=? WHERE birthday IS NULL",
                    [&bytes],
                )? != 1
                {
                    return Err(Unavailable);
                }
                Ok(imported.id())
            })?;
        self.account = Some(id);
        self.info()
    }

    fn prior(&self) -> ResultOf<TreeState> {
        let encoded: Vec<u8> = self.conn.query_row(
            "SELECT birthday FROM ext_stack_identity WHERE id=1",
            [],
            |row| row.get(0),
        )?;
        TreeState::decode(&*encoded).map_err(|_| Unavailable)
    }

    /// The range to scan next on a chain that ends at `tip`, from the queue of
    /// ranges that upstream keeps. The lowest comes first, whatever its
    /// priority: the callers read the wallet as one that is scanned from its
    /// birthday without a gap.
    fn next(&mut self, req: &Value) -> ResultOf<Value> {
        let tip = height(&req["tip"])?;
        let limit = height(&req["limit"])?;
        let mut result = self.info()?;
        let Some(birthday) = result["birthday"].as_u64() else {
            return Ok(result);
        };
        let from = result["scanned"].as_u64().map_or(birthday, |h| h + 1);
        if from > u64::from(u32::from(tip)) {
            return Ok(result);
        }
        // The tip is stored with the blocks that reach it, see `scan`: no
        // payment is prepared while it is above the last scanned block. An
        // error rolls this transaction back.
        let mut ranges = None;
        let _ = self
            .db()
            .transactionally_with_extension(|db, _| -> ResultOf<()> {
                db.update_chain_tip(tip)?;
                ranges = Some(db.suggest_scan_ranges()?);
                Err(Unavailable)
            });
        let range = ranges
            .ok_or(Unavailable)?
            .into_iter()
            .map(|r| r.block_range().clone())
            .min_by_key(|r| r.start)
            // Every block below `from` is scanned. A queue that does not go
            // on there has lost blocks, which must not pass for a wallet that
            // is up to date.
            .filter(|r| u64::from(u32::from(r.start)) == from)
            .ok_or(Unavailable)?;
        let end = range.end.min(tip + 1).min(range.start + u32::from(limit));
        if end <= range.start {
            return Err(Unavailable);
        }
        result["start"] = json!(u32::from(range.start));
        result["end"] = json!(u32::from(end) - 1);
        Ok(result)
    }

    /// The hash of a scanned block, or of the block before the birthday.
    fn block(&mut self, req: &Value) -> ResultOf<Value> {
        let height = height(&req["height"])?;
        let hash = match self.db().get_block_hash(height)? {
            None if self.account.is_some() => {
                let birth = self.prior()?.to_chain_state().map_err(|_| Unavailable)?;
                (birth.block_height() == height).then(|| birth.block_hash())
            }
            hash => hash,
        };
        Ok(json!({"hash":hash.map(|h| hex::encode(h.0))}))
    }

    /// Scans `blocks`, which follow the block of `prior`, or the birthday's
    /// when there is no `prior`. Blocks that do not continue the chain of the
    /// wallet are not stored, and the reply is the height they part at, a
    /// `reorg`. Otherwise it is the block that the wallet is `scanned` up to.
    ///
    /// That is not always the last one. Blocks can bring an address into view
    /// that an older transaction of the wallet pays too. No block was searched
    /// for a spend of that coin, so the wallet goes back to its birthday.
    fn scan(&mut self, req: &Value) -> ResultOf<Value> {
        self.account.ok_or(Unavailable)?;
        let params = self.params;
        let birthday = self.prior()?;
        let prior = match req.get("prior") {
            Some(prior) => tree_state(prior, crate::network_type_label(params.kind))?,
            None => birthday.clone(),
        };
        let anchor = prior.to_chain_state().map_err(|_| Unavailable)?;
        let from = anchor.block_height() + 1;
        // Without this block the scan would leave a gap below it.
        let held = self.block(&json!({"height":prior.height}))?["hash"].take();
        if held.is_null()
            || (prior.height == birthday.height && prior.hash == birthday.hash && prior != birthday)
        {
            return Err(Unavailable);
        }
        let blocks = Batch::read(&req["blocks"])?;
        let first = blocks.0.first().ok_or(Unavailable)?;
        if first.height() != from {
            return Err(Unavailable);
        }
        // Upstream keeps no hash of the block before the birthday, and does
        // not look at the hash of the tree state.
        if held != hex::encode(anchor.block_hash().0) || held != hex::encode(first.prev_hash().0) {
            return Ok(json!({"reorg":u32::from(from)}));
        }
        let end = blocks.0.last().ok_or(Unavailable)?.height();
        let mut reorg = None;
        // Upstream makes no tree checkpoints far below the tip it knows, and
        // a rewind then leaves the leaves of the abandoned blocks. So the tip
        // moves with the scan.
        let result = self
            .db()
            .transactionally_with_extension(|db, ext| -> ResultOf<_> {
                // The coins from blocks below these, spent ones too.
                let older_coins = || {
                    ext.query_row(
                        "SELECT COUNT(*) FROM transparent_received_outputs o
                         JOIN transactions t ON t.id_tx=o.transaction_id
                         WHERE t.mined_height<?",
                        [u32::from(from)],
                        |r| r.get::<_, u32>(0),
                    )
                };
                let known = older_coins()?;
                db.update_chain_tip(end)?;
                let mut watched = db.get_transparent_receiver_accounts()?;
                loop {
                    chain::scan_cached_blocks(&params, &blocks, db, from, &anchor, blocks.0.len())
                        .map_err(|e| {
                            if let chain::error::Error::Scan(e) = e {
                                if e.is_continuity_error() {
                                    reorg = Some(u32::from(e.at_height()));
                                }
                            }
                            Unavailable
                        })?;
                    // Upstream looks for the addresses watched when it starts.
                    // A payment brings more into view, and these blocks may
                    // pay those too.
                    let before =
                        std::mem::replace(&mut watched, db.get_transparent_receiver_accounts()?);
                    if !blocks.pays(|to| watched.contains_key(to) && !before.contains_key(to)) {
                        break;
                    }
                }
                if db
                    .block_fully_scanned()?
                    .is_none_or(|b| b.block_height() < end)
                {
                    return Err(Unavailable);
                }
                if older_coins()? != known {
                    // The coins and the addresses stay in the database.
                    let birthday = birthday.to_chain_state().map_err(|_| Unavailable)?;
                    let scanned = u32::from(birthday.block_height());
                    db.truncate_to_chain_state(birthday)?;
                    return Ok(json!({"scanned":scanned}));
                }
                // A payment to a TEX address goes through an ephemeral address
                // of the wallet (ZIP 320). Upstream holds the coin there back
                // for the second transaction until that one has expired, and
                // asks for a check that the coin is unspent. These blocks are
                // that check.
                for request in db.transaction_data_requests()? {
                    if let TransactionDataRequest::TransactionsInvolvingAddress(check) = request {
                        if check.output_status_filter() == &OutputStatusFilter::Unspent {
                            db.notify_address_checked(check, end)?;
                        }
                    }
                }
                Ok(json!({"scanned":u32::from(end)}))
            });
        match reorg {
            Some(height) => Ok(json!({"reorg":height})),
            None => result,
        }
    }

    fn rewind(&mut self, req: &Value) -> ResultOf<Value> {
        let target = match req.get("height") {
            Some(Value::Null) => None,
            Some(value) => Some(
                value
                    .as_u64()
                    .and_then(|n| u32::try_from(n).ok())
                    .ok_or(Unavailable)?,
            ),
            None => return Err(Unavailable),
        };
        let birthday = self.account.map(|_| self.prior()).transpose()?;
        let supplied = req
            .get("prior")
            .map(|v| tree_state(v, crate::network_type_label(self.params.kind)))
            .transpose()?;
        self.db()
            .transactionally_with_extension(|db, ext| -> ResultOf<_> {
                if let Some(birth) = birthday {
                    let h = target.map(u64::from).unwrap_or(birth.height);
                    if h == birth.height {
                        let prior = supplied.unwrap_or(birth);
                        if prior.height != h {
                            return Err(Unavailable);
                        }
                        db.truncate_to_chain_state(
                            prior.to_chain_state().map_err(|_| Unavailable)?,
                        )?;
                        ext.execute(
                            "UPDATE ext_stack_identity SET birthday=? WHERE id=1",
                            [prior.encode_to_vec()],
                        )?;
                    } else {
                        let height =
                            BlockHeight::from_u32(u32::try_from(h).map_err(|_| Unavailable)?);
                        if h < birth.height
                            || db
                                .block_fully_scanned()?
                                .is_none_or(|b| b.block_height() < height)
                        {
                            return Err(Unavailable);
                        }
                        if let Some(prior) = supplied {
                            let state = prior.to_chain_state().map_err(|_| Unavailable)?;
                            if state.block_height() != height
                                || db.get_block_hash(height)? != Some(state.block_hash())
                            {
                                return Err(Unavailable);
                            }
                            db.truncate_to_chain_state(state)?;
                        } else if db.truncate_to_height(height)? != height {
                            return Err(Unavailable);
                        }
                    }
                } else if target.is_some() || supplied.is_some() {
                    return Err(Unavailable);
                }
                Ok(())
            })?;
        self.info()
    }

    fn balances(&mut self, id: AccountUuid) -> ResultOf<Value> {
        use zcash_client_backend::data_api::{AccountBalance, Balance};
        let snapshot = self
            .db()
            .get_wallet_snapshot(confirmations())?
            .ok_or(Unavailable)?;
        let account = snapshot
            .account_balances()
            .get(&id)
            .unwrap_or(&AccountBalance::ZERO);
        let report = |b: &Balance| json!({"total":b.total().into_u64(),"spendable":b.spendable_value().into_u64()});
        Ok(json!({
            "transparent":report(&account.unshielded_balance()),
            "sapling":report(account.sapling_balance()),
            "orchard":report(account.orchard_balance()),
            "ironwood":report(account.ironwood_balance()),
        }))
    }

    fn info(&mut self) -> ResultOf<Value> {
        let birthday = self
            .account
            .map(|id| self.db().get_account_birthday(id))
            .transpose()?
            .map(u32::from);
        let last = self.db().block_fully_scanned()?;
        // The last scanned block, or the one before the birthday.
        let hash = match (&last, birthday) {
            (Some(block), _) => json!(hex::encode(block.block_hash().0)),
            (None, Some(birthday)) => self.block(&json!({"height":birthday - 1}))?["hash"].take(),
            _ => Value::Null,
        };
        let scanned = last.map(|b| u32::from(b.block_height()));
        Ok(
            json!({"birthday":birthday,"scanned":scanned,"hash":hash, "account_count":self.secondary.len()+usize::from(self.account.is_some())}),
        )
    }

    /// The document that the application keeps in the wallet's file, and its
    /// revision.
    fn read(&self) -> ResultOf<Value> {
        let (revision, encoded): (i64, Option<String>) = self.conn.query_row(
            "SELECT revision,value FROM ext_stack_data WHERE kind='pending'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        let value = encoded
            .map(|s| serde_json::from_str::<Value>(&s))
            .transpose()
            .map_err(|_| Unavailable)?;
        Ok(json!({"revision":revision,"value":value}))
    }

    /// Replaces the document of the application, if it still has the revision
    /// that the new one was made from.
    fn write(&mut self, req: &Value) -> ResultOf<Value> {
        let revision = req["revision"].as_i64().ok_or(Unavailable)?;
        let next = revision.checked_add(1).ok_or(Unavailable)?;
        let value = match req.get("value") {
            Some(v) if v.is_object() => Some(v.to_string()),
            Some(Value::Null) => None,
            _ => return Err(Unavailable),
        };
        let sql = "UPDATE ext_stack_data SET value=?,revision=?
                   WHERE kind='pending' AND revision=?";
        if self.conn.execute(sql, (value, next, revision))? != 1 {
            return Err(Unavailable);
        }
        Ok(json!({"revision":next}))
    }
}

/// A whole transaction of the block at `height`, which decides its branch.
fn read_mined(params: &WalletNetwork, raw: &[u8], height: BlockHeight) -> ResultOf<Transaction> {
    let branch = BranchId::for_height(params, height);
    let mut reader = raw;
    Transaction::read(&mut reader, branch)
        .ok()
        .filter(|tx| reader.is_empty() && tx.consensus_branch_id() == branch)
        .ok_or(Unavailable)
}

pub fn access(req: &Value, key: &[u8; 32]) -> ResultOf<Value> {
    let op = string(req, "op")?;
    if op == "delete" {
        return delete(req);
    }
    if matches!(op, "create" | "open") {
        let mut wallet = Wallet::connect(req, key, op == "create")?;
        let mut result = wallet.info()?;
        let mut bytes = [0; 32];
        rand::rngs::SysRng
            .try_fill_bytes(&mut bytes)
            .map_err(|_| Unavailable)?;
        let handle = hex::encode(bytes);
        let mut sessions = SESSIONS.lock().map_err(|_| Unavailable)?;
        if sessions.contains_key(&handle) {
            return Err(Unavailable);
        }
        sessions.insert(handle.clone(), Arc::new(Mutex::new(Some(wallet))));
        result["handle"] = json!(handle);
        return Ok(result);
    }
    let handle = string(req, "handle")?;
    if op == "close" {
        let session = SESSIONS
            .lock()
            .map_err(|_| Unavailable)?
            .remove(handle)
            .ok_or(Unavailable)?;
        session.lock().unwrap_or_else(|e| e.into_inner()).take();
        return Ok(json!({}));
    }
    let session = session(handle)?;
    let mut guard = session.lock().map_err(|_| Unavailable)?;
    let wallet = guard.as_mut().ok_or(Unavailable)?;
    wallet.check_file()?;
    // Only the live first attempt can certify non-submission. A concurrent
    // refresh must not invalidate that receipt while the caller checks the
    // route or waits for the RPC. It can resume after the outcome commits.
    if wallet.delivery.is_some()
        && !matches!(
            op,
            "read" | "info" | "balances" | "view" | "history" | "memos" | "sends" | "block"
        )
    {
        return Err(Unavailable);
    }
    let index = accounts::index(req)?;
    if index != 0
        && !matches!(
            op,
            "add_account" | "view" | "history" | "memos" | "sends" | "balances"
        )
    {
        return Err(Unavailable);
    }
    let account = if index == 0 || op == "add_account" {
        wallet.account
    } else {
        Some(wallet.account_at(index)?)
    };
    match op {
        "add_account" => wallet.add_account(req),
        "accounts" => wallet.account_list(),
        "initialize" => wallet.initialize(req),
        "info" => wallet.info(),
        "view" => wallet.view(account),
        "history" => wallet.history_page(req),
        "memos" => wallet.memos(req),
        "sends" => wallet.sends(account),
        "balances" => wallet.balances(account.ok_or(Unavailable)?),
        "next" => wallet.next(req),
        "block" => wallet.block(req),
        "scan" => wallet.scan(req),
        "rewind" => wallet.rewind(req),
        "read" => wallet.read(),
        "write" => wallet.write(req),
        _ => Err(Unavailable),
    }
}

impl From<SqliteClientError> for Unavailable {
    fn from(_: SqliteClientError) -> Self {
        Unavailable
    }
}
impl From<rusqlite::Error> for Unavailable {
    fn from(_: rusqlite::Error) -> Self {
        Unavailable
    }
}

fn height(value: &Value) -> ResultOf<BlockHeight> {
    value
        .as_u64()
        .filter(|h| *h < u64::from(u32::MAX))
        .and_then(|h| u32::try_from(h).ok())
        .map(BlockHeight::from)
        .ok_or(Unavailable)
}

fn tree_state(birthday: &Value, network: &str) -> ResultOf<TreeState> {
    let height = birthday["height"]
        .as_u64()
        .filter(|v| *v < u32::MAX as u64)
        .ok_or(Unavailable)?;
    let prior = TreeState {
        network: network.into(),
        height,
        hash: string(birthday, "hash")?.into(),
        sapling_tree: birthday["sapling_tree"].as_str().unwrap_or_default().into(),
        orchard_tree: birthday["orchard_tree"].as_str().unwrap_or_default().into(),
        ironwood_tree: birthday["ironwood_tree"]
            .as_str()
            .unwrap_or_default()
            .into(),
        time: 0,
    };
    Ok(prior)
}

/// The fields of a compact block that upstream's scan reads without checking
/// them, and panics on when they are malformed. Every block has a parent
/// hash, the genesis block too.
fn compact_block_fields_are_well_formed(block: &CompactBlock) -> bool {
    block.height < u64::from(u32::MAX)
        && block.chain_metadata.is_some()
        && block.hash.len() == 32
        && block.prev_hash.len() == 32
        && block.vtx.iter().all(|tx| {
            tx.txid.len() == 32
                && tx.index <= u64::from(u16::MAX)
                && tx.outputs.iter().all(|out| out.cmu.len() == 32)
                && tx
                    .actions
                    .iter()
                    .chain(&tx.ironwood_actions)
                    .all(|action| action.cmx.len() == 32)
        })
}

struct Batch(Vec<CompactBlock>);

impl Batch {
    /// The order of the blocks is for upstream's scan to check.
    fn read(input: &Value) -> ResultOf<Self> {
        let mut batch = Vec::new();
        for encoded in input.as_array().ok_or(Unavailable)? {
            let data = STANDARD
                .decode(encoded.as_str().ok_or(Unavailable)?)
                .map_err(|_| Unavailable)?;
            let block = CompactBlock::decode(data.as_slice()).map_err(|_| Unavailable)?;
            // Every block has a coinbase transaction, which pays into one pool
            // or another. A server that sends a block without it leaves out
            // what is transparent, and with that the coins of the wallet.
            let coinbase = block.vtx.iter().any(|tx| tx.index == 0);
            if !coinbase || !compact_block_fields_are_well_formed(&block) {
                return Err(Unavailable);
            }
            batch.push(block);
        }
        Ok(Self(batch))
    }

    /// Whether an output pays an address that `matches`.
    fn pays(&self, matches: impl Fn(&TransparentReceiver) -> bool) -> bool {
        self.0
            .iter()
            .flat_map(|block| &block.vtx)
            .flat_map(|tx| &tx.vout)
            .filter_map(|out| out.to_txout().ok()?.recipient_address())
            .any(|address| matches(&address.into()))
    }
}

impl BlockSource for Batch {
    type Error = Unavailable;
    fn with_blocks<F, W>(
        &self,
        start: Option<BlockHeight>,
        limit: Option<usize>,
        mut visit: F,
    ) -> Result<(), chain::error::Error<W, Unavailable>>
    where
        F: FnMut(CompactBlock) -> Result<(), chain::error::Error<W, Unavailable>>,
    {
        for block in self
            .0
            .iter()
            .filter(|b| start.is_none_or(|h| b.height() >= h))
            .take(limit.unwrap_or(usize::MAX))
        {
            visit(block.clone())?;
        }
        Ok(())
    }
}
