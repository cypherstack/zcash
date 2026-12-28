//! Mined facts used for spend review and reconciliation. A locally created
//! send is a hold until mined. Treating its inputs as mined spends here
//! would both drop that hold and charge the transaction twice.
use super::*;
use crate::prover_shims::BuildRng;
use zcash_keys::address::{Address, UnifiedAddress};
use zcash_primitives::transaction::fees::zip317::marginal_fee;
use zcash_protocol::{consensus::COINBASE_MATURITY_BLOCKS, TxId};
use zcash_transparent::bundle::OutPoint;

// WalletRead does not enumerate unspent nullifiers and positions. Restrict
// the query to the one account, canonical blocks and fields Stack displays
// or presents to InputSource for revalidation.
fn inputs(conn: &Connection, account: AccountUuid) -> ResultOf<Value> {
    let mut result = json!({});
    for (pool, index) in [
        ("sapling", "output_index"),
        ("orchard", "action_index"),
        ("ironwood", "action_index"),
    ] {
        let mut query = conn.prepare(&format!(
            "SELECT b.height, t.txid, n.{index}, n.value, n.nf,
                    n.commitment_tree_position, n.is_change, b.hash
             FROM {pool}_received_notes n
             JOIN accounts a ON a.id=n.account_id
             JOIN transactions t ON t.id_tx=n.transaction_id
             JOIN blocks b ON b.height=t.mined_height
             WHERE a.uuid=? AND n.value>0
               AND NOT EXISTS (
                   SELECT 1 FROM {pool}_received_note_spends s
                   JOIN transactions st ON st.id_tx=s.transaction_id
                   JOIN blocks sb ON sb.height=st.mined_height
                   WHERE s.{pool}_received_note_id=n.id)
             ORDER BY b.height, t.txid, n.{index}"
        ))?;
        let mut rows = query.query([account.expose_uuid()])?;
        let mut notes = vec![];
        while let Some(r) = rows.next()? {
            let nf = hex::encode(r.get::<_, [u8; 32]>(4)?);
            notes.push(json!({
                "height":r.get::<_,u32>(0)?,
                "tx":hex::encode(r.get::<_,[u8;32]>(1)?),
                "output":r.get::<_,u32>(2)?,
                "value":r.get::<_,u64>(3)?,
                "nullifier":nf,
                "commitment_position":r.get::<_,u64>(5)?,
                "is_change":r.get::<_,bool>(6)?,
                "block_hash":hex::encode(r.get::<_,[u8;32]>(7)?),
            }));
        }
        result[pool] = json!({"notes":notes,"spends":[]});
    }
    Ok(result)
}

const PAGE_SIZE: u32 = 256;

// The pending migration view includes all regular transactions and
// fee-only scheduled rows. Those are not chain evidence. Keep the pending
// overlay separate so unmined inputs remain reserved until reconciliation.
fn history(
    conn: &Connection,
    account: AccountUuid,
    limit: u32,
    offset: u32,
) -> ResultOf<Vec<Value>> {
    let mut query = conn.prepare(
        "WITH touched AS (
            SELECT transaction_id, pool, CASE pool WHEN 4 THEN value ELSE 0 END AS ironwood
            FROM v_received_outputs WHERE account_id=(SELECT id FROM accounts WHERE uuid=?1)
            UNION ALL
            SELECT transaction_id, pool, 0 FROM v_received_output_spends
            WHERE account_id=(SELECT id FROM accounts WHERE uuid=?1)
         ), pools AS (
            SELECT transaction_id, GROUP_CONCAT(DISTINCT pool) AS ids, SUM(ironwood) AS ironwood
            FROM touched GROUP BY transaction_id
         )
         SELECT v.txid, b.height, b.hash, b.time, v.total_received, v.total_spent,
                v.fee_paid, v.zip318_kind, v.pool_crossing_value, pools.ids, pools.ironwood
         FROM v_transactions v
         JOIN blocks b ON b.height=v.mined_height
         JOIN transactions t ON t.txid=v.txid
         JOIN pools ON pools.transaction_id=t.id_tx
         WHERE v.account_uuid=?1
         ORDER BY b.height DESC, v.txid ASC LIMIT ?2 OFFSET ?3",
    )?;
    let mut rows = query.query((account.expose_uuid(), limit, offset))?;
    let mut history = vec![];
    while let Some(r) = rows.next()? {
        let pools = r
            .get::<_, String>(9)?
            .split(',')
            .map(|id| match id {
                "0" => Ok("transparent"),
                "2" => Ok("sapling"),
                "3" => Ok("orchard"),
                "4" => Ok("ironwood"),
                _ => Err(Unavailable),
            })
            .collect::<ResultOf<Vec<_>>>()?;
        history.push(json!({
            "tx":hex::encode(r.get::<_,[u8;32]>(0)?),
            "height":r.get::<_,u32>(1)?,
            "block_hash":hex::encode(r.get::<_,[u8;32]>(2)?),
            "time":r.get::<_,u32>(3)?,
            "received":r.get::<_,u64>(4)?,
            "spent":r.get::<_,u64>(5)?,
            "fee":r.get::<_,Option<u64>>(6)?,
            "zip318_kind":r.get::<_,i64>(7)?,
            "pool_crossing_value":r.get::<_,Option<u64>>(8)?,
            "pools":pools,
            "ironwood_received":r.get::<_,u64>(10)?,
        }));
    }
    Ok(history)
}

/// The transparent outputs of mined transactions that no mined transaction
/// spends, and the `status` of each for a transaction mined at `target`:
/// - `spendable`.
/// - `uneconomic`: it holds no more than the marginal fee of ZIP 317. Spending
///   it costs what it holds, and doing so with other coins shows that they are
///   of one wallet, which is what a dusting attack is for.
/// - `immature`: a coinbase output with less than a hundred confirmations.
/// - `held`: a transaction that is not mined and can still be spends it. That
///   is a send of this wallet, or a transaction that a reorganization took out
///   of the chain. For a coin at an ephemeral address it is also the second
///   transaction of a payment to a TEX address, which another wallet with the
///   same seed may have made. A scan does not see when a transaction expires:
///   librustzcash then goes by the default, 40 blocks, or 120 since NU7.
fn transparent(
    conn: &Connection,
    account: AccountUuid,
    params: WalletNetwork,
    target: BlockHeight,
) -> ResultOf<Vec<Value>> {
    let mut query = conn.prepare(
        "SELECT o.address, t.txid, o.output_index, o.value_zat, b.height,
                b.hash, b.time, t.tx_index
         FROM transparent_received_outputs o
         JOIN accounts a ON a.id=o.account_id
         JOIN transactions t ON t.id_tx=o.transaction_id
         JOIN blocks b ON b.height=t.mined_height
         WHERE a.uuid=? AND o.coin_kind=0 AND NOT EXISTS (
              SELECT 1 FROM transparent_received_output_spends s
              JOIN transactions st ON st.id_tx=s.transaction_id
              JOIN blocks sb ON sb.height=st.mined_height
              WHERE s.transparent_received_output_id=o.id)
         ORDER BY b.height, t.txid, o.output_index",
    )?;
    let mut rows = query.query([account.expose_uuid()])?;
    let mut coins = vec![];
    let mut receivers = HashSet::new();
    while let Some(r) = rows.next()? {
        let address = r.get::<_, String>(0)?;
        let receiver = Address::decode(&params, &address).and_then(|a| a.to_transparent_address());
        receivers.insert(receiver.ok_or(Unavailable)?.into());
        let txid = r.get(1)?;
        let outpoint = OutPoint::new(txid, r.get(2)?);
        coins.push((
            outpoint.clone(),
            json!({
                "address":address,
                "txid":TxId::from_bytes(txid).to_string(),
                "output_index":outpoint.n(),
                "value":r.get::<_,u64>(3)?,
                "height":r.get::<_,u32>(4)?,
                "block_hash":hex::encode(r.get::<_,[u8;32]>(5)?),
                "block_time":r.get::<_,u32>(6)?,
                "is_coinbase":r.get::<_,Option<u32>>(7)? == Some(0),
            }),
        ));
    }
    let db = WalletDb::from_connection(conn, params, SystemClock, BuildRng::os());
    let spendable = selection::spendable_coins(&db, receivers, target.into())?;
    let marginal = marginal_fee(&params, target).into_u64();
    Ok(coins
        .into_iter()
        .map(|(outpoint, mut coin)| {
            let mined = coin["height"].as_u64().unwrap_or_default();
            coin["status"] = json!(if spendable.contains(&outpoint) {
                "spendable"
            } else if coin["value"].as_u64() <= Some(marginal) {
                "uneconomic"
            } else if coin["is_coinbase"] == true
                && u64::from(target) < mined + u64::from(COINBASE_MATURITY_BLOCKS)
            {
                "immature"
            } else {
                "held"
            });
            coin
        })
        .collect())
}

/// The payments and moves of the account that were handed over for broadcast,
/// mined ones included, oldest first. The transaction, what it spends and its
/// recipients are librustzcash's; the delivery table adds that the wallet
/// submitted it and whether a node took it. A refused first send has no
/// transaction left. Steps of a migration are not listed.
fn sends(conn: &Connection, account: AccountUuid, params: WalletNetwork) -> ResultOf<Vec<Value>> {
    let db = WalletDb::from_connection(conn, params, SystemClock, BuildRng::os());
    let mut query = conn.prepare(
        "SELECT t.id_tx, t.txid, d.status='accepted', t.fee, t.expiry_height,
                COALESCE(t.target_height, 1)-1
         FROM ext_wallet_delivery d JOIN transactions t ON t.txid=d.txid
         WHERE d.account=? AND d.migration IS NULL AND d.status<>'refused'
         ORDER BY t.id_tx",
    )?;
    let notes = |pool: &str, id: i64| -> ResultOf<Vec<String>> {
        let mut query = conn.prepare_cached(&format!(
            "SELECT n.nf FROM {pool}_received_note_spends s
             JOIN {pool}_received_notes n ON n.id=s.{pool}_received_note_id
             WHERE s.transaction_id=? ORDER BY n.id"
        ))?;
        let rows = query.query_map([id], |r| Ok(hex::encode(r.get::<_, [u8; 32]>(0)?)))?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    };
    let mut coins = conn.prepare(
        "SELECT t.txid, o.output_index FROM transparent_received_output_spends s
         JOIN transparent_received_outputs o ON o.id=s.transparent_received_output_id
         JOIN transactions t ON t.id_tx=o.transaction_id
         WHERE s.transaction_id=? ORDER BY o.id",
    )?;
    // Outputs without a recipient address are the wallet's own: the change of
    // a payment, and all there is of a move.
    let mut paid = conn.prepare(
        "SELECT to_address, output_pool, value, memo FROM sent_notes
         WHERE transaction_id=?1 AND (?2 OR to_address IS NOT NULL)
         ORDER BY output_pool, output_index",
    )?;
    let mut rows = query.query([account.expose_uuid()])?;
    let mut sends = vec![];
    while let Some(r) = rows.next()? {
        let id = r.get(0)?;
        let mut source = "ironwood";
        let mut nullifiers = notes(source, id)?;
        if nullifiers.is_empty() {
            source = "sapling";
            nullifiers = notes(source, id)?;
        }
        let outpoints = coins
            .query_map([id], |r| {
                let txid = TxId::from_bytes(r.get(0)?);
                Ok(format!("{txid}:{}", r.get::<_, u32>(1)?))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        if nullifiers.is_empty() {
            source = "transparent";
        }
        let mut outputs = paid.query((id, source != "ironwood"))?;
        let mut payments = vec![];
        while let Some(o) = outputs.next()? {
            let address = o.get::<_, Option<String>>(0)?;
            let to = address.as_ref().and_then(|a| Address::decode(&params, a));
            let (pool, receiver) = match o.get(1)? {
                0 => (
                    "transparent",
                    to.and_then(|a| a.to_transparent_address())
                        .map(Address::from),
                ),
                2 => (
                    "sapling",
                    to.and_then(|a| a.to_sapling_address()).map(Address::from),
                ),
                pool @ (3 | 4) => (
                    if pool == 3 { "orchard" } else { "ironwood" },
                    to.and_then(|a| match a {
                        Address::Unified(ua) => ua.orchard().copied(),
                        _ => None,
                    })
                    .and_then(|a| UnifiedAddress::from_receivers(Some(a), None, None, None, None))
                    .map(Address::from),
                ),
                _ => return Err(Unavailable),
            };
            // A Unified Address can have a receiver of this wallet next to
            // one of someone else, so ask about the one that is paid.
            let own = match (&address, receiver) {
                (None, _) => true,
                (_, Some(receiver)) => {
                    let owner = db.find_account_for_address(&params, &receiver);
                    owner.map_err(|_| Unavailable)? == Some(account)
                }
                _ => return Err(Unavailable),
            };
            // F6 alone is the absence of a memo (ZIP 302).
            let memo = o.get::<_, Option<Vec<u8>>>(3)?.filter(|m| m != &[0xf6]);
            payments.push(json!({
                "address":address,
                "pool":pool,
                "amount":o.get::<_,u64>(2)?,
                "memo":memo.map(hex::encode),
                "own":own,
            }));
        }
        sends.push(json!({
            "txid":TxId::from_bytes(r.get(1)?).to_string(),
            "accepted":r.get::<_,bool>(2)?,
            "fee":r.get::<_,u64>(3)?,
            "expiry":r.get::<_,u32>(4)?,
            "created":r.get::<_,u32>(5)?,
            "source":source,
            "nullifiers":nullifiers,
            "outpoints":outpoints,
            "payments":payments,
        }));
    }
    Ok(sends)
}

impl Wallet {
    pub(super) fn sends(&self, account: Option<AccountUuid>) -> ResultOf<Value> {
        let sends = account
            .map(|id| sends(&self.conn, id, self.params))
            .transpose()?;
        Ok(json!({"sends":sends.unwrap_or_default()}))
    }

    /// The memos of one mined transaction of the wallet, read with the
    /// account's viewing key. Scanning compact blocks leaves the bytes of a
    /// received transaction unknown; a caller that fetched them passes them in
    /// `transaction`, and the wallet keeps them, so that they are fetched once.
    ///
    /// A node learns which transaction it is asked for. The key opens what is
    /// sent to the wallet in a shielded pool, and what the wallet itself sent.
    /// So the memos of a transaction that does no more than pay transparent
    /// addresses of the wallet are known to be none.
    pub(super) fn memos(&mut self, req: &Value) -> ResultOf<Value> {
        use rusqlite::OptionalExtension;
        let account = self.account_at(accounts::index(req)?)?;
        let txid = TxId::from_hex(string(req, "txid")?).map_err(|_| Unavailable)?;
        let height = req["height"]
            .as_u64()
            .and_then(|h| u32::try_from(h).ok())
            .ok_or(Unavailable)?;
        let found = self
            .conn
            .query_row(
                "SELECT v.raw IS NOT NULL, EXISTS (
                     SELECT 1 FROM v_received_outputs o
                     WHERE o.transaction_id=t.id_tx AND o.account_id=a.id AND o.pool<>0
                 ) OR EXISTS (
                     SELECT 1 FROM v_received_output_spends s
                     WHERE s.transaction_id=t.id_tx AND s.account_id=a.id
                 )
                 FROM v_transactions v
                 JOIN transactions t ON t.txid=v.txid
                 JOIN accounts a ON a.uuid=v.account_uuid
                 WHERE v.txid=? AND v.mined_height=? AND v.account_uuid=?",
                (txid.as_ref(), height, account.expose_uuid()),
                |r| Ok((r.get::<_, bool>(0)?, r.get::<_, bool>(1)?)),
            )
            .optional()?;
        if let Some((_, false)) = found {
            return Ok(json!({"mined":true,"known":true,"memos":[]}));
        }
        let available = found.map(|(available, _)| available);
        let height = BlockHeight::from(height);
        let tx = match (available, req.get("transaction")) {
            (Some(true), _) => self.db().get_transaction(txid)?,
            (Some(false), Some(raw)) => {
                let raw = raw.as_str().and_then(|raw| hex::decode(raw).ok());
                Some(read_mined(&self.params, &raw.ok_or(Unavailable)?, height)?)
            }
            _ => return Ok(json!({"mined": available.is_some(),"known":false,"memos":[]})),
        };
        let tx = tx.filter(|tx| tx.txid() == txid).ok_or(Unavailable)?;
        // Any write would void the receipt of a first send that is under way.
        // The memos are read all the same, and the bytes kept another time.
        if available == Some(false) && self.delivery.is_none() {
            let params = self.params;
            zcash_client_backend::data_api::wallet::decrypt_and_store_transaction(
                &params,
                &mut self.db(),
                &tx,
                Some(height),
            )?;
        }
        let key = self.db().get_account(account)?.ok_or(Unavailable)?;
        let keys = HashMap::from([(account, key.ufvk().ok_or(Unavailable)?.clone())]);
        let decrypted =
            zcash_client_backend::decrypt_transaction(&self.params, Some(height), None, &tx, &keys);
        let memos = decrypted
            .sapling_outputs()
            .iter()
            .map(|o| o.memo())
            .chain(
                decrypted
                    .orchard_outputs()
                    .iter()
                    .chain(decrypted.ironwood_outputs())
                    .map(|o| o.memo()),
            )
            .map(|memo| hex::encode(memo.as_slice()))
            .collect::<Vec<_>>();
        Ok(json!({"mined":true,"known":true,"memos":memos}))
    }

    /// A page of the history. Its `hash` is that of the last scanned block when
    /// the first page was read: pages from before and after a scan or a rewind
    /// do not fit together.
    pub(super) fn history_page(&mut self, req: &Value) -> ResultOf<Value> {
        let id = self.account_at(accounts::index(req)?)?;
        if string(req, "hash")? != self.info()?["hash"] {
            return Err(Unavailable);
        }
        let offset = req["offset"]
            .as_u64()
            .and_then(|v| u32::try_from(v).ok())
            .ok_or(Unavailable)?;
        let entries = history(&self.conn, id, PAGE_SIZE, offset)?;
        Ok(json!({"entries":entries, "more": entries.len() == PAGE_SIZE as usize}))
    }

    pub(super) fn view(&mut self, account: Option<AccountUuid>) -> ResultOf<Value> {
        let mut data = self.info()?;
        let Some(id) = account else {
            return Ok(data);
        };
        data["inputs"] = inputs(&self.conn, id)?;
        data["outputs"] = json!([]);
        data["spendable_ironwood"] = json!(0);
        if !data["scanned"].is_null() {
            let target = height(&data["scanned"])? + 1;
            data["outputs"] = json!(transparent(&self.conn, id, self.params, target)?);
            data["spendable_ironwood"] = self.balances(id)?["ironwood"]["spendable"].take();
        }
        Ok(data)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zcash_client_backend::data_api::testing::{
        orchard::OrchardPoolTester, pool::ShieldedPoolTester, AddressType, IronwoodFvk, TestBuilder,
    };
    use zcash_client_sqlite::testing::{db::TestDbFactory, BlockCache};
    use zcash_primitives::block::BlockHash;
    use zcash_protocol::value::Zatoshis;

    #[test]
    fn mined_notes_are_account_scoped_and_have_no_spend_material() {
        let network = TestBuilder::<(), ()>::DEFAULT_NETWORK
            .activating_through(NetworkUpgrade::Nu6_3, 100_000u32.into())
            .unwrap();
        let mut sim = TestBuilder::new()
            .with_network(network)
            .with_data_store_factory(TestDbFactory::file_backed())
            .with_block_cache(BlockCache::new())
            .with_account_from_sapling_activation(BlockHash([0; 32]))
            .build();
        let account = sim.test_account().unwrap().id();
        sim.generate_and_scan_empty_blocks(1);
        let key = IronwoodFvk(OrchardPoolTester::test_account_fvk(&sim));
        let (funding, _, nf) = sim.generate_next_block(
            &key,
            AddressType::DefaultExternal,
            Zatoshis::const_from_u64(500_000),
        );
        sim.scan_cached_blocks(funding, 1);
        let conn = sim.wallet().conn();
        let notes = inputs(conn, account).unwrap();
        let note = &notes["ironwood"]["notes"][0];
        assert_eq!(note["height"], u32::from(funding));
        assert_eq!(note["value"], 500_000);
        assert_eq!(note["commitment_position"], 0);
        assert!(note["nullifier"] == hex::encode(nf.to_bytes()));
        for field in ["rseed", "rho", "witness", "memo", "recipient"] {
            assert!(note.get(field).is_none());
        }
        let other = inputs(conn, AccountUuid::from_uuid(Uuid::nil())).unwrap();
        assert_eq!(other["ironwood"]["notes"], json!([]));
        let spendable = |conn: &Connection| {
            let db = WalletDb::from_connection(
                conn,
                WalletNetwork::regtest(100_000),
                SystemClock,
                rand_core::UnwrapErr(rand::rngs::SysRng),
            );
            let summary = db.get_wallet_snapshot(confirmations()).unwrap().unwrap();
            summary.account_balances()[&account]
                .ironwood_balance()
                .spendable_value()
                .into_u64()
        };
        assert_eq!(spendable(conn), 0, "one confirmation");
        sim.generate_and_scan_empty_blocks(2);
        assert_eq!(spendable(sim.wallet().conn()), 0, "three confirmations");
        sim.generate_and_scan_empty_blocks(1);
        assert_eq!(
            spendable(sim.wallet().conn()),
            500_000,
            "four confirmations"
        );
    }

    #[test]
    fn history_pages_have_stable_order_and_follow_a_rewind() {
        let mut sim = TestBuilder::new()
            .with_data_store_factory(TestDbFactory::file_backed())
            .with_block_cache(BlockCache::new())
            .with_account_from_sapling_activation(BlockHash([0; 32]))
            .build();
        let account = sim.test_account().unwrap().id();
        let key =
            zcash_client_backend::data_api::testing::sapling::SaplingPoolTester::test_account_fvk(
                &sim,
            );
        let (first, _, _) = sim.generate_next_block(
            &key,
            AddressType::DefaultExternal,
            Zatoshis::const_from_u64(410_000),
        );
        sim.generate_next_block(
            &key,
            AddressType::DefaultExternal,
            Zatoshis::const_from_u64(500_000),
        );
        sim.scan_cached_blocks(first, 2);
        let conn = sim.wallet().conn();
        let newest = history(conn, account, 1, 0).unwrap();
        assert_eq!(newest.len(), 1);
        assert_eq!(newest[0]["received"], 500_000);
        assert_eq!(newest[0]["pools"], json!(["sapling"]));
        assert_eq!(newest[0]["zip318_kind"], 0);
        assert!(newest[0].get("raw").is_none() && newest[0].get("memo").is_none());
        assert_eq!(
            history(conn, account, 1, 1).unwrap()[0]["received"],
            410_000
        );
        assert!(history(conn, account, 1, 2).unwrap().is_empty());
        assert!(history(conn, AccountUuid::from_uuid(Uuid::nil()), 1, 0)
            .unwrap()
            .is_empty());
        sim.wallet_mut().truncate_to_height(first).unwrap();
        let after = history(sim.wallet().conn(), account, 2, 0).unwrap();
        assert_eq!(after.len(), 1);
        assert_eq!(after[0]["received"], 410_000);
    }
}
