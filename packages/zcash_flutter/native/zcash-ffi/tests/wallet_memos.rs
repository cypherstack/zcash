//! The memos of a received transaction that the wallet knows from a compact
//! block alone, once the caller has fetched the whole transaction.
use base64::{engine::general_purpose::STANDARD, Engine};
use prost::Message;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    convert::Infallible,
    ffi::{CStr, CString},
};
use zcash_client_backend::data_api::{chain::BlockSource, testing::TestBuilder};
use zcash_client_backend::proto::compact_formats::CompactTx;
use zcash_client_sqlite::testing::{db::TestDbFactory, BlockCache};
use zcash_ffi::wallet_db::access;
use zcash_keys::keys::{UnifiedAddressRequest, UnifiedSpendingKey};
use zcash_primitives::transaction::Transaction;
use zcash_protocol::consensus::{BranchId, NetworkUpgrade, TestNetwork};

const KEY: [u8; 32] = [31; 32];
/// An Ironwood payment of 58000 zatoshis to the account of [seed].
const TX_HEX: &str = include_str!("fixtures/ironwood_memo_tx.hex");
const MEMO: &[u8] = b"a note for you";

/// The seed of bytes 0 to 63.
fn seed() -> Vec<u8> {
    (0..64).collect()
}

/// A wallet that scanned the block of the payment, and the request for its memos.
fn scanned(dir: &tempfile::TempDir) -> (Value, Value) {
    let network = TestBuilder::<(), ()>::DEFAULT_NETWORK
        .activating_through(NetworkUpgrade::Nu6_3, 100_000u32.into())
        .unwrap();
    let raw = hex::decode(TX_HEX.trim()).unwrap();
    let tx = Transaction::read(raw.as_slice(), BranchId::Nu6_3).unwrap();
    let mut sim = TestBuilder::new()
        .with_network(network)
        .with_data_store_factory(TestDbFactory::file_backed())
        .with_block_cache(BlockCache::new())
        .build();
    let (height, _) = sim.generate_next_block_from_tx(1, &tx);
    let height = u32::from(height);
    // Confirmations, so that the note can be spent.
    for _ in 0..4 {
        sim.generate_empty_block();
    }
    let mut blocks = vec![];
    sim.cache()
        .with_blocks::<_, Infallible>(None, None, |mut block| {
            // The builder leaves the coinbase transaction out.
            if block.vtx.iter().all(|tx| tx.index != 0) {
                let txid = block.hash.clone();
                block.vtx.insert(
                    0,
                    CompactTx {
                        txid,
                        ..Default::default()
                    },
                );
            }
            blocks.push(STANDARD.encode(block.encode_to_vec()));
            Ok(())
        })
        .unwrap();

    let ufvk = UnifiedSpendingKey::from_seed(&network, &seed(), zip32::AccountId::ZERO)
        .unwrap()
        .to_unified_full_viewing_key()
        .encode(&TestNetwork)
        .unwrap();
    let fingerprint = hex::encode(Sha256::digest(format!(
        "zcash-account-fingerprint-v1\0regtest\0{}\0{ufvk}",
        0
    )));
    let open = json!({"op":"create","path":dir.path().join("wallet.db"),"wallet":"memos",
        "network":"regtest","regtest_nu63_activation_height":100_000,"fingerprint":fingerprint});
    let handle = access(&open, &KEY).unwrap()["handle"].clone();
    let prior = json!({"height":height-1,"hash":"00".repeat(32)});
    let start = json!({"op":"initialize","handle":handle,"ufvk":ufvk,"birthday":prior});
    access(&start, &KEY).unwrap();
    let scan = json!({"op":"scan","handle":handle,"prior":prior,"blocks":blocks});
    assert_eq!(access(&scan, &KEY).unwrap()["scanned"], height + 4);
    let memos = json!({"op":"memos","handle":handle,"txid":tx.txid().to_string(),"height":height});
    (open, memos)
}

/// A request through the exported function, whose reply says how it went.
fn call(req: &Value) -> Value {
    let request = CString::new(req.to_string()).unwrap();
    unsafe {
        let ptr = zcash_ffi::zcash_ffi_wallet_db(request.as_ptr(), KEY.as_ptr());
        assert!(!ptr.is_null());
        let reply = serde_json::from_slice(CStr::from_ptr(ptr).to_bytes()).unwrap();
        zcash_ffi::zcash_ffi_free_string(ptr);
        reply
    }
}

/// The memos of a reply, without the zeros that pad them.
fn texts(reply: &Value) -> Vec<Vec<u8>> {
    let memos = reply["memos"].as_array().unwrap().iter();
    memos
        .map(|memo| {
            let mut memo = hex::decode(memo.as_str().unwrap()).unwrap();
            memo.truncate(memo.iter().rposition(|b| *b != 0).map_or(0, |i| i + 1));
            memo
        })
        .collect()
}

#[test]
fn a_fetched_transaction_gives_its_memos_and_is_fetched_once() {
    let dir = tempfile::tempdir().unwrap();
    let (mut open, mut request) = scanned(&dir);
    let unknown = access(&request, &KEY).unwrap();
    assert_eq!(unknown, json!({"mined":true,"known":false,"memos":[]}));

    let balances = json!({"op":"balances","handle":request["handle"]});
    let before = access(&balances, &KEY).unwrap();
    request["transaction"] = json!(TX_HEX.trim());
    let read = access(&request, &KEY).unwrap();
    assert_eq!(read["known"], true);
    assert_eq!(texts(&read), [MEMO]);
    assert_eq!(access(&balances, &KEY).unwrap(), before);

    // The bytes are in the wallet now, also after it is opened again.
    access(&json!({"op":"close","handle":request["handle"]}), &KEY).unwrap();
    open["op"] = json!("open");
    request["handle"] = access(&open, &KEY).unwrap()["handle"].clone();
    request.as_object_mut().unwrap().remove("transaction");
    assert_eq!(access(&request, &KEY).unwrap(), read);
}

#[test]
fn only_the_asked_for_transaction_is_stored() {
    let dir = tempfile::tempdir().unwrap();
    let (_, mut request) = scanned(&dir);
    let good = TX_HEX.trim();
    // Bytes 12 to 15 are the lock time, which the txid covers.
    let other = format!("{}{}{}", &good[..24], "01000000", &good[32..]);
    for wrong in ["zz", "", &good[2..], &format!("{good}00"), &other] {
        request["transaction"] = json!(wrong);
        assert!(access(&request, &KEY).is_err(), "{:.40}", wrong);
    }
    request.as_object_mut().unwrap().remove("transaction");
    assert_eq!(access(&request, &KEY).unwrap()["known"], false);

    // A transaction that is not the wallet's is not taken into it.
    request["transaction"] = json!(good);
    request["txid"] = json!("07".repeat(32));
    let foreign = access(&request, &KEY).unwrap();
    assert_eq!(foreign, json!({"mined":false,"known":false,"memos":[]}));
}

/// Storing the transaction then would void the receipt that lets a refused
/// first send release its inputs.
#[test]
fn a_send_under_way_is_not_disturbed() {
    let dir = tempfile::tempdir().unwrap();
    let (_, mut request) = scanned(&dir);
    let handle = &request["handle"];
    let tip = request["height"].as_u64().unwrap() + 4;
    let inputs = access(&json!({"op":"view","handle":handle}), &KEY).unwrap()["inputs"].clone();
    let network = TestBuilder::<(), ()>::DEFAULT_NETWORK
        .activating_through(NetworkUpgrade::Nu6_3, 100_000u32.into())
        .unwrap();
    let to = UnifiedSpendingKey::from_seed(&network, &[88; 32], zip32::AccountId::ZERO)
        .unwrap()
        .default_address(UnifiedAddressRequest::ORCHARD)
        .0
        .encode(&network);
    let mut send = json!({"op":"delivery","action":"prepare","handle":handle,"source":"ironwood",
        "tip":tip,"expiry":tip+41,"send_all":false,"seed":hex::encode(seed()),
        "nullifiers":[inputs["ironwood"]["notes"][0]["nullifier"]],
        "payments":[{"address":to,"amount":10_000,"pool":"ironwood","memo":""}]});
    let signed = call(&send);
    assert_eq!(signed["status"], "ok", "{signed} {inputs}");
    send = json!({"op":"delivery","action":"begin","handle":handle,"migration":false,
        "retry":false,"txid":signed["txid"],"token":signed["token"]});
    let begun = call(&send);
    assert_eq!(begun["initial"], true);

    request["transaction"] = json!(TX_HEX.trim());
    assert_eq!(texts(&access(&request, &KEY).unwrap()), [MEMO]);
    request.as_object_mut().unwrap().remove("transaction");
    assert_eq!(access(&request, &KEY).unwrap()["known"], false);

    // The node refuses it, and its input is free again.
    let refused = call(
        &json!({"op":"delivery","action":"refused","handle":request["handle"],
        "txid":signed["txid"],"attempt":begun["attempt"]}),
    );
    assert_eq!(refused["status"], "ok", "{refused}");
}
