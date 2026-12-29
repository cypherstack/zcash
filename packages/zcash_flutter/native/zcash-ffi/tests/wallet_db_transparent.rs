//! Moves of transparent coins through the exported function, on made-up
//! blocks. No transport or real keys.
#![cfg(feature = "ironwood-tx-build")]

use base64::{engine::general_purpose::STANDARD, Engine};
use prost::Message;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::ffi::{CStr, CString};
use zcash_client_backend::proto::compact_formats::{CompactBlock, CompactTx, CompactTxIn, TxOut};
use zcash_ffi::wallet_db::access;
use zcash_keys::keys::{
    transparent::IncomingViewingKey, UnifiedFullViewingKey, UnifiedSpendingKey,
};
use zcash_primitives::transaction::Transaction;
use zcash_protocol::{
    consensus::{BranchId, MainNetwork},
    TxId,
};
use zcash_transparent::{
    address::{Script, TransparentAddress},
    bundle::OutPoint,
};

const KEY: [u8; 32] = [12; 32];
/// The block before the birthday.
const PRIOR: u32 = 3_428_142;
const STRANGER: TransparentAddress = TransparentAddress::PublicKeyHash([10; 20]);

fn viewing() -> UnifiedFullViewingKey {
    UnifiedSpendingKey::from_seed(&MainNetwork, &[42; 32], zip32::AccountId::ZERO)
        .unwrap()
        .to_unified_full_viewing_key()
}

fn own() -> TransparentAddress {
    let key = viewing().p2pkh().unwrap().derive_external_ivk().unwrap();
    key.default_address().0
}

fn transaction(tag: u8, spent: OutPoint, to: TransparentAddress, amounts: &[u64]) -> CompactTx {
    let output = |value: &u64| TxOut {
        value: *value,
        script_pub_key: Script::from(to.script()).0 .0,
    };
    CompactTx {
        index: 1,
        txid: vec![tag; 32],
        vin: vec![CompactTxIn {
            prevout_txid: spent.hash().to_vec(),
            prevout_index: spent.n(),
        }],
        vout: amounts.iter().map(output).collect(),
        ..Default::default()
    }
}

/// Scans the blocks `start` to `end`, counted from the birthday's as 1, of
/// the chain `fork`. The first of them holds `transactions`.
fn scan(handle: &Value, fork: u8, (start, end): (u8, u8), transactions: &[CompactTx]) {
    let hash = |n: u8| if n == 0 { [0; 32] } else { [n + fork; 32] };
    let blocks: Vec<String> = (start..=end)
        .map(|n| {
            let mut vtx = vec![CompactTx {
                txid: vec![100 + n + fork; 32],
                ..Default::default()
            }];
            if n == start {
                vtx.extend_from_slice(transactions);
            }
            STANDARD.encode(
                CompactBlock {
                    height: (PRIOR + u32::from(n)).into(),
                    hash: hash(n).to_vec(),
                    prev_hash: hash(n - 1).to_vec(),
                    chain_metadata: Some(Default::default()),
                    vtx,
                    ..Default::default()
                }
                .encode_to_vec(),
            )
        })
        .collect();
    let prior = json!({"height":PRIOR + u32::from(start) - 1,"hash":hex::encode(hash(start - 1))});
    let req = json!({"op":"scan","handle":handle,"prior":prior,"blocks":blocks});
    let end = PRIOR + u32::from(end);
    assert_eq!(access(&req, &KEY).unwrap()["scanned"], end);
}

/// A wallet that scanned five blocks, the first with `transactions`.
fn fixture(dir: &tempfile::TempDir, transactions: &[CompactTx]) -> Value {
    let ufvk = viewing().encode(&MainNetwork).unwrap();
    let fingerprint = hex::encode(Sha256::digest(format!(
        "zcash-account-fingerprint-v1\0mainnet\0{}\0{ufvk}",
        0
    )));
    let req = json!({"op":"create","path":dir.path().join("wallet.db"),"wallet":"fixture","network":"main","fingerprint":fingerprint});
    let handle = access(&req, &KEY).unwrap()["handle"].clone();
    let birthday = json!({"height":PRIOR,"hash":"00".repeat(32)});
    let req = json!({"op":"initialize","handle":handle,"ufvk":ufvk,"birthday":birthday});
    access(&req, &KEY).unwrap();
    scan(&handle, 0, (1, 5), transactions);
    handle
}

fn income() -> CompactTx {
    let spent = OutPoint::new([17; 32], 1);
    transaction(33, spent, own(), &[50_000, 75_000])
}

fn outpoint(tx: &CompactTx, index: u32) -> OutPoint {
    OutPoint::new(tx.txid[..].try_into().unwrap(), index)
}

fn name(coin: OutPoint) -> String {
    format!("{}:{}", TxId::from_bytes(*coin.hash()), coin.n())
}

/// Prepares a move of one coin of [`income`]. Returns the request that
/// hands it over.
fn shield(handle: &Value, index: u32) -> Value {
    let selected = name(outpoint(&income(), index));
    let mut prepare = json!({"op":"delivery","action":"preview","handle":handle,"tip":PRIOR + 5,"expiry":PRIOR + 46,"source":"transparent","outpoints":[selected],"payments":[],"send_all":false});
    let quote = delivery(&prepare);
    assert_eq!(quote["status"], "ok");
    assert_eq!(quote["input"], income().vout[index as usize].value);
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

fn status_of(handle: &Value, index: u32) -> Value {
    let view = access(&json!({"op":"view","handle":handle}), &KEY).unwrap();
    let coins = view["outputs"].as_array().unwrap();
    let mut found = coins.iter().filter(|c| c["output_index"] == index);
    found.next().unwrap()["status"].clone()
}

#[test]
fn local_refusal_survives_concurrent_refresh() {
    let dir = tempfile::tempdir().unwrap();
    let handle = fixture(&dir, &[income()]);
    let mut request = shield(&handle, 0);
    let txid = request["txid"].clone();
    assert_eq!(status_of(&handle, 0), "spendable");
    let reply = delivery(&request);
    assert_eq!(reply["status"], "ok");
    assert_eq!(status_of(&handle, 0), "held");
    assert_eq!(status_of(&handle, 1), "spendable");
    let sends = || access(&json!({"op":"sends","handle":handle}), &KEY).unwrap()["sends"].clone();
    assert_eq!(
        sends(),
        json!([{
            "txid":txid,"accepted":false,"source":"transparent","fee":15_000,
            "expiry":PRIOR + 46,"created":PRIOR + 5,"nullifiers":[],
            "outpoints":[name(outpoint(&income(), 0))],
            "payments":[{"address":null,"pool":"ironwood","amount":35_000,"memo":null,"own":true}],
        }])
    );
    let refresh = json!({"op":"write","handle":handle,"revision":0,"value":{}});
    let raced = access(&refresh, &KEY);
    let refused = delivery(&json!({"op":"delivery","action":"refused","handle":handle,
        "txid":txid,"attempt":reply["attempt"]}));
    assert_eq!(refused["status"], "ok");
    assert!(raced.is_err());
    assert_eq!(status_of(&handle, 0), "spendable");
    assert_eq!(sends(), json!([]));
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
    let handle = fixture(&dir, &[income()]);
    let mut begin = shield(&handle, 0);
    let txid = begin["txid"].clone();
    let first = unanswered(&begin);
    let bytes = hex::decode(first.as_str().unwrap()).unwrap();
    let tx = Transaction::read(bytes.as_slice(), BranchId::Nu6_3).unwrap();
    let inputs = tx.transparent_bundle().unwrap().vin();
    assert_eq!(inputs.len(), 1);
    assert!(inputs[0].prevout() == &outpoint(&income(), 0));
    begin["retry"] = json!(true);
    assert!(unanswered(&begin) == first);

    // A separate move of the other coin is pending when the first one
    // becomes ineligible. Its original bytes must still be available.
    let other_move = (!rewind).then(|| {
        let mut next = shield(&handle, 1);
        let raw = unanswered(&next);
        next["retry"] = json!(true);
        (next, raw)
    });
    if rewind {
        access(&json!({"op":"rewind","height":null,"handle":handle}), &KEY).unwrap();
        // A replacement fork of exactly the same height, without the income.
        scan(&handle, 7, (1, 5), &[]);
    } else {
        let other = transaction(34, outpoint(&income(), 0), STRANGER, &[40_000]);
        scan(&handle, 0, (6, 6), &[other]);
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
    let other = viewing()
        .p2pkh()
        .unwrap()
        .derive_internal_ivk()
        .unwrap()
        .default_address()
        .0;
    let deposits: Vec<_> = (0..26)
        .map(|i| {
            let spent = OutPoint::new([38; 32], i.into());
            let mut deposit = transaction(
                40 + i,
                spent,
                if i == 1 { other } else { own() },
                &[50_000, 50_000],
            );
            deposit.index = 1 + u64::from(i);
            deposit
        })
        .collect();
    let handle = fixture(&dir, &deposits);
    let mut coins: Vec<_> = deposits
        .iter()
        .flat_map(|tx| [0, 1].map(|index| name(outpoint(tx, index))))
        .collect();
    coins.swap(0, 3);
    let mut req = json!({"op":"delivery","action":"preview","handle":handle,
        "tip":PRIOR + 5,"expiry":PRIOR + 46,"source":"transparent","outpoints":&coins[..51],"payments":[],"send_all":false});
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
        .map(|input| name(input.prevout().clone()))
        .eq(coins.into_iter().take(50)));
    access(&json!({"op":"close","handle":handle}), &KEY).unwrap();
}
