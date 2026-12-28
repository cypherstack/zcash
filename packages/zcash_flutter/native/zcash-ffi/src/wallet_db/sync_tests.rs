//! A chain of blocks that each pay the wallet, scanned as a caller scans them.
use super::*;
use zcash_client_backend::scanning::testing::fake_compact_block;
use zcash_keys::keys::{UnifiedFullViewingKey, UnifiedSpendingKey};
use zcash_primitives::block::BlockHash;
use zcash_protocol::value::Zatoshis;

const KEY: [u8; 32] = [12; 32];
const BIRTHDAY: u32 = 419_200;
const NOTE: u64 = 100_000;

type Tree = sapling::CommitmentTree;

fn viewing() -> UnifiedFullViewingKey {
    UnifiedSpendingKey::from_seed(&MainNetwork, &[42; 32], zip32::AccountId::ZERO)
        .unwrap()
        .to_unified_full_viewing_key()
}

/// The blocks from the birthday on, and the tree before each and after all.
#[derive(Clone)]
struct Chain {
    origin: [u8; 32],
    blocks: Vec<CompactBlock>,
    trees: Vec<Tree>,
}

impl Chain {
    fn new(origin: u8, blocks: u32) -> Self {
        let mut chain = Self {
            origin: [origin; 32],
            blocks: vec![],
            trees: vec![Tree::empty()],
        };
        chain.extend(blocks);
        chain
    }

    fn tip(&self) -> u32 {
        BIRTHDAY + self.blocks.len() as u32 - 1
    }

    fn hash(&self, height: u32) -> BlockHash {
        match height.checked_sub(BIRTHDAY) {
            Some(i) => self.blocks[i as usize].hash(),
            None => BlockHash(self.origin),
        }
    }

    fn extend(&mut self, blocks: u32) {
        let viewing = viewing();
        for _ in 0..blocks {
            let height = BIRTHDAY + self.blocks.len() as u32;
            let mut tree = self.trees.last().unwrap().clone();
            let mut nullifier = [0; 32];
            rand::rngs::SysRng.try_fill_bytes(&mut nullifier).unwrap();
            let block = fake_compact_block(
                height.into(),
                self.hash(height - 1),
                sapling::Nullifier(nullifier),
                viewing.sapling().unwrap(),
                Zatoshis::const_from_u64(NOTE),
                false,
                Some((tree.size() as u32, 0)),
            );
            for output in block.vtx.iter().flat_map(|tx| &tx.outputs) {
                tree.append(sapling::Node::from_cmu(&output.cmu().unwrap()))
                    .unwrap();
            }
            self.blocks.push(block);
            self.trees.push(tree);
        }
    }

    /// Lets the payment at `height` pay an external transparent address too.
    fn pay_transparent(&mut self, height: u32, index: u32) {
        use zcash_client_backend::proto::compact_formats::TxOut;
        use zcash_keys::keys::transparent::{IncomingViewingKey, NonHardenedChildIndex};
        let key = viewing().p2pkh().unwrap().derive_external_ivk().unwrap();
        let index = NonHardenedChildIndex::from_index(index).unwrap();
        let script = key.derive_address(index).unwrap().script();
        self.blocks[(height - BIRTHDAY) as usize].vtx[1]
            .vout
            .push(TxOut {
                value: NOTE,
                script_pub_key: zcash_transparent::address::Script::from(script).0 .0,
            });
    }

    /// Another chain that shares the blocks through `height` with this one.
    fn fork(&self, height: u32, blocks: u32) -> Self {
        let mut fork = self.clone();
        let kept = (height + 1 - BIRTHDAY) as usize;
        fork.blocks.truncate(kept);
        fork.trees.truncate(kept + 1);
        fork.extend(blocks);
        fork
    }

    fn state(&self, height: u32) -> Value {
        let mut tree = vec![];
        zcash_primitives::merkle_tree::write_commitment_tree(
            &self.trees[(height + 1 - BIRTHDAY) as usize],
            &mut tree,
        )
        .unwrap();
        json!({"height":height,"hash":self.hash(height).to_string(),"sapling_tree":hex::encode(tree)})
    }

    fn blocks(&self, start: u32, end: u32) -> Vec<String> {
        self.blocks[(start - BIRTHDAY) as usize..=(end - BIRTHDAY) as usize]
            .iter()
            .map(|b| STANDARD.encode(b.encode_to_vec()))
            .collect()
    }
}

struct Fixture {
    dir: tempfile::TempDir,
    handle: Value,
}

impl Fixture {
    fn new(chain: &Chain) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let mut fixture = Self {
            dir,
            handle: json!(null),
        };
        fixture.connect("create");
        let ufvk = viewing().encode(&MainNetwork).unwrap();
        fixture
            .call(json!({"op":"initialize","ufvk":ufvk,"birthday":chain.state(BIRTHDAY - 1)}))
            .unwrap();
        fixture
    }

    fn connect(&mut self, op: &str) {
        let ufvk = viewing().encode(&MainNetwork).unwrap();
        let fingerprint = hex::encode(Sha256::digest(format!(
            "zcash-account-fingerprint-v1\0mainnet\0{}\0{ufvk}",
            0
        )));
        let req = json!({"op":op,"path":self.dir.path().join("wallet.db"),"wallet":"sync",
            "network":"main","fingerprint":fingerprint});
        self.handle = access(&req, &KEY).unwrap()["handle"].clone();
    }

    fn reopen(&mut self) {
        self.call(json!({"op":"close"})).unwrap();
        self.connect("open");
    }

    fn call(&self, mut req: Value) -> ResultOf<Value> {
        req["handle"] = self.handle.clone();
        access(&req, &KEY)
    }

    fn next(&self, tip: u32, limit: u32) -> Value {
        self.call(json!({"op":"next","tip":tip,"limit":limit}))
            .unwrap()
    }

    fn scan(&self, chain: &Chain, start: u32, end: u32) -> ResultOf<Value> {
        let mut req = json!({"op":"scan","blocks":chain.blocks(start, end)});
        if start > BIRTHDAY {
            req["prior"] = chain.state(start - 1);
        }
        self.call(req)
    }

    /// Scans what `next` names until nothing is left, or for `batches`.
    fn sync(&self, chain: &Chain, limit: u32, batches: usize) -> Vec<(u32, u32)> {
        let mut ranges = vec![];
        while ranges.len() < batches {
            let next = self.next(chain.tip(), limit);
            let Some(start) = next["start"].as_u64() else {
                break;
            };
            let range = (start as u32, next["end"].as_u64().unwrap() as u32);
            let scanned = self.scan(chain, range.0, range.1).unwrap();
            assert!(scanned["scanned"] == range.1, "{scanned}");
            ranges.push(range);
        }
        ranges
    }

    fn rewind(&self, chain: &Chain, height: u32) {
        let result = self
            .call(json!({"op":"rewind","height":height,"prior":chain.state(height)}))
            .unwrap();
        assert_eq!(
            result["scanned"]
                .as_u64()
                .map_or(BIRTHDAY - 1, |h| h as u32),
            height
        );
    }

    fn balance(&self) -> (u64, u64) {
        let pool = self.call(json!({"op":"balances"})).unwrap()["sapling"].take();
        (
            pool["total"].as_u64().unwrap(),
            pool["spendable"].as_u64().unwrap(),
        )
    }

    /// The wallet holds the notes of every block of `chain` and no other, and
    /// can make the witness of each.
    fn assert_synced(&self, chain: &Chain) {
        let info = self.call(json!({"op":"info"})).unwrap();
        assert_eq!(info["scanned"], chain.tip());
        assert_eq!(info["hash"], hex::encode(chain.hash(chain.tip()).0));
        let notes = self.call(json!({"op":"view"})).unwrap()["inputs"]["sapling"]["notes"].take();
        let blocks = chain.blocks.len();
        assert_eq!(notes.as_array().unwrap().len(), blocks);
        // The total counts a payment that a reorg dropped until it expires.
        assert_eq!(self.balance().1, (blocks as u64 - 3) * NOTE);
        assert_eq!(self.next(chain.tip(), 100).get("start"), None);
        let session = session(self.handle.as_str().unwrap()).unwrap();
        let mut guard = session.lock().unwrap();
        let mut db = guard.as_mut().unwrap().db();
        assert!(db.check_witnesses().unwrap().is_empty());
    }
}

#[test]
fn the_next_range_follows_the_last_scanned_block() {
    let chain = Chain::new(0, 25);
    let wallet = Fixture::new(&chain);
    let next = wallet.next(chain.tip(), 10);
    assert_eq!(next["start"], BIRTHDAY);
    assert_eq!(next["end"], BIRTHDAY + 9);
    assert!(next["scanned"].is_null());
    assert_eq!(next["hash"], "00".repeat(32));
    // A node that has not reached the birthday, by one block and by more.
    for tip in [0, BIRTHDAY - 2, BIRTHDAY - 1] {
        assert_eq!(wallet.next(tip, 10).get("start"), None, "tip {tip}");
    }
    assert_eq!(wallet.next(BIRTHDAY, 10)["end"], BIRTHDAY);
    assert_eq!(wallet.sync(&chain, 10, 1), [(BIRTHDAY, BIRTHDAY + 9)]);
    // A node behind the wallet.
    let behind = wallet.next(BIRTHDAY + 4, 10);
    assert_eq!(behind["scanned"], BIRTHDAY + 9);
    assert_eq!(behind.get("start"), None);
    assert!(wallet
        .call(json!({"op":"next","tip":chain.tip(),"limit":0}))
        .is_err());
}

#[test]
fn asking_for_the_next_range_changes_nothing() {
    let chain = Chain::new(0, 10);
    let wallet = Fixture::new(&chain);
    wallet.sync(&chain, 10, 1);
    let before = wallet.balance();
    assert_eq!(before.1, 7 * NOTE);
    wallet.next(chain.tip() + 5_000, 100);
    // With that tip stored, nothing would be spendable until it is scanned.
    assert_eq!(wallet.balance(), before);
    assert_eq!(wallet.next(chain.tip() + 1, 100)["start"], chain.tip() + 1);
}

#[test]
fn every_block_is_scanned_once_across_restarts() {
    let chain = Chain::new(0, 230);
    let mut wallet = Fixture::new(&chain);
    let mut ranges = vec![];
    loop {
        let batch = wallet.sync(&chain, 40, 1);
        if batch.is_empty() {
            break;
        }
        ranges.extend(batch);
        wallet.reopen();
    }
    let mut expected = BIRTHDAY;
    for (start, end) in ranges {
        assert_eq!(start, expected);
        assert!(end - start < 40);
        expected = end + 1;
    }
    assert_eq!(expected, chain.tip() + 1);
    wallet.assert_synced(&chain);
}

#[test]
fn a_scan_that_would_leave_a_gap_is_refused() {
    let chain = Chain::new(0, 30);
    let wallet = Fixture::new(&chain);
    assert!(wallet.scan(&chain, BIRTHDAY + 10, BIRTHDAY + 19).is_err());
    wallet.sync(&chain, 10, 1);
    assert!(wallet.scan(&chain, BIRTHDAY + 20, BIRTHDAY + 29).is_err());
    // The blocks and the tree state have to be of one height.
    let mismatched = json!({"op":"scan","prior":chain.state(BIRTHDAY + 9),
        "blocks":chain.blocks(BIRTHDAY + 11, BIRTHDAY + 12)});
    assert!(wallet.call(mismatched).is_err());
    assert_eq!(wallet.next(chain.tip(), 10)["scanned"], BIRTHDAY + 9);
    wallet.sync(&chain, 10, 9);
    wallet.assert_synced(&chain);
}

/// A schema migration of upstream can queue scanned blocks again.
#[test]
fn a_range_that_upstream_queues_again_is_scanned_first() {
    let chain = Chain::new(0, 60);
    let wallet = Fixture::new(&chain);
    wallet.sync(&chain, 60, 1);
    let requeue = |sql: &str| {
        let session = session(wallet.handle.as_str().unwrap()).unwrap();
        let guard = session.lock().unwrap();
        guard.as_ref().unwrap().conn.execute_batch(sql).unwrap();
    };
    let (low, high) = (BIRTHDAY + 20, BIRTHDAY + 30);
    let end = chain.tip() + 1;
    requeue(&format!(
        "UPDATE scan_queue SET block_range_end={low} WHERE priority=10;
         INSERT INTO scan_queue VALUES({low},{high},20),({high},{end},10);"
    ));
    let next = wallet.next(chain.tip(), 100);
    assert_eq!(next["scanned"], low - 1);
    assert_eq!(
        (&next["start"], &next["end"]),
        (&json!(low), &json!(high - 1))
    );
    // The blocks above it are still held, and those of a fork do not fit.
    let fork = chain.fork(BIRTHDAY + 24, 20);
    assert_eq!(
        wallet.scan(&fork, low, high - 1).unwrap(),
        json!({"reorg":BIRTHDAY + 25})
    );
    assert_eq!(wallet.sync(&chain, 100, 9), [(low, high - 1)]);
    wallet.assert_synced(&chain);
    // Upstream closes a hole in the queue.
    requeue(&format!(
        "UPDATE scan_queue SET block_range_end={low} WHERE priority=10;
         INSERT INTO scan_queue VALUES({high},{end},20);"
    ));
    assert_eq!(wallet.next(chain.tip(), 100)["start"], low);
    assert_eq!(
        wallet.sync(&chain, 100, 9),
        [(low, high - 1), (high, chain.tip())]
    );
    wallet.assert_synced(&chain);
}

#[test]
fn blocks_of_another_chain_are_reported_and_not_stored() {
    let chain = Chain::new(0, 30);
    let wallet = Fixture::new(&chain);
    wallet.sync(&chain, 20, 1);
    let held = (wallet.balance(), wallet.next(chain.tip(), 100));
    let start = BIRTHDAY + 20;
    // The parent was replaced.
    let fork = chain.fork(BIRTHDAY + 14, 15);
    let reply = wallet.scan(&fork, start, fork.tip()).unwrap();
    assert_eq!(reply, json!({"reorg":start}));
    // The tree state is of another chain than the blocks.
    let mixed = json!({"op":"scan","prior":fork.state(start - 1),
        "blocks":chain.blocks(start, chain.tip())});
    assert_eq!(wallet.call(mixed).unwrap(), json!({"reorg":start}));
    // The chain changed while the node sent the blocks.
    let late = chain.fork(BIRTHDAY + 24, 5);
    let mut blocks = chain.blocks(start, BIRTHDAY + 25);
    blocks.extend(late.blocks(BIRTHDAY + 26, late.tip()));
    let torn = json!({"op":"scan","prior":chain.state(start - 1),"blocks":blocks});
    assert_eq!(wallet.call(torn).unwrap(), json!({"reorg":BIRTHDAY + 26}));
    assert_eq!((wallet.balance(), wallet.next(chain.tip(), 100)), held);
    wallet.sync(&chain, 100, 9);
    wallet.assert_synced(&chain);
}

/// 200 blocks are more than one batch, and more than upstream keeps tree
/// checkpoints for.
#[test]
fn a_reorg_deeper_than_the_checkpoints_keeps_the_older_notes() {
    let chain = Chain::new(0, 260);
    for depth in [1, 100, 101, 200] {
        let mut wallet = Fixture::new(&chain);
        wallet.sync(&chain, 100, 9);
        wallet.assert_synced(&chain);
        let shared = chain.tip() - depth;
        let fork = chain.fork(shared, depth + 3);
        let start = chain.tip() + 1;
        assert_eq!(
            wallet.scan(&fork, start, fork.tip()).unwrap(),
            json!({"reorg":start})
        );
        let hash =
            |height| wallet.call(json!({"op":"block","height":height})).unwrap()["hash"].take();
        assert_eq!(hash(shared), hex::encode(fork.hash(shared).0));
        assert_ne!(hash(shared + 1), hex::encode(fork.hash(shared + 1).0));
        wallet.rewind(&fork, shared);
        wallet.reopen();
        let ranges = wallet.sync(&fork, 100, 9);
        assert_eq!(ranges[0].0, shared + 1, "depth {depth}");
        wallet.assert_synced(&fork);
    }
}

#[test]
fn a_replaced_birthday_block_takes_the_new_tree_state() {
    let chain = Chain::new(0, 130);
    let wallet = Fixture::new(&chain);
    wallet.sync(&chain, 100, 9);
    let other = Chain::new(3, 135);
    let hash = |height| wallet.call(json!({"op":"block","height":height})).unwrap()["hash"].take();
    assert_eq!(hash(BIRTHDAY - 1), "00".repeat(32));
    assert!(hash(BIRTHDAY - 2).is_null());
    wallet.rewind(&other, BIRTHDAY - 1);
    assert_eq!(hash(BIRTHDAY - 1), "03".repeat(32));
    assert_eq!(
        wallet.scan(&chain, BIRTHDAY, BIRTHDAY + 9).unwrap(),
        json!({"reorg":BIRTHDAY})
    );
    wallet.sync(&other, 100, 9);
    wallet.assert_synced(&other);
}

/// The later payment brings the address of the earlier one into view, so the
/// scan goes over the batch of both again.
#[test]
fn a_batch_scanned_twice_keeps_its_notes() {
    let mut chain = Chain::new(0, 70);
    chain.pay_transparent(BIRTHDAY + 35, 250);
    chain.pay_transparent(BIRTHDAY + 45, 150);
    let wallet = Fixture::new(&chain);
    wallet.sync(&chain, 30, 9);
    wallet.assert_synced(&chain);
    let coins = wallet.call(json!({"op":"view"})).unwrap()["outputs"].take();
    let heights: Vec<_> = coins
        .as_array()
        .unwrap()
        .iter()
        .map(|c| &c["height"])
        .collect();
    assert_eq!(heights, [BIRTHDAY + 35, BIRTHDAY + 45]);
}

#[test]
fn a_rescan_finds_the_same_wallet() {
    let chain = Chain::new(0, 130);
    let wallet = Fixture::new(&chain);
    wallet.sync(&chain, 100, 9);
    let reset = json!({"op":"rewind","height":null});
    assert!(wallet.call(reset).unwrap()["scanned"].is_null());
    assert_eq!(wallet.sync(&chain, 100, 9)[0].0, BIRTHDAY);
    wallet.assert_synced(&chain);
}

/// A note counts as spendable once four blocks hold it, in a wallet that is
/// scanned part of the way too.
#[test]
fn notes_wait_for_their_confirmations_between_batches() {
    let chain = Chain::new(0, 30);
    let wallet = Fixture::new(&chain);
    for scanned in 1..=30 {
        wallet.sync(&chain, 1, 1);
        assert_eq!(
            wallet.balance(),
            (scanned * NOTE, scanned.saturating_sub(3) * NOTE)
        );
    }
}

#[test]
fn secondary_accounts_share_a_scan_but_never_share_inputs() {
    use zcash_client_backend::proto::compact_formats::TxOut;
    use zcash_keys::keys::transparent::{IncomingViewingKey, NonHardenedChildIndex};
    let mut chain = Chain::new(0, 12);
    let seed = [42; 32];
    let other = UnifiedSpendingKey::from_seed(
        &MainNetwork,
        &seed,
        zip32::AccountId::try_from(1u32).unwrap(),
    )
    .unwrap()
    .to_unified_full_viewing_key();
    let ufvk = other.encode(&MainNetwork).unwrap();
    let key = other.p2pkh().unwrap().derive_external_ivk().unwrap();
    let script = key
        .derive_address(NonHardenedChildIndex::from_index(3).unwrap())
        .unwrap()
        .script();
    chain.blocks[0].vtx[1].vout.push(TxOut {
        value: NOTE,
        script_pub_key: zcash_transparent::address::Script::from(script).0 .0,
    });
    let mut wallet = Fixture::new(&chain);
    wallet.sync(&chain, 20, 1);
    let fingerprint = hex::encode(Sha256::digest(format!(
        "zcash-account-fingerprint-v1\0mainnet\0{}\0{ufvk}",
        1
    )));
    let add = json!({"op":"add_account", "account_index":1, "fingerprint":fingerprint, "seed":hex::encode(seed)});
    for (key, value) in [
        ("seed", json!(hex::encode([43; 32]))),
        ("account_index", json!(2)),
        ("fingerprint", json!("wrong")),
    ] {
        let mut bad = add.clone();
        bad[key] = value;
        assert!(wallet.call(bad).is_err());
    }
    wallet.assert_synced(&chain);
    // Old callers can omit the source only while this is a single account.
    let delivery = |h: &Value| json!({"handle": h, "action":"status", "txid": "00".repeat(32)});
    let migration = |h: &Value| json!({"handle":h, "network":"main", "engine":"current"});
    assert!(crate::wallet_delivery::dispatch(&delivery(&wallet.handle)).is_ok());
    assert!(crate::zip318::plan_zip318_migration_json(&migration(&wallet.handle)).is_ok());
    let added = wallet.call(add.clone()).expect("add second account");
    assert_eq!(added["accounts"][1]["fingerprint"], fingerprint);
    assert_eq!(added["accounts"][1]["birthday"], BIRTHDAY);
    assert!(wallet.call(add).is_err());
    assert_eq!(wallet.sync(&chain, 50, 2), [(BIRTHDAY, chain.tip())]);
    for _ in 0..2 {
        wallet.assert_synced(&chain);
        let mut request = delivery(&wallet.handle);
        let mut plan = migration(&wallet.handle);
        assert!(crate::wallet_delivery::dispatch(&request).is_err());
        assert!(crate::zip318::plan_zip318_migration_json(&plan).is_err());
        for index in [json!(0), json!(1), Value::Null, json!(-1), json!(2)] {
            request["account_index"] = index.clone();
            plan["account_index"] = index.clone();
            assert_eq!(
                crate::wallet_delivery::dispatch(&request).is_ok(),
                index == 0 || index == 1
            );
            assert_eq!(
                crate::zip318::plan_zip318_migration_json(&plan).is_ok(),
                index == 0
            );
        }
        let root = wallet.call(json!({"op":"view","account_index":0})).unwrap();
        let child = wallet.call(json!({"op":"view","account_index":1})).unwrap();
        assert!(root["outputs"].as_array().unwrap().is_empty());
        assert_eq!(child["outputs"].as_array().unwrap().len(), 1);
        assert!(child["inputs"]["sapling"]["notes"]
            .as_array()
            .unwrap()
            .is_empty());
        let balances = wallet
            .call(json!({"op":"balances","account_index":1}))
            .unwrap();
        assert_eq!(balances["sapling"]["total"], 0);
        assert_eq!(balances["transparent"]["spendable"], NOTE);
        for index in [json!(-1), json!(2), json!(null), json!("1")] {
            assert!(wallet
                .call(json!({"op":"view","account_index":index}))
                .is_err());
        }
        wallet.reopen();
    }
}
