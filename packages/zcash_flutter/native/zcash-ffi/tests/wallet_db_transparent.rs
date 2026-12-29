//! Synthetic authenticated transaction observations. No transport or real keys.
#![cfg(feature = "ironwood-tx-build")]

use base64::{engine::general_purpose::STANDARD, Engine};
use prost::Message;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::ffi::{CStr, CString};
use zcash_client_backend::proto::compact_formats::CompactBlock;
use zcash_ffi::wallet_db::access;
use zcash_keys::keys::{transparent::IncomingViewingKey, UnifiedSpendingKey};
use zcash_primitives::transaction::{Transaction, TransactionData, TxVersion};
use zcash_protocol::{
    consensus::{BlockHeight, BranchId, MainNetwork},
    value::Zatoshis,
};
use zcash_transparent::{
    address::{Script, TransparentAddress},
    bundle::{Authorized, Bundle, OutPoint, TxIn, TxOut},
};

fn transaction(prevout: OutPoint, recipient: TransparentAddress, amounts: [u64; 2]) -> Transaction {
    transaction_to(prevout, [recipient; 2], amounts)
}

fn transaction_to(
    prevout: OutPoint,
    recipients: [TransparentAddress; 2],
    amounts: [u64; 2],
) -> Transaction {
    let bundle = Bundle::from_legacy_parts(
        vec![TxIn::from_parts(prevout, Script::default(), u32::MAX)],
        amounts
            .into_iter()
            .zip(recipients)
            .map(|(v, recipient)| {
                TxOut::new(Zatoshis::const_from_u64(v), recipient.script().into())
            })
            .collect(),
        Authorized,
    );
    TransactionData::<zcash_primitives::transaction::Authorized>::from_parts(
        TxVersion::V5,
        BranchId::Nu6_3,
        0,
        BlockHeight::from_u32(3_428_180),
        Some(bundle),
        None,
        None,
        None,
    )
    .unwrap()
    .freeze()
    .unwrap()
}

fn wire(tx: &Transaction) -> String {
    let mut bytes = vec![];
    tx.write(&mut bytes).unwrap();
    hex::encode(bytes)
}

fn observation(height: u32, tx: &Transaction) -> Value {
    let tag = u8::try_from(height - 3_428_142).unwrap();
    json!({"height":height,"hex":wire(tx),"txid":tx.txid().to_string(),"block_hash":hex::encode([tag;32])})
}

const KEY: [u8; 32] = [12; 32];

fn scan(handle: &Value, prior: &Value, fork: u8) {
    let blocks: Vec<String> = (1..=5)
        .map(|n: u8| {
            STANDARD.encode(
                CompactBlock {
                    height: 3_428_142 + u64::from(n),
                    hash: vec![n + fork; 32],
                    prev_hash: vec![if n == 1 { 0 } else { n - 1 + fork }; 32],
                    chain_metadata: Some(Default::default()),
                    ..Default::default()
                }
                .encode_to_vec(),
            )
        })
        .collect();
    access(
        &json!({"op":"scan","handle":handle,"prior":prior,"blocks":blocks}),
        &KEY,
    )
    .unwrap();
}

fn fixture(dir: &tempfile::TempDir) -> (Value, Transaction, Transaction, Value) {
    let key = KEY;
    let viewing = UnifiedSpendingKey::from_seed(&MainNetwork, &[42; 32], zip32::AccountId::ZERO)
        .unwrap()
        .to_unified_full_viewing_key();
    let recipient = viewing
        .p2pkh()
        .unwrap()
        .derive_external_ivk()
        .unwrap()
        .default_address()
        .0;
    let ufvk = viewing.encode(&MainNetwork).unwrap();
    let fingerprint = hex::encode(Sha256::digest(format!(
        "zcash-account-fingerprint-v1\0mainnet\0{}\0{ufvk}",
        0
    )));
    let prior = json!({"height":3_428_142,"hash":"00".repeat(32)});
    let req = json!({"op":"create","path":dir.path().join("wallet.db"),"wallet":"fixture","network":"main","fingerprint":fingerprint});
    let handle = access(&req, &key).unwrap()["handle"].clone();
    access(
        &json!({"op":"initialize","handle":handle,"ufvk":ufvk,"birthday":prior}),
        &key,
    )
    .unwrap();
    scan(&handle, &prior, 0);
    let income = transaction(OutPoint::new([17; 32], 1), recipient, [50_000, 75_000]);
    let spend = transaction(
        OutPoint::new(*income.txid().as_ref(), 0),
        TransparentAddress::PublicKeyHash([10; 20]),
        [20_000, 20_000],
    );
    (handle, income, spend, prior)
}

#[test]
fn transparent_history_spends_only_the_observed_outpoint_at_a_shared_address() {
    let dir = tempfile::tempdir().unwrap();
    let key = KEY;
    let (handle, income, spend, _) = fixture(&dir);
    let first = observation(3_428_143, &income);
    let second = observation(3_428_144, &spend);
    let mut write = json!({"op":"write","kind":"projection","handle":handle,"revision":0,
        "value":{"cursor":{"next_height":3_428_148}},
        "transparent_transactions":[first,{"height":3_428_144,"hex":"00"}]});
    assert!(
        access(&write, &key).is_err(),
        "bad history advanced the checkpoint"
    );
    let balances = json!({"op":"balances","handle":handle});
    assert_eq!(access(&balances, &key).unwrap()["transparent"]["total"], 0);
    write["transparent_transactions"] = json!([first]);
    access(&write, &key).unwrap();
    assert_eq!(
        access(&balances, &key).unwrap()["transparent"]["total"],
        125_000
    );
    write["transparent_transactions"] = json!([second]);
    write["revision"] = json!(1);
    access(&write, &key).unwrap();
    assert_eq!(
        access(&balances, &key).unwrap()["transparent"]["total"],
        75_000
    );
    access(&json!({"op":"close","handle":handle}), &key).unwrap();
}

#[test]
fn transparent_history_recognizes_internal_index_fifteen_without_external_activity() {
    verify_gap(true, false);
}

#[test]
fn transparent_history_extends_each_gap_for_combined_and_reverse_order_deposits() {
    for internal in [false, true] {
        verify_gap(internal, true);
    }
}

fn verify_gap(internal: bool, extend: bool) {
    use zcash_keys::keys::transparent::NonHardenedChildIndex;
    let dir = tempfile::tempdir().unwrap();
    let (handle, _, _, _) = fixture(&dir);
    let viewing = UnifiedSpendingKey::from_seed(&MainNetwork, &[42; 32], zip32::AccountId::ZERO)
        .unwrap()
        .to_unified_full_viewing_key();
    let key = viewing.p2pkh().unwrap();
    let at = |index| {
        let child = NonHardenedChildIndex::from_index(index).unwrap();
        if internal {
            key.derive_internal_ivk().unwrap().derive_address(child)
        } else {
            key.derive_external_ivk().unwrap().derive_address(child)
        }
        .unwrap()
    };
    let first = transaction_to(
        OutPoint::new([22; 32], 0),
        [at(15), at(if extend { 35 } else { 15 })],
        [50_000, 75_000],
    );
    let later = transaction(OutPoint::new([23; 32], 0), at(55), [50_000, 75_000]);
    let mut history = vec![observation(3_428_143, &first)];
    if extend {
        history.insert(0, observation(3_428_144, &later));
    }
    let req = json!({"op":"write","kind":"projection","handle":handle,"revision":0,
        "value":{"cursor":{"next_height":3_428_148}},
        "transparent_transactions":history});
    access(&req, &KEY).unwrap();
    let balance = access(&json!({"op":"balances","handle":handle}), &KEY).unwrap();
    assert_eq!(
        balance["transparent"]["total"],
        if extend { 250_000 } else { 125_000 }
    );
    let funding = if extend { later } else { first };
    let handed = delivery(&shield(&handle, &funding, 0));
    assert_eq!(handed["status"], "ok");
    access(&json!({"op":"close","handle":handle}), &KEY).unwrap();
}

fn shield(handle: &Value, income: &Transaction, index: u32) -> Value {
    let selected = format!("{}:{index}", income.txid());
    let mut prepare = json!({"op":"delivery","action":"preview","handle":handle,"tip":3_428_147,"expiry":3_428_188,"source":"transparent","outpoints":[selected],"excluded":[selected],"payments":[],"send_all":false});
    assert_ne!(delivery(&prepare)["status"], "ok");
    prepare["excluded"] = json!([]);
    let quote = delivery(&prepare);
    assert_eq!(quote["status"], "ok");
    assert_eq!(
        quote["input"],
        income.transparent_bundle().unwrap().vout()[index as usize]
            .value()
            .into_u64()
    );
    assert_eq!(quote["fee"], 15_000);
    assert_eq!(quote["change"], 0);
    prepare["action"] = json!("prepare");
    prepare["seed"] = json!(hex::encode([42; 32]));
    let signed = delivery(&prepare);
    assert_eq!(signed["status"], "ok");
    assert!(signed["outpoints"] == prepare["outpoints"]);
    json!({"op":"delivery","action":"begin","handle":handle,"txid":signed["txid"],"token":signed["token"],"retry":false,"migration":false})
}

fn delivery(req: &Value) -> Value {
    let request = CString::new(req.to_string()).unwrap();
    unsafe {
        let ptr = zcash_ffi::zcash_ffi_wallet_db(request.as_ptr(), KEY.as_ptr());
        assert!(!ptr.is_null());
        let value = serde_json::from_slice(CStr::from_ptr(ptr).to_bytes()).unwrap();
        zcash_ffi::zcash_ffi_free_string(ptr);
        value
    }
}

#[test]
fn local_refusal_survives_concurrent_refresh() {
    let dir = tempfile::tempdir().unwrap();
    let (handle, income, _, _) = fixture(&dir);
    let mut refresh = json!({"op":"write","kind":"projection","handle":handle,"revision":0,
        "value":{"cursor":{"next_height":3_428_148}},
        "transparent_transactions":[observation(3_428_143, &income)]});
    access(&refresh, &KEY).unwrap();
    let mut request = shield(&handle, &income, 0);
    let txid = request["txid"].clone();
    let reply = delivery(&request);
    assert_eq!(reply["status"], "ok");
    // The application keeps its own record of a move of transparent coins.
    let sends = access(&json!({"op":"sends","handle":handle}), &KEY).unwrap();
    assert_eq!(sends, json!({"sends":[]}));
    refresh["revision"] = json!(1);
    refresh["transparent_transactions"] = json!([]);
    let raced = access(&refresh, &KEY);
    let refused = delivery(&json!({"op":"delivery","action":"refused","handle":handle,
        "txid":txid,"attempt":reply["attempt"]}));
    assert_eq!(refused["status"], "ok");
    assert!(raced.is_err());
    access(&refresh, &KEY).unwrap();
    request["retry"] = json!(true);
    assert!(delivery(&request).get("hex").is_none());
    access(&json!({"op":"close","handle":handle}), &KEY).unwrap();
}

#[test]
fn retry_rejects_confirmed_competing_spend() {
    retry_on_changed_fork(false);
}

#[test]
fn retry_rejects_rewound_funding() {
    retry_on_changed_fork(true);
}

fn unanswered(begin: &Value) -> Value {
    let reply = delivery(begin);
    assert_eq!(reply["status"], "ok");
    assert_eq!(reply["initial"], begin["retry"] == false);
    assert!(reply["hex"].is_string());
    assert_eq!(
        delivery(
            &json!({"op":"delivery","action":"unknown","handle":begin["handle"],
            "txid":begin["txid"],"attempt":reply["attempt"]})
        )["status"],
        "ok"
    );
    reply["hex"].clone()
}

fn retry_on_changed_fork(rewind: bool) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, income, _, prior) = fixture(&dir);
    let mut write = json!({"op":"write","kind":"projection","handle":handle,"revision":0,
        "value":{"cursor":{"next_height":3_428_148}},
        "transparent_transactions":[observation(3_428_143, &income)]});
    access(&write, &KEY).unwrap();
    let mut begin = shield(&handle, &income, 0);
    let txid = begin["txid"].clone();
    let first = unanswered(&begin);
    let bytes = hex::decode(first.as_str().unwrap()).unwrap();
    let tx = Transaction::read(bytes.as_slice(), BranchId::Nu6_3).unwrap();
    let inputs = tx.transparent_bundle().unwrap().vin();
    assert_eq!(inputs.len(), 1);
    assert!(inputs[0].prevout() == &OutPoint::new(*income.txid().as_ref(), 0));
    begin["retry"] = json!(true);
    assert!(unanswered(&begin) == first);

    // A separate move of the other coin is pending when the first one
    // becomes ineligible. Its original bytes must still be available.
    let other_move = (!rewind).then(|| {
        let mut next = shield(&handle, &income, 1);
        let raw = unanswered(&next);
        next["retry"] = json!(true);
        (next, raw)
    });
    if rewind {
        access(
            &json!({"op":"rewind","height":null,"handle":handle,"revision":1,"value":null}),
            &KEY,
        )
        .unwrap();
        // Scan a replacement fork to exactly the same height, omitting the income.
        scan(&handle, &prior, 7);
    } else {
        let other = transaction(
            OutPoint::new(*income.txid().as_ref(), 0),
            TransparentAddress::PublicKeyHash([11; 20]),
            [10_000, 30_000],
        );
        write["revision"] = json!(1);
        write["transparent_transactions"] = json!([observation(3_428_144, &other)]);
        access(&write, &KEY).unwrap();
    }
    // A missing transaction is still an error, even on a live handle.
    let mut missing = begin.clone();
    missing["txid"] = json!("00".repeat(32));
    assert_eq!(delivery(&missing)["category"], "wallet_unavailable");

    let blocked = delivery(&begin);
    assert_eq!(blocked["status"], "ok");
    assert_eq!(blocked["replay_ineligible"], true);
    assert!(blocked.get("hex").is_none() && blocked.get("attempt").is_none());
    // No RPC can be made and failure to retry never releases an earlier hold.
    let status = delivery(&json!({"op":"delivery","action":"status","handle":handle,"txid":txid}));
    assert_eq!(status["status"], "ok");
    assert_eq!(status["delivery_status"], "unknown");
    if let Some((next, raw)) = other_move {
        assert!(unanswered(&next) == raw);
    }
    access(&json!({"op":"close","handle":handle}), &KEY).unwrap();
    assert_eq!(delivery(&begin)["category"], "wallet_unavailable");
}

#[test]
fn exact_transparent_selection_accepts_fifty_coins_and_rejects_fifty_one() {
    let dir = tempfile::tempdir().unwrap();
    let (handle, income, _, _) = fixture(&dir);
    let recipient = income.transparent_bundle().unwrap().vout()[0]
        .recipient_address()
        .unwrap();
    let other = UnifiedSpendingKey::from_seed(&MainNetwork, &[42; 32], zip32::AccountId::ZERO)
        .unwrap()
        .to_unified_full_viewing_key()
        .p2pkh()
        .unwrap()
        .derive_internal_ivk()
        .unwrap()
        .default_address()
        .0;
    let mut history = vec![];
    let mut coins = vec![];
    for i in 0..26 {
        let coin = transaction(
            OutPoint::new([38; 32], i),
            if i == 1 { other } else { recipient },
            [50_000, 50_000],
        );
        history.push(observation(3_428_143, &coin));
        for index in [0, 1] {
            coins.push(format!("{}:{index}", coin.txid()));
        }
    }
    access(
        &json!({"op":"write","kind":"projection","handle":handle,"revision":0,
        "value":{"cursor":{"next_height":3_428_148}},
        "transparent_transactions":history}),
        &KEY,
    )
    .unwrap();
    coins.swap(0, 3);
    let mut req = json!({"op":"delivery","action":"preview","handle":handle,
        "tip":3_428_147,"expiry":3_428_188,"source":"transparent","outpoints":&coins[..51],"payments":[],"send_all":false});
    assert_ne!(delivery(&req)["status"], "ok");
    req["outpoints"] = json!(&coins[..50]);
    let quote = delivery(&req);
    assert_eq!(quote["input"], 2_500_000);
    assert_eq!(quote["fee"], 260_000);
    assert!(quote["outpoints"] == req["outpoints"]);
    req["outpoints"][0] = json!(coins[1]);
    assert_ne!(delivery(&req)["status"], "ok");

    // Repeated receivers from both scopes, deliberately out of scan order.
    req["outpoints"] = quote["outpoints"].clone();
    req["action"] = json!("prepare");
    req["seed"] = json!(hex::encode([42; 32]));
    let signed = delivery(&req);
    assert_eq!(signed["status"], "ok");
    let begin = json!({"op":"delivery","action":"begin","handle":handle,
        "txid":signed["txid"],"token":signed["token"],"retry":false,"migration":false});
    let bytes = hex::decode(unanswered(&begin).as_str().unwrap()).unwrap();
    let tx = Transaction::read(bytes.as_slice(), BranchId::Nu6_3).unwrap();
    let inputs = tx.transparent_bundle().unwrap().vin();
    assert!(inputs
        .iter()
        .map(|input| format!(
            "{}:{}",
            zcash_protocol::TxId::from_bytes(*input.prevout().hash()),
            input.prevout().n()
        ))
        .eq(coins.into_iter().take(50)));
    access(&json!({"op":"close","handle":handle}), &KEY).unwrap();
}
