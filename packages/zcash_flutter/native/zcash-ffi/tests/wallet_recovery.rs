//! Synthetic, SQLCipher-backed ZIP 318 lifecycle. No network or wallet secrets.
#![cfg(feature = "ironwood-tx-build")]

use rand_chacha::ChaCha8Rng;
use rand_core::SeedableRng;
use rusqlite::Connection;
use std::sync::atomic::{AtomicBool, Ordering};
use std::{env, path::Path, process::Command};
use zcash_client_backend::data_api::{
    testing::{orchard::OrchardPoolTester, pool::ShieldedPoolTester, AddressType, TestBuilder},
    wallet::{
        input_selection::{LockFilter, LockedInputPolicy},
        TargetHeight,
    },
    Account, InputSource, WalletRead,
};
use zcash_client_sqlite::{
    pool_migration::orchard_ironwood::PoolMigrations,
    testing::{db::TestDbFactory, BlockCache},
    util::SystemClock,
    AccountUuid, WalletDb,
};
use zcash_ffi::wallet_recovery::{Recovery, WALLET_RECOVERY_SCHEMA};
use zcash_pool_migration::{
    engine::{self, PoolMigrationRead},
    satisfiability::ReplanThreshold,
    wallet::WalletMigration,
};
use zcash_primitives::block::BlockHash;
use zcash_protocol::{
    consensus::NetworkUpgrade, local_consensus::LocalNetwork, value::Zatoshis, ShieldedPool,
};

fn network() -> LocalNetwork {
    TestBuilder::<(), ()>::DEFAULT_NETWORK
        .activating_through(NetworkUpgrade::Nu6_3, 100_000u32.into())
        .unwrap()
}

fn open(path: &Path) -> Connection {
    let c = Connection::open(path).unwrap();
    c.execute_batch("PRAGMA key='SYNTHETIC-ONLY'; PRAGMA journal_mode=WAL;")
        .unwrap();
    rusqlite::vtab::array::load_module(&c).unwrap();
    c
}

fn fixture(path: &Path, value: u64) -> AccountUuid {
    let mut sim = TestBuilder::new()
        .with_network(network())
        .with_data_store_factory(TestDbFactory::file_backed())
        .with_block_cache(BlockCache::new())
        .with_account_from_sapling_activation(BlockHash([0; 32]))
        .build();
    let account = sim.test_account().unwrap().clone();
    let fvk = OrchardPoolTester::test_account_fvk(&sim);
    let (received, _, _) = sim.generate_next_block(
        &fvk,
        AddressType::DefaultExternal,
        Zatoshis::from_u64(value).unwrap(),
    );
    sim.scan_cached_blocks(received, 1);
    sim.generate_and_scan_empty_blocks(15);
    let tip = sim.wallet().chain_height().unwrap().unwrap();
    let mut rng = ChaCha8Rng::seed_from_u64(120);
    let state = {
        let writer = Connection::open(sim.wallet().conn().path().unwrap()).unwrap();
        let store =
            PoolMigrations::for_account(network(), SystemClock, writer, account.id()).unwrap();
        let mut adapter = WalletMigration::new(
            sim.wallet().db(),
            account.id(),
            account.usk().to_unified_full_viewing_key(),
            store,
        );
        let plan = engine::plan_migration(&network(), &adapter, &mut rng).unwrap();
        engine::commit_preparation(
            &network(),
            tip + 1,
            &mut adapter,
            account.usk().orchard().unwrap(),
            &plan,
            &mut rng,
            ReplanThreshold::DEFAULT,
        )
        .unwrap()
    };
    let scheduled = state.transactions()[0].scheduled_height();
    sim.generate_and_scan_empty_blocks((u32::from(scheduled) - u32::from(tip)) as usize);
    let c = sim.wallet().conn();
    c.execute(
        "ATTACH DATABASE ?1 AS disk KEY 'SYNTHETIC-ONLY'",
        [path.to_str().unwrap()],
    )
    .unwrap();
    c.execute_batch("SELECT sqlcipher_export('disk'); DETACH DATABASE disk;")
        .unwrap();
    open(path).execute_batch(WALLET_RECOVERY_SCHEMA).unwrap();
    account.id()
}

fn selectable(c: &mut Connection, account: AccountUuid) -> usize {
    let db = WalletDb::from_connection(c, network(), SystemClock, ChaCha8Rng::seed_from_u64(3));
    let tip = db.chain_height().unwrap().unwrap();
    db.select_unspent_notes(
        account,
        &[ShieldedPool::Orchard],
        TargetHeight::from(tip + 1),
        &[],
        LockFilter::Policy(&LockedInputPolicy::Exclude),
    )
    .unwrap()
    .orchard()
    .len()
}

// Leave immediately, without running destructors or returning a lock token.
fn crash(path: &Path, point: &str) {
    let result = Command::new(env::current_exe().unwrap())
        .args(["--exact", "interrupted_proof"])
        .env("RECOVERY_FILE", path)
        .env("RECOVERY_POINT", point)
        .status()
        .unwrap();
    assert_eq!(result.code(), Some(86));
}

#[test]
fn interrupted_proof() {
    if let Some(path) = env::var_os("RECOVERY_FILE") {
        let mut c = open(Path::new(&path));
        let account =
            WalletDb::from_connection(&mut c, network(), SystemClock, ChaCha8Rng::seed_from_u64(3))
                .get_account_ids()
                .unwrap()[0];
        let store = PoolMigrations::for_account(network(), SystemClock, &mut c, account).unwrap();
        let state = store.get_migration().unwrap().unwrap();
        let id = state.transactions()[0].txid().unwrap();
        static WROTE: AtomicBool = AtomicBool::new(false);

        let point = env::var("RECOVERY_POINT").unwrap();
        if point.starts_with("refuse") || point.starts_with("send_") {
            let delivery = if point.starts_with("refuse") {
                Some(
                    Recovery::open(&mut c, network(), account)
                        .unwrap()
                        .begin(id)
                        .unwrap(),
                )
            } else {
                None
            };
            c.update_hook(Some(
                |_: rusqlite::hooks::Action, _: &str, table: &str, _: i64| {
                    if table == "ext_wallet_delivery" {
                        WROTE.store(true, Ordering::SeqCst);
                        if env::var("RECOVERY_POINT").unwrap().ends_with("inside") {
                            std::process::exit(86);
                        }
                    }
                },
            ));
            c.wal_hook(Some(|_, _| {
                if WROTE.load(Ordering::SeqCst) {
                    std::process::exit(86);
                }
                Ok(())
            }));
            let mut guard = Recovery::open(&mut c, network(), account).unwrap();
            if let Some(held) = delivery {
                guard.refused(held).unwrap();
            } else {
                guard.begin(id).unwrap();
            }
            panic!("missed delivery crash");
        }
        if point == "stop" {
            let mut guard = Recovery::open(&mut c, network(), account).unwrap();
            let _delivery = guard.begin(id).unwrap();
            c.wal_hook(Some(|_, _| std::process::exit(86)));
            Recovery::open(&mut c, network(), account)
                .unwrap()
                .cancel()
                .unwrap();
            panic!("missed Stop commit");
        }
        if point == "handoff" {
            let raw = Recovery::open(&mut c, network(), account)
                .unwrap()
                .begin(id)
                .unwrap();
            std::fs::write(Path::new(&path).with_extension("wire"), raw.raw).unwrap();
            std::process::exit(86);
        }
        c.update_hook(Some(
            |_: rusqlite::hooks::Action, _: &str, table: &str, _: i64| {
                if table == "orchard_received_notes" {
                    if env::var("RECOVERY_POINT").unwrap() == "locking" {
                        std::process::exit(86);
                    }
                    WROTE.store(true, Ordering::SeqCst);
                }
            },
        ));
        c.wal_hook(Some(|_, _| {
            if WROTE.load(Ordering::SeqCst) {
                std::process::exit(86);
            }
            Ok(())
        }));
        Recovery::open(&mut c, network(), account)
            .unwrap()
            .prove(id)
            .unwrap();
        panic!("missed crash at {point}");
    }
    exercise_step(1_015_000, true);
    exercise_step(300_000_000, false);
}

fn exercise_step(value: u64, transfer: bool) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("interrupted.db");
    let account = fixture(&path, value);
    let state = PoolMigrations::for_account(network(), SystemClock, open(&path), account)
        .unwrap()
        .get_migration()
        .unwrap()
        .unwrap();
    assert_eq!(
        state.transactions()[0].kind().transfer_crossing().is_some(),
        transfer
    );
    eprintln!("direct transfer = {transfer}");
    for point in ["locking", "stored"] {
        let copy = dir.path().join(format!("{point}.db"));
        std::fs::copy(&path, &copy).unwrap();
        crash(&copy, point);
        let mut c = open(&copy);
        assert_eq!(selectable(&mut c, account), usize::from(point == "locking"));
        let store = PoolMigrations::for_account(network(), SystemClock, &mut c, account).unwrap();
        let instance = store.list_migrations().unwrap()[0].id().expose_uuid();
        let saved = store.get_migration().unwrap().unwrap();
        let row = &saved.transactions()[0];
        let id = row.txid().unwrap();
        let expected = if point == "stored" {
            let db = WalletDb::from_connection(
                &mut c,
                network(),
                SystemClock,
                ChaCha8Rng::seed_from_u64(3),
            );
            let anchor = row
                .anchor_boundary()
                .unwrap_or(db.chain_height().unwrap().unwrap() - 3);
            Some((
                u32::from(anchor),
                db.get_block_hash(anchor).unwrap().unwrap().0,
            ))
        } else {
            None
        };
        let guard = Recovery::open(&mut c, network(), account).unwrap();
        assert_eq!(
            guard.proof_anchor(instance, id).unwrap(),
            expected,
            "{point}"
        );
        assert_eq!(guard.proof_anchor(uuid::Uuid::nil(), id).unwrap(), None);
        assert_eq!(
            guard
                .proof_anchor(instance, zcash_protocol::TxId::from_bytes([42; 32]))
                .unwrap(),
            None
        );
        if point == "stored" {
            c.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)").unwrap();
            let dest = dir.path().join("handoff.db");
            std::fs::copy(&copy, &dest).unwrap();
        }
        let mut guard = Recovery::open(&mut c, network(), account).unwrap();
        let cancelled = guard.cancel().unwrap();
        assert!(cancelled.is_terminal());
        assert_eq!(cancelled.transactions().len(), state.transactions().len());
        assert_eq!(selectable(&mut c, account), 1);
        assert!(
            Recovery::open(&mut c, network(), account)
                .unwrap()
                .cancel()
                .is_err(),
            "a repeated cancellation must not unlock a historical owner"
        );
    }
    attempted(&dir.path().join("handoff.db"), account);
}

fn attempted(path: &Path, account: AccountUuid) {
    let mut c = open(path);
    let state = PoolMigrations::for_account(network(), SystemClock, &mut c, account)
        .unwrap()
        .get_migration()
        .unwrap()
        .unwrap();
    let id = state.transactions()[0].txid().unwrap();
    drop(c);
    crash(path, "handoff");
    let first = std::fs::read(path.with_extension("wire")).unwrap();
    open(path)
        .execute_batch("PRAGMA wal_checkpoint(TRUNCATE)")
        .unwrap();
    let mut c = open(path);
    let mut guard = Recovery::open(&mut c, network(), account).unwrap();
    let second = guard.retry_migration(id).unwrap();
    assert!(first == second.raw, "retry changed signed bytes");
    assert!(guard.refused(second).is_err());
    let stopped = guard.cancel().unwrap();
    assert!(matches!(
        stopped.transactions()[0].state(),
        engine::MigrationTxState::Broadcast { .. }
    ));
    assert!(guard.begin(id).is_err());
    assert_eq!(selectable(&mut c, account), 0);
}

#[test]
fn only_one_writer_can_reconcile_the_wallet() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("concurrent.db");
    let account = fixture(&path, 1_015_000);
    let mut a = open(&path);
    // A rival connection must acquire the writer guard before it can
    // participate in the WAL or inspect proof markers.
    let mut b = Connection::open(&path).unwrap();
    b.execute_batch("PRAGMA key='SYNTHETIC-ONLY'").unwrap();
    b.busy_timeout(std::time::Duration::ZERO).unwrap();
    let _guard = Recovery::open(&mut a, network(), account).unwrap();
    assert!(Recovery::open(&mut b, network(), account).is_err());
    drop(a);
    assert!(Recovery::open(&mut b, network(), account).is_ok());
}

#[test]
fn first_delivery_records_the_spend_and_retry_reuses_the_wire_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("delivery.db");
    let account = fixture(&path, 1_015_000);
    crash(&path, "stored");
    crash(&path, "handoff");
    let first = std::fs::read(path.with_extension("wire")).unwrap();
    let mut c = open(&path);
    let state = PoolMigrations::for_account(network(), SystemClock, &mut c, account)
        .unwrap()
        .get_migration()
        .unwrap()
        .unwrap();
    let id = state.transactions()[0].txid().unwrap();
    let recorded =
        WalletDb::from_connection(&mut c, network(), SystemClock, ChaCha8Rng::seed_from_u64(3))
            .get_transaction(id)
            .unwrap()
            .expect("must record sent transaction before handing bytes to transport");
    let mut raw = Vec::new();
    recorded.write(&mut raw).unwrap();
    // Simulate the upstream record acquiring a different authorization
    // for these exact effects. It must never replace our outbound bytes.
    let alternate = PoolMigrations::for_account(network(), SystemClock, &mut c, account)
        .unwrap()
        .take_transaction_for_broadcast(
            ChaCha8Rng::seed_from_u64(44),
            &state,
            state.transactions()[0].id(),
        )
        .unwrap();
    assert!(alternate.txid() == id);
    let mut other = Vec::new();
    alternate.write(&mut other).unwrap();
    assert!(other != first);
    assert!(raw == first);
    let second = Recovery::open(&mut c, network(), account)
        .unwrap()
        .begin(id)
        .unwrap();
    assert!(first == second.raw);
}

#[test]
fn definite_first_refusal_restores_reservation_then_cancellation_frees_the_coin() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("refusal.db");
    let account = fixture(&path, 1_015_000);
    crash(&path, "stored");
    let mut c = open(&path);
    let state = PoolMigrations::for_account(network(), SystemClock, &mut c, account)
        .unwrap()
        .get_migration()
        .unwrap()
        .unwrap();
    let id = state.transactions()[0].txid().unwrap();
    let mut guard = Recovery::open(&mut c, network(), account).unwrap();
    let delivery = guard.begin(id).unwrap();
    guard.refused(delivery).unwrap();
    assert_eq!(
        selectable(&mut c, account),
        0,
        "the proved step still owns the note"
    );
    Recovery::open(&mut c, network(), account)
        .unwrap()
        .cancel()
        .unwrap();
    assert_eq!(
        selectable(&mut c, account),
        1,
        "an unsent transaction should release its funds"
    );
    let db =
        WalletDb::from_connection(&mut c, network(), SystemClock, ChaCha8Rng::seed_from_u64(3));
    assert!(db.get_transaction(id).unwrap().is_none());
}

#[test]
fn ordinary_send_resumes_its_acknowledged_bytes_but_never_releases_on_later_refusal() {
    exercise_payment(PaymentScenario::FirstRefusal);
}

#[test]
fn ordinary_send_loses_its_replay_authority_after_a_funding_reorg() {
    exercise_payment(PaymentScenario::FundingReorg);
}

#[test]
fn refusal_preserves_an_expired_sibling_and_releases_only_the_new_spend() {
    exercise_payment(PaymentScenario::ExpiredSibling);
}

#[test]
fn refusal_cannot_abandon_a_spend_with_a_live_or_mined_sibling() {
    exercise_payment(PaymentScenario::LiveSibling);
    exercise_payment(PaymentScenario::MinedSibling);
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PaymentScenario {
    FirstRefusal,
    FundingReorg,
    ExpiredSibling,
    LiveSibling,
    MinedSibling,
}

fn exercise_payment(scenario: PaymentScenario) {
    use zcash_client_backend::data_api::{
        testing::sapling::SaplingPoolTester, SentTransaction, TransactionStatus, WalletWrite,
    };
    use zcash_keys::address::Address;
    use zcash_transparent::address::TransparentAddress;
    use PaymentScenario::*;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("payment.db");
    let mut sim = TestBuilder::new()
        .with_network(network())
        .with_data_store_factory(TestDbFactory::file_backed())
        .with_block_cache(BlockCache::new())
        .with_account_from_sapling_activation(BlockHash([0; 32]))
        .build();
    let account = sim.test_account().unwrap().clone();
    let previous_tip = sim.generate_and_scan_empty_blocks(1);
    let fvk = SaplingPoolTester::test_account_fvk(&sim);
    let (received, _, _) = sim.generate_next_block(
        &fvk,
        AddressType::DefaultExternal,
        Zatoshis::const_from_u64(500_000),
    );
    sim.scan_cached_blocks(received, 1);
    sim.generate_and_scan_empty_blocks(15);
    let to = Address::from(TransparentAddress::PublicKeyHash([5; 20])).to_zcash_address(&network());
    let mut tip = sim.wallet().chain_height().unwrap().unwrap();
    let sibling = if matches!(scenario, LiveSibling | MinedSibling | ExpiredSibling) {
        let id = sim
            .create_standard_transaction(&account, to.clone(), Zatoshis::const_from_u64(80_000))
            .unwrap()
            .head;
        let expiry = sim
            .wallet()
            .get_transaction(id)
            .unwrap()
            .unwrap()
            .expiry_height();
        tip = sim.generate_and_scan_empty_blocks((u32::from(expiry) - u32::from(tip)) as usize);
        assert_eq!(tip, expiry);
        Some(id)
    } else {
        None
    };
    let c = sim.wallet().conn();
    c.execute(
        "ATTACH DATABASE ?1 AS disk KEY 'SYNTHETIC-ONLY'",
        [path.to_str().unwrap()],
    )
    .unwrap();
    c.execute_batch("SELECT sqlcipher_export('disk'); DETACH DATABASE disk;")
        .unwrap();
    open(&path).execute_batch(WALLET_RECOVERY_SCHEMA).unwrap();
    let id = sim
        .create_standard_transaction(&account, to, Zatoshis::const_from_u64(100_000))
        .unwrap()
        .head;
    let tx = sim.wallet().get_transaction(id).unwrap().unwrap();
    let fee = tx
        .fee_paid(|_| Ok::<_, zcash_protocol::value::BalanceError>(None))
        .unwrap()
        .unwrap();
    let mut c = open(&path);
    let available = |c: &mut Connection| {
        let db = WalletDb::from_connection(c, network(), SystemClock, ChaCha8Rng::seed_from_u64(3));
        let target = TargetHeight::from(db.chain_height().unwrap().unwrap() + 1);
        !db.select_unspent_notes(
            account.id(),
            &[ShieldedPool::Sapling],
            target,
            &[],
            LockFilter::Policy(&LockedInputPolicy::Exclude),
        )
        .unwrap()
        .is_empty()
    };
    if let Some(old) = sibling {
        // B is constructed on the first eligible block. Rewind or mine
        // A in the wallet copy to exercise the defensive refusal checks.
        let mut db =
            WalletDb::from_connection(&mut c, network(), SystemClock, ChaCha8Rng::seed_from_u64(3));
        if scenario == LiveSibling {
            tip = db.truncate_to_height(tip - 1).unwrap();
        } else if scenario == MinedSibling {
            db.set_transaction_status(old, TransactionStatus::Mined(tip))
                .unwrap();
            assert_eq!(db.get_tx_height(old).unwrap(), Some(tip));
        }
        assert_eq!(available(&mut c), scenario == ExpiredSibling);
    }
    let sent = SentTransaction::new(
        &tx,
        std::time::SystemTime::now().into(),
        TargetHeight::from(tip + 1),
        account.id(),
        &[],
        fee,
        &[],
    );
    let mut guard = Recovery::open(&mut c, network(), account.id()).unwrap();
    assert_eq!(guard.status(id).unwrap(), "absent");
    if let Some(old) = sibling {
        let delivery = guard.send(&sent).unwrap();
        let allowed = scenario == ExpiredSibling;
        assert_eq!(guard.refused(delivery).is_ok(), allowed);
        drop(c);
        let mut c = open(&path);
        let guard = Recovery::open(&mut c, network(), account.id()).unwrap();
        assert_eq!(
            guard.status(id).unwrap(),
            if allowed { "refused" } else { "unknown" }
        );
        let db =
            WalletDb::from_connection(&mut c, network(), SystemClock, ChaCha8Rng::seed_from_u64(3));
        assert!(db.get_transaction(old).unwrap().is_some());
        assert_eq!(db.get_transaction(id).unwrap().is_none(), allowed);
        assert_eq!(available(&mut c), allowed);
        if allowed {
            // A reorg can revive A. Its input link must still be present.
            WalletDb::from_connection(&mut c, network(), SystemClock, ChaCha8Rng::seed_from_u64(3))
                .truncate_to_height(tip - 1)
                .unwrap();
            assert!(!available(&mut c));
        }
        return;
    }
    let refusal = scenario == FirstRefusal;
    if refusal {
        let local = guard.send(&sent).unwrap();
        let attempted = local.raw.clone();
        assert_eq!(guard.status(id).unwrap(), "unknown");
        guard.refused(local).unwrap();
        drop(c);
        c = open(&path);
        guard = Recovery::open(&mut c, network(), account.id()).unwrap();
        assert_eq!(guard.status(id).unwrap(), "refused");
        assert!(
            guard.retry(id, &attempted).is_err(),
            "an ordinary retry cannot become a first attempt after a refusal"
        );
    }
    let first = guard.send(&sent).unwrap();
    assert!(first.is_initial());
    let wire = first.raw.clone();
    guard.accepted(first).unwrap();
    drop(c);
    let mut c = open(&path);
    let mut guard = Recovery::open(&mut c, network(), account.id()).unwrap();
    assert_eq!(guard.status(id).unwrap(), "accepted");
    assert!(guard.retry(id, &[0]).is_err());
    let replay = guard
        .retry(id, &wire)
        .expect("an acknowledged payment may be rebroadcast under Stack policy");
    assert!(!replay.is_initial());
    assert!(wire == replay.raw);
    assert!(guard.refused(replay).is_err());
    assert!(!available(&mut c));
    if refusal {
        return;
    }
    let mut db =
        WalletDb::from_connection(&mut c, network(), SystemClock, ChaCha8Rng::seed_from_u64(3));
    assert_eq!(db.truncate_to_height(previous_tip).unwrap(), previous_tip);
    assert_eq!(db.chain_height().unwrap(), Some(previous_tip));
    let mut guard = Recovery::open(&mut c, network(), account.id()).unwrap();
    assert!(
        guard.retry(id, &wire).is_err(),
        "must never rebroadcast when a reorg detached the Sapling note"
    );
}

#[test]
fn accepted_step_can_rebroadcast_original_bytes_until_stopped() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("accepted.db");
    let account = fixture(&path, 1_015_000);
    crash(&path, "stored");
    let mut c = open(&path);
    let state = PoolMigrations::for_account(network(), SystemClock, &mut c, account)
        .unwrap()
        .get_migration()
        .unwrap()
        .unwrap();
    let id = state.transactions()[0].txid().unwrap();
    let mut guard = Recovery::open(&mut c, network(), account).unwrap();
    let first = guard.begin(id).unwrap();
    let wire = first.raw.clone();
    let attempt = first.attempt;
    guard.accepted(first).unwrap();
    drop(c);
    let mut c = open(&path);
    let mut guard = Recovery::open(&mut c, network(), account).unwrap();
    assert_eq!(guard.status(id).unwrap(), "accepted");
    let second = guard
        .retry_migration(id)
        .expect("Stack permits rebroadcast at its next privacy slot");
    assert!(second.raw == wire);
    assert!(second.attempt != attempt);
    assert!(!second.is_initial());
    assert!(guard.refused(second).is_err());
    assert!(matches!(
        guard.cancel().unwrap().transactions()[0].state(),
        engine::MigrationTxState::Broadcast { .. }
    ));
    assert!(guard.begin(id).is_err());
    assert_eq!(selectable(&mut c, account), 0);
}

#[test]
fn first_committed_stop_write_terminates_the_plan_and_keeps_possible_handoffs_spent() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("interrupted_stop.db");
    let account = fixture(&path, 300_000_000);
    crash(&path, "stored");
    crash(&path, "stop");
    let mut c = open(&path);
    Recovery::open(&mut c, network(), account).unwrap();
    let store = PoolMigrations::for_account(network(), SystemClock, &mut c, account).unwrap();
    assert!(
        store.get_migration().unwrap().is_none(),
        "Stop must commit with in-flight classification"
    );
    assert_eq!(selectable(&mut c, account), 0);
}

#[test]
fn first_committed_proof_write_persists_the_proof_with_its_input_reservation() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("interrupted_proof.db");
    let account = fixture(&path, 1_015_000);
    crash(&path, "stored");
    let mut c = open(&path);
    let state = PoolMigrations::for_account(network(), SystemClock, &mut c, account)
        .unwrap()
        .get_migration()
        .unwrap()
        .unwrap();
    assert_eq!(
        state.transactions()[0].state(),
        engine::MigrationTxState::Proved,
        "No durable lock without its proof"
    );
    assert_eq!(selectable(&mut c, account), 0);
}

#[test]
fn stale_or_uncommitted_attempts_cannot_handoff_or_release() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("attempt.db");
    let account = fixture(&path, 1_015_000);
    crash(&path, "stored");
    let mut c = open(&path);
    let state = PoolMigrations::for_account(network(), SystemClock, &mut c, account)
        .unwrap()
        .get_migration()
        .unwrap()
        .unwrap();
    let id = state.transactions()[0].txid().unwrap();
    let mut guard = Recovery::open(&mut c, network(), account).unwrap();
    let mut first = guard.begin(id).unwrap();
    let wire = first.raw.clone();
    first.attempt[0] ^= 1;
    assert!(guard.refused(first).is_err());
    assert_eq!(guard.status(id).unwrap(), "unknown");
    assert_eq!(selectable(&mut c, account), 0);
    static ATTEMPT: AtomicBool = AtomicBool::new(false);
    c.update_hook(Some(
        |_: rusqlite::hooks::Action, _: &str, table: &str, _: i64| {
            if table == "ext_wallet_delivery" {
                ATTEMPT.store(true, Ordering::SeqCst);
            }
        },
    ));
    c.commit_hook(Some(|| ATTEMPT.swap(false, Ordering::SeqCst)));
    let mut guard = Recovery::open(&mut c, network(), account).unwrap();
    assert!(
        guard.begin(id).is_err(),
        "must detect a failed commit before returning retry bytes"
    );
    c.commit_hook(None::<fn() -> bool>);
    let mut guard = Recovery::open(&mut c, network(), account).unwrap();
    let stale = guard.begin(id).unwrap();
    let mut latest = guard.begin(id).unwrap();
    assert!(wire == latest.raw);
    assert!(guard.accepted(stale).is_err());
    latest.raw[0] ^= 1;
    assert!(
        guard.accepted(latest).is_err(),
        "outcome must identify the approved encoding"
    );
    let stopped = guard.cancel().unwrap();
    assert!(matches!(
        stopped.transactions()[0].state(),
        engine::MigrationTxState::Broadcast { .. }
    ));
    assert_eq!(selectable(&mut c, account), 0);
}

#[test]
fn abrupt_exit_before_and_after_attempt_or_refusal_commit_recovers_one_consistent_state() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("crash.db");
    let account = fixture(&path, 1_015_000);
    crash(&path, "stored");
    open(&path)
        .execute_batch("PRAGMA wal_checkpoint(TRUNCATE)")
        .unwrap();
    for (point, uncertain) in [
        ("send_inside", false),
        ("send_committed", true),
        ("refuse_inside", true),
        ("refuse_committed", false),
    ] {
        let copy = path.with_extension(point);
        std::fs::copy(&path, &copy).unwrap();
        crash(&copy, point);
        let mut c = open(&copy);
        let state = PoolMigrations::for_account(network(), SystemClock, &mut c, account)
            .unwrap()
            .get_migration()
            .unwrap()
            .unwrap();
        let id = state.transactions()[0].txid().unwrap();
        let db =
            WalletDb::from_connection(&mut c, network(), SystemClock, ChaCha8Rng::seed_from_u64(3));
        assert_eq!(
            db.get_transaction(id).unwrap().is_some(),
            uncertain,
            "{point}"
        );
        let mut guard = Recovery::open(&mut c, network(), account).unwrap();
        let expected = if uncertain {
            "unknown"
        } else if point == "refuse_committed" {
            "refused"
        } else {
            "absent"
        };
        assert_eq!(guard.status(id).unwrap(), expected, "{point}");
        if !uncertain {
            assert!(guard.retry_migration(id).is_err(), "{point}");
        }
        guard.cancel().unwrap();
        assert_eq!(
            selectable(&mut c, account),
            usize::from(!uncertain),
            "{point}"
        );
    }
}

#[test]
fn stale_migration_projection_cannot_recreate_a_refused_dispatch_after_restart() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("refused.db");
    let account = fixture(&path, 1_015_000);
    crash(&path, "stored");
    crash(&path, "refuse_committed");
    let mut c = open(&path);
    let state = PoolMigrations::for_account(network(), SystemClock, &mut c, account)
        .unwrap()
        .get_migration()
        .unwrap()
        .unwrap();
    let id = state.transactions()[0].txid().unwrap();
    let mut guard = Recovery::open(&mut c, network(), account).unwrap();
    assert!(
        guard.begin(id).is_err(),
        "a refused migration cannot automatically start a first attempt again"
    );
    let wrong = zcash_protocol::TxId::from_bytes([42; 32]);
    assert!(guard.reauthorize_migration(&[id, wrong]).is_err());
    assert_eq!(guard.status(id).unwrap(), "refused");
    assert!(guard.retry_migration(id).is_err());
    guard.reauthorize_migration(&[id]).unwrap();
    guard.reauthorize_migration(&[id]).unwrap();
    assert_eq!(guard.status(id).unwrap(), "absent");
    assert!(guard.retry_migration(id).is_err());
    let delivery = guard.begin(id).unwrap();
    assert!(delivery.is_initial());
    guard.refused(delivery).unwrap();
    guard.cancel().unwrap();
    assert!(guard.reauthorize_migration(&[id]).is_err());
    assert_eq!(selectable(&mut c, account), 1);
}

#[test]
fn stale_migration_checkpoint_blocks_both_initial_and_retry_delivery() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("stale-anchor.db");
    let account = fixture(&path, 1_015_000);
    crash(&path, "stored");
    let mut c = open(&path);
    let state = PoolMigrations::for_account(network(), SystemClock, &mut c, account)
        .unwrap()
        .get_migration()
        .unwrap()
        .unwrap();
    let id = state.transactions()[0].txid().unwrap();
    let hash: [u8; 32] = c
        .query_row("SELECT hash FROM ext_wallet_proofs", [], |r| r.get(0))
        .unwrap();
    let mut other = hash;
    other[0] ^= 1;
    c.execute("UPDATE ext_wallet_proofs SET hash=?", [other])
        .unwrap();
    let mut guard = Recovery::open(&mut c, network(), account).unwrap();
    assert!(
        guard.begin(id).is_err(),
        "a changed checkpoint permits no initial disclosure"
    );
    assert_eq!(guard.status(id).unwrap(), "absent");
    c.execute("UPDATE ext_wallet_proofs SET hash=?", [hash])
        .unwrap();
    let mut guard = Recovery::open(&mut c, network(), account).unwrap();
    drop(guard.begin(id).unwrap());
    c.execute("DELETE FROM ext_wallet_proofs", []).unwrap();
    let mut guard = Recovery::open(&mut c, network(), account).unwrap();
    assert!(
        guard.retry_migration(id).is_err(),
        "a missing checkpoint permits no replay"
    );
    assert_eq!(guard.status(id).unwrap(), "unknown");
    assert_eq!(selectable(&mut c, account), 0);
}
