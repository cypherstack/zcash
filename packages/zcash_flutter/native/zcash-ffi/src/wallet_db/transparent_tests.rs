//! Transparent coins, which the scan finds in compact blocks, on made-up
//! chains.
use super::*;
use rand::{RngExt, SeedableRng};
use rand_chacha::ChaCha8Rng;
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
};
use zcash_client_backend::proto::compact_formats::{CompactTx, CompactTxIn, TxOut};
use zcash_client_sqlite::pool_migration::orchard_ironwood::PoolMigrations;
use zcash_keys::{
    encoding::AddressCodec,
    keys::{
        transparent::{IncomingViewingKey, NonHardenedChildIndex},
        UnifiedFullViewingKey, UnifiedSpendingKey,
    },
};
use zcash_pool_migration::{
    denomination::DenominationPlan,
    engine::{
        BuiltTransaction, MigrationState, MigrationStatus, MigrationTransaction,
        MigrationTransferId, MigrationTxKind, MigrationTxState, PoolMigrationWrite,
    },
    preparation::PreparationPlan,
    satisfiability::ReplanThreshold,
    scheduling::AnchorBucketInterval,
};
use zcash_protocol::{value::Zatoshis, TxId};
use zcash_transparent::{
    address::{Script, TransparentAddress},
    bundle::OutPoint,
};

const KEY: [u8; 32] = [12; 32];
const BIRTH: u32 = 3_428_143;
/// How many addresses past the last one used are watched.
const WINDOW: u32 = 200;
const STRANGER: TransparentAddress = TransparentAddress::PublicKeyHash([10; 20]);

static VIEWING: LazyLock<UnifiedFullViewingKey> = LazyLock::new(|| {
    UnifiedSpendingKey::from_seed(&MainNetwork, &[42; 32], zip32::AccountId::ZERO)
        .unwrap()
        .to_unified_full_viewing_key()
});

fn external(index: u32) -> TransparentAddress {
    let key = VIEWING.p2pkh().unwrap().derive_external_ivk().unwrap();
    key.derive_address(NonHardenedChildIndex::from_index(index).unwrap())
        .unwrap()
}

fn internal(index: u32) -> TransparentAddress {
    let key = VIEWING.p2pkh().unwrap().derive_internal_ivk().unwrap();
    key.derive_address(NonHardenedChildIndex::from_index(index).unwrap())
        .unwrap()
}

fn ephemeral(index: u32) -> TransparentAddress {
    let key = VIEWING.p2pkh().unwrap().derive_ephemeral_ivk().unwrap();
    key.derive_ephemeral_address(NonHardenedChildIndex::from_index(index).unwrap())
        .unwrap()
}

thread_local! {
    /// The same in every run, so that a random chain can be made again.
    static IDS: RefCell<ChaCha8Rng> = RefCell::new(ChaCha8Rng::seed_from_u64(0));
}

fn random_bytes() -> [u8; 32] {
    IDS.with_borrow_mut(|ids| ids.random())
}

/// A transaction with an id of its own.
fn tx(inputs: &[OutPoint], outputs: &[(TransparentAddress, u64)]) -> CompactTx {
    CompactTx {
        txid: random_bytes().to_vec(),
        vin: inputs
            .iter()
            .map(|spent| CompactTxIn {
                prevout_txid: spent.hash().to_vec(),
                prevout_index: spent.n(),
            })
            .collect(),
        vout: outputs
            .iter()
            .map(|(to, value)| TxOut {
                value: *value,
                script_pub_key: Script::from(to.script()).0 .0,
            })
            .collect(),
        ..Default::default()
    }
}

/// A payment from someone else.
fn deposit(outputs: &[(TransparentAddress, u64)]) -> CompactTx {
    tx(&[OutPoint::new(random_bytes(), 0)], outputs)
}

fn output(of: &CompactTx, index: u32) -> OutPoint {
    OutPoint::new(of.txid[..].try_into().unwrap(), index)
}

#[derive(Clone)]
struct Chain(Vec<CompactBlock>);

impl Chain {
    fn new() -> Self {
        Self(vec![])
    }

    fn tip(&self) -> u32 {
        BIRTH - 1 + self.0.len() as u32
    }

    fn hash(&self, height: u32) -> [u8; 32] {
        match height.checked_sub(BIRTH) {
            Some(i) => self.0[i as usize].hash().0,
            None => [0; 32],
        }
    }

    /// Mines a block with a coinbase of someone else's before `txs`.
    fn mine(&mut self, txs: &[&CompactTx]) -> u32 {
        self.mine_with(tx(&[], &[(STRANGER, 1_000)]), txs)
    }

    fn mine_with(&mut self, coinbase: CompactTx, txs: &[&CompactTx]) -> u32 {
        let height = self.tip() + 1;
        let mut vtx = vec![coinbase];
        vtx.extend(txs.iter().map(|tx| (*tx).clone()));
        for (index, tx) in vtx.iter_mut().enumerate() {
            tx.index = index as u64;
        }
        self.0.push(CompactBlock {
            height: height.into(),
            hash: random_bytes().to_vec(),
            prev_hash: self.hash(height - 1).to_vec(),
            time: 1_800_000_000 + height,
            vtx,
            chain_metadata: Some(Default::default()),
            ..Default::default()
        });
        height
    }

    fn mine_empty(&mut self, count: u32) {
        for _ in 0..count {
            self.mine(&[]);
        }
    }

    /// Takes away the blocks above `height`.
    fn cut(&mut self, height: u32) {
        self.0.truncate((height + 1 - BIRTH) as usize);
    }

    fn state(&self, height: u32) -> Value {
        let hash = zcash_primitives::block::BlockHash(self.hash(height));
        json!({"height":height,"hash":hash.to_string()})
    }

    fn transactions(&self) -> impl Iterator<Item = (u32, &CompactTx)> {
        let blocks = self.0.iter();
        blocks.flat_map(|b| b.vtx.iter().map(|tx| (u32::from(b.height()), tx)))
    }
}

struct Fixture {
    _dir: tempfile::TempDir,
    wallet: Wallet,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let ufvk = VIEWING.encode(&MainNetwork).unwrap();
        let text = format!("zcash-account-fingerprint-v1\0mainnet\0{}\0{ufvk}", 0);
        let mut wallet = Wallet::connect(
            &json!({"path":dir.path().canonicalize().unwrap().join("wallet.db"),"wallet":"fixture",
                "network":"main","fingerprint":hex::encode(Sha256::digest(text))}),
            &KEY,
            true,
        )
        .unwrap();
        let prior = Chain::new().state(BIRTH - 1);
        wallet
            .initialize(&json!({"ufvk":ufvk,"birthday":prior}))
            .unwrap();
        Self { _dir: dir, wallet }
    }

    /// Scans what is missing of `chain` in batches of `limit` blocks.
    fn sync(&mut self, chain: &Chain, limit: u32) {
        let next = json!({"tip":chain.tip(),"limit":limit});
        while let Some(start) = self.wallet.next(&next).unwrap()["start"].as_u64() {
            let start = start as u32;
            let blocks: Vec<_> = chain.0[(start - BIRTH) as usize..]
                .iter()
                .take(limit as usize)
                .map(|block| STANDARD.encode(block.encode_to_vec()))
                .collect();
            let last = start + blocks.len() as u32 - 1;
            let req = json!({"prior":chain.state(start - 1),"blocks":blocks});
            let reply = self.wallet.scan(&req).unwrap();
            // It starts over when these blocks show it a coin in one of those
            // before them.
            assert!(
                reply["scanned"] == last || (reply["scanned"] == BIRTH - 1 && start > BIRTH),
                "{reply}"
            );
        }
    }

    /// Goes back to the block at `height`, which `chain` has too.
    fn rewind(&mut self, chain: &Chain, height: u32) {
        self.wallet
            .rewind(&json!({"height":height,"prior":chain.state(height)}))
            .unwrap();
    }

    fn rescan(&mut self) {
        self.wallet.rewind(&json!({"height":null})).unwrap();
    }

    fn add_migration(&mut self, state: &MigrationState) {
        let (params, account) = (self.wallet.params, self.wallet.account.unwrap());
        PoolMigrations::for_account(params, SystemClock, &mut self.wallet.conn, account)
            .unwrap()
            .replace_migration(state)
            .unwrap();
    }

    /// How many addresses are watched.
    fn watched(&mut self) -> usize {
        let addresses = self.wallet.db().get_transparent_receiver_accounts();
        addresses.unwrap().len()
    }

    fn coins(&mut self) -> Vec<Value> {
        let mut view = self.wallet.view(self.wallet.account).unwrap();
        view["outputs"].as_array_mut().unwrap().split_off(0)
    }

    /// The value and the status of each coin, the oldest first.
    fn statuses(&mut self) -> Vec<(u64, String)> {
        let coins = self.coins();
        coins
            .iter()
            .map(|c| {
                let status = c["status"].as_str().unwrap().to_owned();
                (c["value"].as_u64().unwrap(), status)
            })
            .collect()
    }

    fn values(&mut self) -> Vec<u64> {
        let mut values: Vec<_> = self.statuses().into_iter().map(|(v, _)| v).collect();
        values.sort();
        values
    }
}

/// A migration that ended with its only transaction, mined at `height`.
fn finished_migration(height: u32) -> MigrationState {
    let txid = TxId::from_bytes(random_bytes());
    let transfer = MigrationTransaction::from_parts(
        MigrationTransferId::new(0),
        MigrationTxKind::Transfer { crossing: 0 },
        Some(BuiltTransaction::from_parts(vec![1], txid)),
        vec![],
        height.into(),
        height.into(),
        None,
        MigrationTxState::Mined {
            txid,
            height: height.into(),
        },
        None,
        None,
        vec![random_bytes()],
        None,
        None,
    );
    let zero = Zatoshis::ZERO;
    MigrationState::from_parts(
        MigrationStatus::Complete,
        DenominationPlan::from_stored_parts(vec![], zero, None, zero, zero, zero).unwrap(),
        PreparationPlan::from_parts(vec![], vec![]),
        vec![transfer.unwrap()],
        AnchorBucketInterval::ZIP_318,
        ReplanThreshold::DEFAULT,
    )
}

fn status(value: u64, status: &str) -> (u64, String) {
    (value, status.into())
}

#[test]
fn a_batch_is_followed_through_every_address_it_brings_into_view() {
    // Each of these is the last address that the one after it in the list
    // brings into view, and the last one is watched from the start.
    let chained = [
        deposit(&[(external(4 * WINDOW - 1), 40_000)]),
        deposit(&[(internal(2 * WINDOW - 1), 30_000)]),
        deposit(&[(external(3 * WINDOW - 1), 20_000)]),
        deposit(&[(external(2 * WINDOW - 1), 10_000)]),
        deposit(&[
            (external(WINDOW - 1), 50_000),
            (internal(WINDOW - 1), 60_000),
        ]),
    ];
    let expected = [10_000, 20_000, 30_000, 40_000, 50_000, 60_000];
    let mut one_block = Chain::new();
    one_block.mine(&chained.each_ref());
    let mut one_each = Chain::new();
    for tx in &chained {
        one_each.mine(&[tx]);
    }
    for chain in [one_block, one_each] {
        let mut wallet = Fixture::new();
        wallet.sync(&chain, 100);
        assert_eq!(wallet.values(), expected);
    }
}

#[test]
fn a_payment_mined_before_its_address_is_watched_takes_a_rescan() {
    let early = deposit(&[(external(WINDOW), 50_000)]);
    let bridge = deposit(&[(external(0), 60_000)]);
    let mut chain = Chain::new();
    chain.mine(&[&early]);
    chain.mine(&[&bridge]);
    let mut wallet = Fixture::new();
    wallet.sync(&chain, 1);
    assert_eq!(wallet.values(), [60_000]);
    // The addresses that the first scan brought into view stay watched.
    wallet.rescan();
    wallet.sync(&chain, 1);
    assert_eq!(wallet.values(), [50_000, 60_000]);
}

#[test]
fn a_second_output_of_a_known_transaction_is_found_later() {
    let both = deposit(&[(external(0), 50_000), (external(WINDOW + 5), 60_000)]);
    let bridge = deposit(&[(external(10), 70_000)]);
    let mut chain = Chain::new();
    let height = chain.mine(&[&both]);
    let mut wallet = Fixture::new();
    wallet.sync(&chain, 1);
    // The wallet can go back to its birthday with these too.
    for _ in 0..2 {
        wallet.add_migration(&finished_migration(height));
    }
    chain.mine(&[&bridge]);
    wallet.sync(&chain, 1);
    assert_eq!(wallet.values(), [50_000, 60_000, 70_000]);
}

/// The scan sees the spend while the wallet does not watch the address of the
/// coin yet, and long before it does.
#[test]
fn a_second_output_that_was_spent_before_it_is_found_is_spent() {
    let both = deposit(&[(external(0), 50_000), (external(WINDOW + 5), 60_000)]);
    let spend = tx(&[output(&both, 1)], &[(STRANGER, 55_000)]);
    let bridge = deposit(&[(external(10), 70_000)]);
    let mut chain = Chain::new();
    chain.mine(&[&both]);
    chain.mine_empty(3);
    chain.mine(&[&spend]);
    chain.mine_empty(150);
    chain.mine(&[&bridge]);
    for limit in [1, 100, 1_000] {
        let mut wallet = Fixture::new();
        wallet.sync(&chain, limit);
        assert_eq!(wallet.values(), [50_000, 70_000], "batches of {limit}");
    }
}

/// A payment to a TEX address that another wallet with the same seed made, and
/// whose second transaction is not mined, or no longer.
#[test]
fn an_unfinished_payment_to_a_tex_address_holds_its_coin_until_it_expires() {
    let funds = deposit(&[(external(0), 90_000)]);
    let first = tx(&[output(&funds, 0)], &[(ephemeral(0), 80_000)]);
    let second = tx(&[output(&first, 0)], &[(STRANGER, 70_000)]);
    let mut paid = Chain::new();
    paid.mine(&[&funds]);
    let height = paid.mine(&[&first]);
    for reorganized in [false, true] {
        let mut chain = paid.clone();
        let mut wallet = Fixture::new();
        if reorganized {
            chain.mine(&[&second]);
            wallet.sync(&chain, 100);
            assert_eq!(wallet.statuses(), []);
            chain.cut(height);
            wallet.rewind(&chain, height);
        }
        chain.mine_empty(40);
        wallet.sync(&chain, 100);
        assert_eq!(wallet.statuses(), [status(80_000, "held")]);
        chain.mine_empty(1);
        wallet.sync(&chain, 100);
        assert_eq!(wallet.statuses(), [status(80_000, "spendable")]);
    }
}

/// A node would learn which transaction the wallet asks it for.
#[test]
fn a_transaction_is_fetched_only_when_it_can_have_a_memo_for_the_wallet() {
    let received = deposit(&[(external(0), 50_000)]);
    // The wallet can open what it sent, in any pool.
    let sent = tx(&[output(&received, 0)], &[(STRANGER, 40_000)]);
    let mut chain = Chain::new();
    let mut wallet = Fixture::new();
    for (tx, known) in [(&received, true), (&sent, false)] {
        let height = chain.mine(&[tx]);
        wallet.sync(&chain, 100);
        let txid = TxId::from_bytes(tx.txid[..].try_into().unwrap()).to_string();
        let memos = wallet
            .wallet
            .memos(&json!({"txid":txid,"height":height}))
            .unwrap();
        assert_eq!(memos, json!({"mined":true,"known":known,"memos":[]}));
    }
}

#[test]
fn a_coin_spent_in_its_own_block_is_spent() {
    let mut chain = Chain::new();
    let first = deposit(&[(external(0), 50_000), (external(1), 60_000)]);
    let second = tx(&[output(&first, 0)], &[(internal(0), 40_000)]);
    let third = tx(&[output(&second, 0)], &[(STRANGER, 30_000)]);
    chain.mine(&[&first, &second, &third]);
    let mut wallet = Fixture::new();
    wallet.sync(&chain, 1);
    assert_eq!(wallet.values(), [60_000]);
}

#[test]
fn a_reorganized_spend_holds_its_coin_until_it_expires() {
    let kept = deposit(&[(external(0), 50_000), (external(0), 60_000)]);
    let spent = tx(&[output(&kept, 0)], &[(STRANGER, 40_000)]);
    let late = deposit(&[(external(1), 70_000)]);
    let mut chain = Chain::new();
    chain.mine(&[&kept]);
    let shared = chain.tip();
    chain.mine(&[&spent, &late]);
    let mut wallet = Fixture::new();
    wallet.sync(&chain, 100);
    assert_eq!(
        wallet.statuses(),
        [status(60_000, "spendable"), status(70_000, "spendable")]
    );

    chain.cut(shared);
    wallet.rewind(&chain, shared);
    // The spend was first seen in block `shared + 1`.
    chain.mine_empty(40);
    wallet.sync(&chain, 100);
    let held = [status(50_000, "held"), status(60_000, "spendable")];
    assert_eq!(wallet.statuses(), held);
    let mut expired = chain.clone();
    expired.mine_empty(1);
    wallet.sync(&expired, 100);
    let free = [status(50_000, "spendable"), status(60_000, "spendable")];
    assert_eq!(wallet.statuses(), free);

    // It is mined after all, as one with a later expiry height can be.
    expired.mine(&[&late, &spent]);
    wallet.sync(&expired, 100);
    let mined = [status(60_000, "spendable"), status(70_000, "spendable")];
    assert_eq!(wallet.statuses(), mined);
}

#[test]
fn a_coinbase_output_can_be_spent_after_a_hundred_confirmations() {
    let mut chain = Chain::new();
    let coinbase = tx(&[], &[(external(0), 50_000)]);
    chain.mine_with(coinbase, &[&deposit(&[(external(0), 60_000)])]);
    chain.mine_empty(98);
    let mut wallet = Fixture::new();
    let immature = [status(60_000, "spendable"), status(50_000, "immature")];
    for rescanned in [false, true] {
        wallet.sync(&chain, 100);
        let mut statuses = wallet.statuses();
        statuses.sort_by_key(|(value, _)| std::cmp::Reverse(*value));
        assert_eq!(statuses, immature, "rescanned: {rescanned}");
        let coinbase = |coin: &Value| coin["is_coinbase"].as_bool().unwrap();
        assert_eq!(wallet.coins().iter().filter(|c| coinbase(c)).count(), 1);
        wallet.rescan();
    }
    chain.mine_empty(1);
    wallet.sync(&chain, 100);
    assert!(wallet.statuses().iter().all(|(_, s)| s == "spendable"));
}

#[test]
fn coins_not_worth_their_fee_are_listed_and_not_spendable() {
    let mut chain = Chain::new();
    chain.mine(&[&deposit(&[(external(0), 5_000), (external(1), 5_001)])]);
    let mut wallet = Fixture::new();
    wallet.sync(&chain, 100);
    let expected = [status(5_000, "uneconomic"), status(5_001, "spendable")];
    assert_eq!(wallet.statuses(), expected);
}

#[test]
fn a_spend_of_a_coin_from_before_the_birthday_counts_as_a_payment() {
    let before = OutPoint::new([7; 32], 0);
    let mut chain = Chain::new();
    chain.mine(&[&tx(&[before], &[(external(1), 40_000)])]);
    let mut wallet = Fixture::new();
    wallet.sync(&chain, 100);
    assert_eq!(wallet.values(), [40_000]);
    let account = wallet.wallet.account.unwrap();
    let birthday = wallet.wallet.db().get_account_birthday(account).unwrap();
    assert_eq!(birthday, BIRTH.into());
}

/// The first of the two transactions of a payment to a TEX address pays an
/// ephemeral address of the wallet, and the recipient may refund that one.
#[test]
fn a_refund_to_an_ephemeral_address_can_be_spent() {
    let mut chain = Chain::new();
    let refund = deposit(&[(ephemeral(3), 50_000)]);
    chain.mine(&[&refund]);
    chain.mine_empty(4);
    let mut wallet = Fixture::new();
    wallet.sync(&chain, 100);
    assert_eq!(wallet.statuses(), [status(50_000, "spendable")]);

    let tip = chain.tip();
    let mut request = json!({"action":"prepare","tip":tip,"expiry":tip + 41,"source":"transparent",
        "outpoints":[name(&output(&refund, 0))],"payments":[],"send_all":false,"seed":hex::encode([42; 32])});
    let handle = hex::encode(random_bytes());
    let session = Arc::new(Mutex::new(Some(wallet.wallet)));
    SESSIONS.lock().unwrap().insert(handle.clone(), session);
    request["handle"] = json!(handle);
    let signed = crate::wallet_delivery::dispatch(&request).unwrap();
    assert_eq!(signed["input"], 50_000);
    access(&json!({"op":"close","handle":handle}), &KEY).unwrap();
}

/// As coin control names a coin.
fn name(coin: &OutPoint) -> String {
    format!("{}:{}", TxId::from_bytes(*coin.hash()), coin.n())
}

/// What a wallet that watched its addresses from the start would hold.
#[derive(Debug, PartialEq)]
struct Truth {
    /// Address, outpoint, value, height and whether it is a coinbase output.
    coins: BTreeSet<(String, String, u64, u32, bool)>,
    /// What each transaction paid the wallet and spent of it, by height and
    /// txid.
    history: BTreeMap<(u32, String), (u64, u64)>,
}

struct Addresses {
    scopes: [Vec<TransparentAddress>; 2],
    of: HashMap<Vec<u8>, (usize, u32)>,
}

impl Addresses {
    fn get(&mut self, scope: usize, index: u32) -> TransparentAddress {
        for next in self.scopes[scope].len() as u32..=index {
            let address = [external, internal][scope](next);
            let script = Script::from(address.script()).0 .0;
            self.of.insert(script, (scope, next));
            self.scopes[scope].push(address);
        }
        self.scopes[scope][index as usize]
    }

    /// With the addresses up to the `last` one of each scope.
    fn truth(&self, chain: &Chain, last: [u32; 2]) -> Truth {
        let mut unspent: HashMap<OutPoint, (String, String, u64, u32, bool)> = HashMap::new();
        let mut history = BTreeMap::new();
        for (height, tx) in chain.transactions() {
            let (mut received, mut spent) = (0, 0);
            for input in &tx.vin {
                let outpoint = input.prevout().unwrap();
                if let Some((_, _, value, ..)) = unspent.remove(&outpoint) {
                    spent += value;
                }
            }
            for (index, out) in tx.vout.iter().enumerate() {
                let to = self.of.get(&out.script_pub_key);
                if let Some((scope, child)) = to.filter(|(scope, child)| *child <= last[*scope]) {
                    let outpoint = output(tx, index as u32);
                    let address = self.scopes[*scope][*child as usize].encode(&MainNetwork);
                    let coin = (address, name(&outpoint), out.value, height, tx.index == 0);
                    received += out.value;
                    unspent.insert(outpoint, coin);
                }
            }
            if received + spent > 0 {
                let txid = TxId::from_bytes(tx.txid[..].try_into().unwrap());
                history.insert((height, txid.to_string()), (received, spent));
            }
        }
        Truth {
            coins: unspent.into_values().collect(),
            history,
        }
    }

    /// The last address of `scope` that a wallet restored from `chain` watches:
    /// the window of ZIP 333 steps past the last address it finds used in it,
    /// until it finds none.
    fn last_watched(&self, chain: &Chain, scope: usize) -> u32 {
        let paid = chain.transactions().flat_map(|(_, tx)| &tx.vout);
        let used: BTreeSet<u32> = paid
            .filter_map(|out| self.of.get(&out.script_pub_key))
            .filter_map(|(s, index)| (*s == scope).then_some(*index))
            .collect();
        let mut start = 0;
        while let Some(last) = used.range(start..start + WINDOW).next_back() {
            start = last + 1;
        }
        start + WINDOW - 1
    }
}

fn found(wallet: &mut Fixture) -> Truth {
    let coins = wallet.coins();
    let coins = coins
        .iter()
        .map(|c| {
            let text = |name: &str| c[name].as_str().unwrap();
            (
                text("address").to_owned(),
                format!("{}:{}", text("txid"), c["output_index"]),
                c["value"].as_u64().unwrap(),
                c["height"].as_u64().unwrap() as u32,
                c["is_coinbase"].as_bool().unwrap(),
            )
        })
        .collect();
    let mut history = BTreeMap::new();
    let mut offset = 0;
    let hash = wallet.wallet.info().unwrap()["hash"].take();
    loop {
        let page = json!({"hash":hash,"offset":offset});
        let page = wallet.wallet.history_page(&page).unwrap();
        let entries = page["entries"].as_array().unwrap();
        for entry in entries {
            let txid = hex::decode(entry["tx"].as_str().unwrap()).unwrap();
            let txid = TxId::from_bytes(txid[..].try_into().unwrap()).to_string();
            let number = |name: &str| entry[name].as_u64().unwrap();
            let amounts = (number("received"), number("spent"));
            history.insert((number("height") as u32, txid), amounts);
        }
        offset += entries.len();
        if page["more"] != true {
            break;
        }
    }
    Truth { coins, history }
}

/// Payments, spends, coinbases and reorganizations at random, scanned in
/// batches of any size, against the coins read straight out of the blocks.
///
/// Every other chain also pays addresses that are not watched yet. The wallet
/// misses some of those coins, but must not show one that is spent.
fn random_chain(seed: u64) {
    let beyond = seed % 2 == 1;
    let mut random = ChaCha8Rng::seed_from_u64(seed);
    IDS.set(ChaCha8Rng::seed_from_u64(!seed));
    let mut addresses = Addresses {
        scopes: Default::default(),
        of: HashMap::new(),
    };
    let mut chain = Chain::new();
    let mut wallet = Fixture::new();
    // The first height at which the wallet saw each transaction.
    let mut seen: HashMap<Vec<u8>, (u32, CompactTx)> = HashMap::new();
    for step in 0..10 {
        let mut reusable: Vec<CompactTx> = vec![];
        if step > 0 && random.random_ratio(1, 3) {
            let depth = random.random_range(1..=chain.0.len().min(8)) as u32;
            let shared = chain.tip() - depth;
            reusable = chain.0[(shared + 1 - BIRTH) as usize..]
                .iter()
                .flat_map(|block| block.vtx[1..].to_vec())
                .collect();
            chain.cut(shared);
            wallet.rewind(&chain, shared);
        }
        for _ in 0..random.random_range(1..=9) {
            mine_random(
                &mut chain,
                &mut addresses,
                &mut reusable,
                &mut random,
                beyond,
            );
        }
        if random.random_ratio(1, 8) {
            chain.mine_empty(random.random_range(30..=110));
        }
        let from = wallet.wallet.info().unwrap()["scanned"].as_u64();
        for (height, tx) in chain.transactions() {
            if from.is_none_or(|from| u64::from(height) > from) {
                let first = seen.entry(tx.txid.clone()).or_insert((height, tx.clone()));
                first.0 = first.0.min(height);
            }
        }
        let limit = [1, 2, 5, 100][random.random_range(0..4)];
        wallet.sync(&chain, limit);
        let truth = addresses.truth(&chain, [u32::MAX; 2]);
        let context = format!("seed {seed}, step {step}");
        if beyond {
            let shown = found(&mut wallet).coins;
            let wrong: Vec<_> = shown.difference(&truth.coins).collect();
            assert!(wrong.is_empty(), "{context}: {wrong:?}");
            continue;
        }
        assert_eq!(found(&mut wallet), truth, "{context}");

        let mined: HashSet<_> = chain.transactions().map(|(_, tx)| &tx.txid).collect();
        let target = chain.tip() + 1;
        let holders = seen
            .values()
            .filter(|(first, tx)| !mined.contains(&tx.txid) && first + 40 >= target);
        let held: HashSet<_> = holders
            .flat_map(|(_, tx)| &tx.vin)
            .map(|input| name(&input.prevout().unwrap()))
            .collect();
        for coin in wallet.coins() {
            let outpoint = format!(
                "{}:{}",
                coin["txid"].as_str().unwrap(),
                coin["output_index"]
            );
            let age = target - coin["height"].as_u64().unwrap() as u32;
            let expected = if coin["value"].as_u64().unwrap() <= 5_000 {
                "uneconomic"
            } else if coin["is_coinbase"] == true && age < 100 {
                "immature"
            } else if held.contains(&outpoint) {
                "held"
            } else {
                "spendable"
            };
            assert_eq!(coin["status"], expected, "{context}, {outpoint}");
        }
    }
    let mut restored = Fixture::new();
    restored.sync(&chain, 1_000);
    // A scan that brings no more addresses into view had all of them in view
    // from its first block.
    let mut watched = 0;
    while beyond && watched < restored.watched() {
        watched = restored.watched();
        restored.rescan();
        restored.sync(&chain, 1_000);
    }
    let last = [0, 1].map(|scope| addresses.last_watched(&chain, scope));
    let truth = addresses.truth(&chain, last);
    assert_eq!(found(&mut restored), truth, "seed {seed}, restored");
}

fn mine_random(
    chain: &mut Chain,
    addresses: &mut Addresses,
    reusable: &mut Vec<CompactTx>,
    random: &mut ChaCha8Rng,
    beyond: bool,
) {
    // Unless `beyond`, payments go up to the last address watched when the
    // block is mined, whatever else the same batch holds.
    let last: [u32; 2] = [0, 1].map(|scope| addresses.last_watched(chain, scope));
    let mut txs: Vec<CompactTx> = vec![];
    for tx in std::mem::take(reusable) {
        // Mined again when what it spends is still there, and what it pays is
        // watched without the blocks that are gone.
        let inputs_mined = tx.vin.iter().all(|input| {
            let spent = |other: &CompactTx| other.vin.contains(input);
            let mut others = chain.transactions().map(|(_, tx)| tx).chain(&txs);
            let foreign = input.prevout_index == u32::MAX;
            let known = chain
                .transactions()
                .map(|(_, tx)| tx)
                .chain(&txs)
                .any(|tx| tx.txid == input.prevout_txid);
            (foreign || known) && !others.any(spent)
        });
        let watched = tx.vout.iter().all(|out| {
            let own = addresses.of.get(&out.script_pub_key);
            beyond || own.is_none_or(|(scope, index)| *index <= last[*scope])
        });
        if inputs_mined && watched && random.random_bool(0.5) {
            txs.push(tx);
        }
    }
    let mut pay = |random: &mut ChaCha8Rng| -> (TransparentAddress, u64) {
        let value = if random.random_ratio(1, 8) {
            random.random_range(4_000..6_000)
        } else {
            random.random_range(10_000..100_000)
        };
        if random.random_ratio(1, 4) {
            return (STRANGER, value);
        }
        let scope = usize::from(random.random_ratio(1, 3));
        let index = if random.random_ratio(1, 12) {
            last[scope] + u32::from(beyond) * random.random_range(0..=WINDOW / 10)
        } else {
            random.random_range(0..=last[scope] + 5 - WINDOW)
        };
        (addresses.get(scope, index), value)
    };
    for _ in 0..random.random_range(0..3) {
        let outputs: Vec<_> = (0..random.random_range(1..=3))
            .map(|_| pay(random))
            .collect();
        let spent: HashSet<_> = chain
            .transactions()
            .map(|(_, tx)| tx)
            .chain(&txs)
            .flat_map(|tx| &tx.vin)
            .map(|input| input.prevout().unwrap())
            .collect();
        // Coins of the same block can be spent in it.
        let mut coins: Vec<_> = chain
            .transactions()
            .map(|(_, tx)| tx)
            .chain(&txs)
            .flat_map(|tx| (0..tx.vout.len() as u32).map(|i| output(tx, i)))
            .filter(|coin| !spent.contains(coin))
            .collect();
        coins.sort_by_key(|coin| (*coin.hash(), coin.n()));
        let inputs: Vec<_> = if coins.is_empty() || random.random_ratio(1, 3) {
            vec![OutPoint::new(random_bytes(), u32::MAX)]
        } else {
            (0..random.random_range(1..=2.min(coins.len())))
                .map(|_| coins.swap_remove(random.random_range(0..coins.len())))
                .collect()
        };
        txs.push(tx(&inputs, &outputs));
    }
    let coinbase = if random.random_ratio(1, 6) {
        tx(&[], &[pay(random)])
    } else {
        tx(&[], &[(STRANGER, 1_000)])
    };
    chain.mine_with(coinbase, &txs.iter().collect::<Vec<_>>());
}

#[test]
fn random_chains_give_the_coins_that_their_blocks_hold() {
    let seeds = std::env::var("ZCASH_RANDOM_CHAINS").map_or(4, |n| n.parse().unwrap());
    let next = std::sync::atomic::AtomicU64::new(0);
    std::thread::scope(|threads| {
        for _ in 0..8 {
            threads.spawn(|| loop {
                let seed = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                if seed >= seeds {
                    break;
                }
                random_chain(seed);
            });
        }
    });
}
