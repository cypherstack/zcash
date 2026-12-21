//! Synthetic sent transactions exercise sibling and funding reorg cases
//! that cannot be constructed through the live proposal API.
use super::*;
use rand_chacha::ChaCha8Rng;
use rand_core::SeedableRng;
use std::path::Path;
use zcash_client_backend::data_api::{
    testing::{pool::ShieldedPoolTester, AddressType, TestBuilder},
    wallet::{
        input_selection::{LockFilter, LockedInputPolicy},
        TargetHeight,
    },
    InputSource, SentTransaction, WalletWrite,
};
use zcash_client_sqlite::testing::{db::TestDbFactory, BlockCache};
use zcash_primitives::block::BlockHash;
use zcash_protocol::{
    consensus::NetworkUpgrade, local_consensus::LocalNetwork, value::Zatoshis, ShieldedPool,
};

impl<P: Parameters + Copy> Recovery<'_, P> {
    fn send(&mut self, sent: &SentTransaction<'_, AccountUuid>) -> Result<Delivery> {
        let target = self.target()?;
        let tx = sent.tx();
        if *sent.funding_account() != self.account {
            return Err(RecoveryError::NotReady);
        }
        if BlockHeight::from(sent.target_height()) != target
            || tx.expiry_height() < target
            || tx.consensus_branch_id() != BranchId::for_height(&self.params, target)
        {
            return Err(RecoveryError::NotReady);
        }
        let mut delivery = Delivery::new(self.account, tx.txid(), None);
        delivery.initial = Some(self.db().transactionally_with_extension(
            |db, ext| -> Result<_> {
                let initial = delivery.record(ext, tx)?;
                db.store_transactions_to_be_sent(std::slice::from_ref(sent))?;
                Ok(initial)
            },
        )?);
        delivery.changes = self.conn.total_changes();
        Ok(delivery)
    }
}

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
        assert_eq!(guard.status(id).unwrap(), "unknown");
        guard.refused(local).unwrap();
        drop(c);
        c = open(&path);
        guard = Recovery::open(&mut c, network(), account.id()).unwrap();
        assert_eq!(guard.status(id).unwrap(), "refused");
        assert!(
            guard.retry_payment(id).is_err(),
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
    // A damaged delivery row cannot become retry authority.
    guard
        .conn
        .execute(
            "UPDATE ext_wallet_delivery SET raw=X'00' WHERE txid=?",
            [id.as_ref()],
        )
        .unwrap();
    assert!(guard.retry_payment(id).is_err());
    let mut alternative = wire.clone();
    let index = alternative.len() - 16;
    alternative[index] ^= 1;
    let parsed = Transaction::read(&alternative[..], tx.consensus_branch_id()).unwrap();
    assert!(parsed.txid() == id);
    guard
        .conn
        .execute(
            "UPDATE ext_wallet_delivery SET raw=? WHERE txid=?",
            (&alternative, id.as_ref()),
        )
        .unwrap();
    assert!(guard.retry_payment(id).is_err());
    guard
        .conn
        .execute(
            "UPDATE ext_wallet_delivery SET raw=? WHERE txid=?",
            (&wire, id.as_ref()),
        )
        .unwrap();
    let replay = guard
        .retry_payment(id)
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
        guard.retry_payment(id).is_err(),
        "must never rebroadcast when a reorg detached the Sapling note"
    );
}
