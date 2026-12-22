//! Mined facts used for spend review and reconciliation. A locally created
//! send is a hold until mined. Treating its inputs as mined spends here
//! would both drop that hold and charge the transaction twice.
use super::*;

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

fn transparent(
    conn: &Connection,
    account: AccountUuid,
    params: WalletNetwork,
) -> ResultOf<Vec<Value>> {
    let mut query = conn.prepare(
        "SELECT o.address, t.txid, o.output_index, o.script, o.value_zat, b.height,
                b.hash, b.time, t.fee, t.tx_index
         FROM transparent_received_outputs o
         JOIN accounts a ON a.id=o.account_id
         JOIN transactions t ON t.id_tx=o.transaction_id
         JOIN blocks b ON b.height=t.mined_height
         WHERE a.uuid=? AND o.coin_kind=0
           AND NOT EXISTS (
              SELECT 1 FROM transparent_received_output_spends s
              JOIN transactions st ON st.id_tx=s.transaction_id
              JOIN blocks sb ON sb.height=st.mined_height
              WHERE s.transparent_received_output_id=o.id)
         ORDER BY b.height, t.txid, o.output_index",
    )?;
    let db = WalletDb::from_connection(
        conn,
        params,
        SystemClock,
        rand_core::UnwrapErr(rand::rngs::SysRng),
    );
    let mut rows = query.query([account.expose_uuid()])?;
    let mut outputs = vec![];
    while let Some(r) = rows.next()? {
        let txid = r.get::<_, [u8; 32]>(1)?;
        // Address-history data can arrive without a transaction index.
        // The full authenticated transaction is required in that case.
        let coinbase = match r.get::<_, Option<u32>>(9)? {
            Some(index) => index == 0,
            None => zcash_primitives::transaction::coinbase::is_coinbase(
                &*db.get_transaction(zcash_protocol::TxId::from_bytes(txid))?
                    .ok_or(Unavailable)?,
            ),
        };
        outputs.push(json!({
            "address":r.get::<_,String>(0)?,
            "protocol_txid":hex::encode(txid),
            "output_index":r.get::<_,u32>(2)?,
            "script_hex":hex::encode(r.get::<_,Vec<u8>>(3)?),
            "value_zatoshis":r.get::<_,u64>(4)?,
            "mined_height":r.get::<_,u32>(5)?,
            "block_hash":hex::encode(r.get::<_,[u8;32]>(6)?),
            "block_time":r.get::<_,u32>(7)?,
            "creation_fee_zatoshis":r.get::<_,Option<u64>>(8)?,
            "is_coinbase":coinbase,
            "spend_state":"unspent",
        }));
    }
    Ok(outputs)
}

/// The payments and Sapling moves of the account that were handed over for
/// broadcast, mined ones included, oldest first. The transaction, its notes
/// and its recipients are librustzcash's; the delivery table adds that the
/// wallet submitted it and whether a node took it. A refused first send has no
/// transaction left. Steps of a migration and moves of transparent coins are
/// not payments and are left out.
fn sends(conn: &Connection, account: AccountUuid) -> ResultOf<Vec<Value>> {
    let mut query = conn.prepare(
        "SELECT t.id_tx, t.txid, d.status='accepted', t.fee, t.expiry_height,
                COALESCE(t.target_height, 1)-1
         FROM ext_wallet_delivery d JOIN transactions t ON t.txid=d.txid
         WHERE d.account=? AND d.migration IS NULL AND d.status<>'refused'
         ORDER BY t.id_tx",
    )?;
    let spent = |pool: &str, id: i64| -> ResultOf<Vec<String>> {
        let mut query = conn.prepare_cached(&format!(
            "SELECT n.nf FROM {pool}_received_note_spends s
             JOIN {pool}_received_notes n ON n.id=s.{pool}_received_note_id
             WHERE s.transaction_id=? ORDER BY n.id"
        ))?;
        let rows = query.query_map([id], |r| Ok(hex::encode(r.get::<_, [u8; 32]>(0)?)))?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    };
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
        let mut nullifiers = spent(source, id)?;
        if nullifiers.is_empty() {
            source = "sapling";
            nullifiers = spent(source, id)?;
        }
        if nullifiers.is_empty() {
            continue;
        }
        let mut outputs = paid.query((id, source == "sapling"))?;
        let mut payments = vec![];
        while let Some(o) = outputs.next()? {
            let pool = match o.get(1)? {
                0 => "transparent",
                2 => "sapling",
                3 => "orchard",
                4 => "ironwood",
                _ => return Err(Unavailable),
            };
            // F6 alone is the absence of a memo (ZIP 302).
            let memo = o.get::<_, Option<Vec<u8>>>(3)?.filter(|m| m != &[0xf6]);
            payments.push(json!({
                "address":o.get::<_,Option<String>>(0)?,
                "pool":pool,
                "amount":o.get::<_,u64>(2)?,
                "memo":memo.map(hex::encode),
            }));
        }
        sends.push(json!({
            "txid":zcash_protocol::TxId::from_bytes(r.get(1)?).to_string(),
            "accepted":r.get::<_,bool>(2)?,
            "fee":r.get::<_,u64>(3)?,
            "expiry":r.get::<_,u32>(4)?,
            "created":r.get::<_,u32>(5)?,
            "source":source,
            "nullifiers":nullifiers,
            "payments":payments,
        }));
    }
    Ok(sends)
}

impl Wallet {
    pub(super) fn sends(&self) -> ResultOf<Value> {
        let sends = self.account.map(|id| sends(&self.conn, id)).transpose()?;
        Ok(json!({"sends":sends.unwrap_or_default()}))
    }

    /// The memos of one mined transaction of the wallet, read with the
    /// account's viewing key. Scanning compact blocks leaves the bytes of a
    /// received transaction unknown; a caller that fetched them passes them in
    /// `transaction`, and the wallet keeps them, so that they are fetched once.
    pub(super) fn memos(&mut self, req: &Value) -> ResultOf<Value> {
        use rusqlite::OptionalExtension;
        let account = self.account.ok_or(Unavailable)?;
        let txid = zcash_protocol::TxId::from_hex(string(req, "txid")?).map_err(|_| Unavailable)?;
        let height = req["height"]
            .as_u64()
            .and_then(|h| u32::try_from(h).ok())
            .ok_or(Unavailable)?;
        let available = self
            .conn
            .query_row(
                "SELECT raw IS NOT NULL FROM v_transactions
             WHERE txid=? AND mined_height=? AND account_uuid=?",
                (txid.as_ref(), height, account.expose_uuid()),
                |r| r.get::<_, bool>(0),
            )
            .optional()?;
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
    pub(super) fn history_page(&self, req: &Value) -> ResultOf<Value> {
        let id = self.account.ok_or(Unavailable)?;
        let revision = self.read("projection")?["revision"].take();
        if req["revision"] != revision {
            return Err(Unavailable);
        }
        let offset = req["offset"]
            .as_u64()
            .and_then(|v| u32::try_from(v).ok())
            .ok_or(Unavailable)?;
        let entries = history(&self.conn, id, PAGE_SIZE, offset)?;
        Ok(json!({"entries":entries, "more": entries.len() == PAGE_SIZE as usize}))
    }

    pub(super) fn view(&mut self) -> ResultOf<Value> {
        let mut data = self.read("projection")?;
        if let Some(id) = self.account {
            data["outputs"] = json!(transparent(&self.conn, id, self.params)?);
            data["inputs"] = inputs(&self.conn, id)?;
            let mut info = self.info()?;
            for field in ["birthday", "scanned", "hash"] {
                data[field] = info[field].take();
            }
            if !data["scanned"].is_null() {
                data["spendable_ironwood"] = self.balances()?["ironwood"]["spendable"].take();
            }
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
    #[test]
    fn a_mined_spend_removes_only_its_own_outpoint() {
        use zcash_keys::keys::UnifiedAddressRequest;
        use zcash_transparent::bundle::OutPoint;
        let mut sim = TestBuilder::new()
            .with_data_store_factory(TestDbFactory::file_backed())
            .with_block_cache(BlockCache::new())
            .with_account_from_sapling_activation(BlockHash([0; 32]))
            .build();
        let account = sim.test_account().unwrap().id();
        let addr = *sim
            .wallet()
            .get_last_generated_address_matching(account, UnifiedAddressRequest::AllAvailableKeys)
            .unwrap()
            .unwrap()
            .transparent()
            .unwrap()
            .legacy()
            .unwrap();
        let value = Zatoshis::const_from_u64(50_000);
        let (first, _, txid) =
            sim.generate_next_block_transparent(&[], &[(addr, value), (addr, value)]);
        sim.generate_next_block_transparent(&[OutPoint::new(txid.into(), 0)], &[]);
        sim.scan_cached_blocks(first, 2);
        let coins = transparent(
            sim.wallet().conn(),
            account,
            WalletNetwork::regtest(100_000),
        )
        .unwrap();
        assert_eq!(coins.len(), 1);
        assert_eq!(coins[0]["output_index"], 1);
        assert_eq!(coins[0]["value_zatoshis"], 50_000);
        assert_eq!(coins[0]["is_coinbase"], false);
        assert!(coins[0].get("raw").is_none());
        sim.wallet_mut().truncate_to_height(first).unwrap();
        assert_eq!(
            transparent(
                sim.wallet().conn(),
                account,
                WalletNetwork::regtest(100_000)
            )
            .unwrap()
            .len(),
            2
        );
    }
}
