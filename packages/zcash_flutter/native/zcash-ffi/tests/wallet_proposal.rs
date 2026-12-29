//! Exercise the encrypted wallet and delivery FFI with synthetic compact blocks.
#![cfg(feature = "ironwood-tx-build")]
use base64::{engine::general_purpose::STANDARD, Engine};
use prost::Message;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    convert::Infallible,
    ffi::{CStr, CString},
};
use zcash_client_backend::data_api::{
    chain::BlockSource,
    testing::{AddressType, IronwoodFvk, TestBuilder},
};
use zcash_client_backend::proto::compact_formats::CompactTx;
use zcash_client_sqlite::testing::{db::TestDbFactory, BlockCache};
use zcash_ffi::wallet_db::access;
use zcash_keys::{
    address::{Address, UnifiedAddress},
    keys::{UnifiedAddressRequest, UnifiedSpendingKey},
};
use zcash_protocol::{
    consensus::{NetworkUpgrade, TestNetwork},
    value::Zatoshis,
};

const KEY: [u8; 32] = [31; 32];
const SEED: [u8; 32] = [19; 32];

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

fn funded(dir: &tempfile::TempDir, sapling: bool) -> (Value, Value, Value) {
    let (create, handle, req, _) = fixture(dir, sapling, 1, false);
    (create, handle, req)
}

fn fixture(
    dir: &tempfile::TempDir,
    sapling: bool,
    count: usize,
    mix_keys: bool,
) -> (Value, Value, Value, Value) {
    let network = TestBuilder::<(), ()>::DEFAULT_NETWORK
        .activating_through(NetworkUpgrade::Nu6_3, 100_000u32.into())
        .unwrap();
    let mut sim = TestBuilder::new()
        .with_network(network)
        .with_data_store_factory(TestDbFactory::file_backed())
        .with_block_cache(BlockCache::new())
        .build();
    let key = UnifiedSpendingKey::from_seed(&network, &SEED, zip32::AccountId::ZERO)
        .unwrap()
        .to_unified_full_viewing_key();
    // Keep the Orchard key while changing one *other* receiver. Looking up an
    // account by any matching incoming key would accept this mixed identity.
    let key = if mix_keys {
        let other = UnifiedSpendingKey::from_seed(&network, &[18; 32], zip32::AccountId::ZERO)
            .unwrap()
            .to_unified_full_viewing_key();
        zcash_keys::keys::UnifiedFullViewingKey::new(
            key.p2pkh().cloned(),
            other.sapling().cloned(),
            key.orchard().cloned(),
        )
        .unwrap()
    } else {
        key
    };
    let amount = Zatoshis::const_from_u64(500_000);
    let mut nullifiers = vec![];
    let mut height = None;
    for _ in 0..count {
        let (h, nf) = if sapling {
            let (h, _, nf) = sim.generate_next_block(
                key.sapling().unwrap(),
                AddressType::DefaultExternal,
                amount,
            );
            (h, nf.0)
        } else {
            let (h, _, nf) = sim.generate_next_block(
                &IronwoodFvk(key.orchard().unwrap().clone()),
                AddressType::DefaultExternal,
                amount,
            );
            (h, nf.to_bytes())
        };
        height.get_or_insert(h);
        nullifiers.push(hex::encode(nf));
    }
    let h = height.unwrap();
    for _ in 0..4 {
        sim.generate_empty_block();
    }
    let prior_tip = sim.latest_cached_block().unwrap().chain_state();
    let mut tree = vec![];
    zcash_primitives::merkle_tree::write_commitment_tree(
        &incrementalmerkletree::frontier::CommitmentTree::from_frontier(
            prior_tip.final_ironwood_tree(),
        ),
        &mut tree,
    )
    .unwrap();
    let tip_hash = prior_tip.block_hash().to_string();
    sim.generate_empty_block();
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

    let next = blocks.pop().unwrap();
    let ufvk = key.encode(&TestNetwork).unwrap();
    let fingerprint = hex::encode(Sha256::digest(format!(
        "zcash-account-fingerprint-v1\0regtest\0{}\0{ufvk}",
        0
    )));
    let create = json!({"op":"create","path":dir.path().join("wallet.db"),"wallet":"fixture","network":"regtest","regtest_nu63_activation_height":100_000,"fingerprint":fingerprint});
    let handle = access(&create, &KEY).unwrap()["handle"].clone();
    let prior = json!({"height":u32::from(h)-1,"hash":"00".repeat(32)});
    access(
        &json!({"op":"initialize","handle":handle,"ufvk":ufvk,"birthday":prior}),
        &KEY,
    )
    .unwrap();
    let tip = access(
        &json!({"op":"scan","handle":handle,"prior":prior,"blocks":blocks}),
        &KEY,
    )
    .unwrap()["scanned"]
        .as_u64()
        .unwrap();
    let mut req = json!({"op":"delivery","action":"preview","handle":handle,"source":"sapling","tip":tip,"expiry":tip+41,"payments":[],"nullifiers":nullifiers,"send_all":false});
    if !sapling {
        let recipient = UnifiedSpendingKey::from_seed(&network, &[88; 32], zip32::AccountId::ZERO)
            .unwrap()
            .default_address(UnifiedAddressRequest::ORCHARD)
            .0;
        req["source"] = json!("ironwood");
        req["payments"] = json!([{"address": recipient.encode(&network),"amount":100_000,"pool":"ironwood","memo":"616263"}]);
    }
    let advance = json!({"op":"scan","handle":handle,"blocks":[next],
        "prior":{"height":tip,"hash":tip_hash,"ironwood_tree":hex::encode(tree)}});
    (create, handle, req, advance)
}

#[test]
fn imported_sapling_sweep_is_internal_and_first_refusal_releases_its_input() {
    let dir = tempfile::tempdir().unwrap();
    let (_, handle, mut req) = funded(&dir, true);
    let quote = call(&req);
    assert_eq!(quote["status"], "ok");
    assert_eq!(quote["input"], 500_000);
    assert_eq!(quote["change"], 0);
    assert!(quote.get("txid").is_none() && quote.get("hex").is_none());
    req["action"] = json!("prepare");
    req["seed"] = json!(hex::encode(SEED));
    provide_parameters(&dir, &mut req);
    let signed = call(&req);
    assert_eq!(signed["status"], "ok");
    assert_eq!(quote["fee"], signed["fee"]);
    assert!(signed.get("hex").is_none());
    let begin = json!({"op":"delivery","action":"begin","handle":handle,"retry":false,"migration":false,"txid":signed["txid"],"token":signed["token"]});
    let first = call(&begin);
    assert_eq!(first["initial"], true);
    let balance = || access(&json!({"op":"balances","handle":handle}), &KEY).unwrap();
    assert_eq!(balance()["ironwood"]["total"], signed["amount"]);
    let refused = call(
        &json!({"op":"delivery","action":"refused","handle":handle,"txid":signed["txid"],"attempt":first["attempt"]}),
    );
    assert_eq!(refused["status"], "ok");
    assert_eq!(balance()["sapling"]["total"], 500_000);
    req["action"] = json!("preview");
    assert_eq!(call(&req)["input"], 500_000);
    access(&json!({"op":"close","handle":handle}), &KEY).unwrap();
}

#[test]
fn imported_ironwood_payment_holds_exact_bytes_and_change_after_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let (mut open, handle, mut req, advance) = fixture(&dir, false, 1, false);
    let preview = call(&req);
    assert_eq!(preview["status"], "ok");
    assert_eq!(preview["change"], 390_000);
    assert_eq!(preview["fee"], 10_000);
    req["action"] = json!("prepare");
    req["seed"] = json!(hex::encode(SEED));
    let signed = call(&req);
    assert_eq!(signed["status"], "ok");
    // A block arriving during review leaves the approved inputs spendable.
    assert_eq!(
        access(&advance, &KEY).unwrap()["scanned"],
        req["tip"].as_u64().unwrap() + 1
    );
    let mut request = json!({"op":"delivery","action":"begin","handle":handle,"migration":false,"retry":false,"txid":signed["txid"],"token":"bad"});
    assert!(call(&request).get("hex").is_none());
    request["token"] = signed["token"].clone();
    let first = call(&request);
    assert_eq!(first["initial"], true);
    access(&json!({"op":"close","handle":handle}), &KEY).unwrap();
    open["op"] = json!("open");
    let reopened = access(&open, &KEY).unwrap()["handle"].clone();
    request["handle"] = reopened.clone();
    assert!(call(&request).get("hex").is_none());
    request["retry"] = json!(true);
    let retry = call(&request);
    assert_eq!(retry["initial"], false);
    assert!(first["hex"] == retry["hex"] && first["attempt"] != retry["attempt"]);
    let refused = call(
        &json!({"op":"delivery","action":"refused","handle":reopened,"txid":signed["txid"],"attempt":retry["attempt"]}),
    );
    assert_ne!(refused["status"], "ok");
    let balance = access(&json!({"op":"balances","handle":reopened}), &KEY).unwrap();
    assert_eq!(balance["ironwood"]["total"], 390_000);
    access(&json!({"op":"close","handle":reopened}), &KEY).unwrap();
}

fn assert_no_handoff(handle: &Value, signed: &Value) {
    let mut req = json!({"op":"delivery","action":"begin","handle":handle,"migration":false,
        "retry":false,"txid":signed["txid"],"token":signed["token"]});
    let response = call(&req);
    assert_ne!(response["status"], "ok");
    assert!(response.get("hex").is_none());
    req["action"] = json!("status");
    assert_eq!(call(&req)["delivery_status"], "absent");
    access(&json!({"op":"close","handle":handle}), &KEY).unwrap();
}

#[test]
fn stale_payment_on_replaced_block_cannot_begin_even_with_eligible_inputs() {
    use zcash_client_backend::proto::compact_formats::CompactBlock;
    let dir = tempfile::tempdir().unwrap();
    let (_, handle, mut req, mut advance) = fixture(&dir, false, 1, false);
    let original = req["tip"].clone();
    req["tip"] = access(&advance, &KEY).unwrap()["scanned"].clone();
    req["action"] = json!("prepare");
    req["seed"] = json!(hex::encode(SEED));
    let signed = call(&req);
    assert_eq!(signed["status"], "ok");

    access(
        &json!({"op":"rewind","handle":handle,"height":original}),
        &KEY,
    )
    .unwrap();
    let bytes = STANDARD
        .decode(advance["blocks"][0].as_str().unwrap())
        .unwrap();
    let mut block = CompactBlock::decode(bytes.as_slice()).unwrap();
    block.hash[0] ^= 1;
    advance["blocks"][0] = json!(STANDARD.encode(block.encode_to_vec()));
    assert_eq!(access(&advance, &KEY).unwrap()["scanned"], req["tip"]);
    req["action"] = json!("preview");
    assert_eq!(call(&req)["input"], 500_000);
    assert_no_handoff(&handle, &signed);
}

fn provide_parameters(dir: &tempfile::TempDir, req: &mut Value) {
    let (spend, output) = if let (Ok(a), Ok(b)) = (
        std::env::var("ZCASH_SAPLING_SPEND_PARAMS"),
        std::env::var("ZCASH_SAPLING_OUTPUT_PARAMS"),
    ) {
        (std::path::PathBuf::from(a), std::path::PathBuf::from(b))
    } else {
        let (a, b) = wagyu_zcash_parameters::load_sapling_parameters();
        let spend = dir.path().join("spend.params");
        let output = dir.path().join("output.params");
        std::fs::write(&spend, a).unwrap();
        std::fs::write(&output, b).unwrap();
        (spend, output)
    };
    req["spend_params"] = json!(spend);
    req["output_params"] = json!(output);
}

#[test]
fn mixed_payment_delivers_binary_memos_and_the_selected_receivers() {
    use zcash_keys::address::Address;
    use zcash_primitives::transaction::Transaction;
    use zcash_protocol::consensus::BranchId;
    use zcash_transparent::address::TransparentAddress;
    let network = TestBuilder::<(), ()>::DEFAULT_NETWORK
        .activating_through(NetworkUpgrade::Nu6_3, 100_000u32.into())
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let (_, handle, mut req) = funded(&dir, false);
    let receiver =
        UnifiedSpendingKey::from_seed(&network, &[88; 32], zip32::AccountId::ZERO).unwrap();
    let sapling = Address::from(receiver.sapling().unwrap().default_address().1).encode(&network);
    let transparent = TransparentAddress::PublicKeyHash([44; 20]);
    let taddr = Address::from(transparent).encode(&network);
    let payments = req["payments"].as_array_mut().unwrap();
    payments.push(json!({"address":sapling,"pool":"sapling","amount":50_000,"memo":"ff0011"}));
    payments.push(json!({"address":taddr,"pool":"transparent","amount":20_000}));
    provide_parameters(&dir, &mut req);
    req["action"] = json!("prepare");
    req["seed"] = json!(hex::encode(SEED));
    let signed = call(&req);
    assert_eq!(signed["status"], "ok");
    assert_eq!(signed["fee"], 25_000);
    assert_eq!(signed["change"], 305_000);
    let first = call(
        &json!({"op":"delivery","action":"begin","handle":handle,"migration":false,"retry":false,"txid":signed["txid"],"token":signed["token"]}),
    );
    assert_eq!(first["initial"], true);
    let wire = hex::decode(first["hex"].as_str().unwrap()).unwrap();
    let tx = Transaction::read(wire.as_slice(), BranchId::Nu6_3).unwrap();
    let outputs = tx.transparent_bundle().unwrap().vout();
    assert_eq!(outputs.len(), 1);
    assert!(outputs[0].recipient_address() == Some(transparent));
    assert_eq!(outputs[0].value().into_u64(), 20_000);
    let decrypted = zcash_client_backend::decrypt_transaction(
        &network,
        None,
        Some(100_004u32.into()),
        &tx,
        &[(0, receiver.to_unified_full_viewing_key())].into(),
    );
    assert_eq!(decrypted.sapling_outputs().len(), 1);
    assert_eq!(decrypted.ironwood_outputs().len(), 1);
    assert!(decrypted.sapling_outputs()[0].memo().as_slice() == [0xff, 0, 0x11]);
    assert!(decrypted.ironwood_outputs()[0].memo().as_slice() == b"abc");
    assert_eq!(
        decrypted.sapling_outputs()[0].note_value().into_u64(),
        50_000
    );
    assert_eq!(
        decrypted.ironwood_outputs()[0].note().0.value().inner(),
        100_000
    );
    access(&json!({"op":"close","handle":handle}), &KEY).unwrap();
}

#[test]
fn partial_viewing_key_match_cannot_authorize_a_payment() {
    let dir = tempfile::tempdir().unwrap();
    let (_, handle, mut req, _) = fixture(&dir, false, 1, true);
    assert_eq!(call(&req)["status"], "ok");
    req["action"] = json!("prepare");
    req["seed"] = json!(hex::encode(SEED));
    assert!(call(&req).get("token").is_none());
    access(&json!({"op":"close","handle":handle}), &KEY).unwrap();
}

#[test]
fn send_all_uses_exact_fee_and_no_change() {
    let dir = tempfile::tempdir().unwrap();
    let (_, handle, mut req) = funded(&dir, false);
    req["send_all"] = json!(true);
    for invalid in [489_999, 490_001] {
        req["payments"][0]["amount"] = json!(invalid);
        assert_ne!(call(&req)["status"], "ok");
    }
    req["payments"][0]["amount"] = json!(490_000);
    let preview = call(&req);
    assert_eq!(preview["change"], 0);
    req["action"] = json!("prepare");
    req["seed"] = json!(hex::encode(SEED));
    let signed = call(&req);
    assert_eq!(signed["amount"], 490_000);
    let first = call(
        &json!({"op":"delivery","action":"begin","handle":handle,"migration":false,"retry":false,"txid":signed["txid"],"token":signed["token"]}),
    );
    assert_eq!(first["initial"], true);
    assert_eq!(
        access(&json!({"op":"balances","handle":handle}), &KEY).unwrap()["ironwood"]["total"],
        0
    );
    access(&json!({"op":"close","handle":handle}), &KEY).unwrap();
}

#[test]
fn change_crossing_a_fee_boundary_requires_a_positive_output() {
    let dir = tempfile::tempdir().unwrap();
    let (_, handle, mut req) = funded(&dir, false);
    let mut invalid = req.clone();
    invalid["payments"][0]
        .as_object_mut()
        .unwrap()
        .remove("amount");
    assert_ne!(call(&invalid)["status"], "ok");
    invalid["payments"][0]["amount"] = json!(0);
    assert_ne!(call(&invalid)["status"], "ok");

    let copy = req["payments"][0].clone();
    req["payments"].as_array_mut().unwrap().push(copy);
    // Both amounts are valid separately, but their total exceeds MAX_MONEY.
    req["payments"][1]["amount"] = json!(2_100_000_000_000_000_u64);
    assert_ne!(call(&req)["status"], "ok");
    req["payments"][1]["amount"] = json!(390_000);
    let exact = call(&req);
    assert_eq!(exact["amount"], 490_000);
    assert_eq!(exact["change"], 0);
    assert_eq!(exact["fee"], 10_000);
    for invalid in [390_001, 389_999, 385_000] {
        req["payments"][1]["amount"] = json!(invalid);
        assert_ne!(call(&req)["status"], "ok");
    }
    req["payments"][1]["amount"] = json!(384_999);
    let change = call(&req);
    assert_eq!(change["fee"], 15_000);
    assert_eq!(change["change"], 1);
    access(&json!({"op":"close","handle":handle}), &KEY).unwrap();
}

#[test]
fn exact_shielded_selection_at_cap_never_truncates_a_sweep() {
    for sapling in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let (_, handle, mut req, _) = fixture(&dir, sapling, 51, false);
        if !sapling {
            req["send_all"] = json!(true);
            req["payments"][0]["amount"] = json!(25_500_000 - 255_000);
        }
        assert_ne!(call(&req)["status"], "ok");
        req["nullifiers"].as_array_mut().unwrap().pop();
        if !sapling {
            req["payments"][0]["amount"] = json!(25_000_000 - 250_000);
        }
        let at_cap = call(&req);
        assert_eq!(at_cap["input"], 25_000_000, "sapling={sapling}");
        assert_eq!(at_cap["nullifiers"].as_array().unwrap().len(), 50);
        assert_eq!(at_cap["fee"], if sapling { 260_000 } else { 250_000 });
        access(&json!({"op":"close","handle":handle}), &KEY).unwrap();
    }
}

// Fault injection is test-only and runs while the wallet is closed. At first
// handoff the trigger fires *after* upstream extraction has written the spend.
fn inject(dir: &tempfile::TempDir, sql: &str) {
    raw(dir).execute_batch(sql).unwrap();
}

fn raw(dir: &tempfile::TempDir) -> rusqlite::Connection {
    use rusqlite::{ffi, Connection};
    let c = Connection::open(dir.path().join("wallet.db")).unwrap();
    assert_eq!(
        unsafe { ffi::sqlite3_key(c.handle(), KEY.as_ptr().cast(), 32) },
        ffi::SQLITE_OK
    );
    c
}

// A store from an earlier release lacks the migrations added since. Here one
// that writes nothing for a wallet without an account is forgotten.
#[test]
fn open_applies_a_migration_the_store_lacks() {
    let dir = tempfile::tempdir().unwrap();
    let session = |op: &str| {
        let req = json!({"op":op,"path":dir.path().join("wallet.db"),"wallet":"fixture","network":"regtest","regtest_nu63_activation_height":100_000,"fingerprint":"00".repeat(32)});
        let handle = access(&req, &KEY).unwrap()["handle"].clone();
        access(&json!({"op":"close","handle":handle}), &KEY).unwrap();
    };
    // ensure_default_transparent_address
    let lacking = "FROM schemer_migrations WHERE id = x'702cf97b83954edcb5845c9f87f0ef35'";
    let applied = || {
        raw(&dir)
            .query_row(&format!("SELECT count(*) {lacking}"), [], |r| {
                r.get::<_, u32>(0)
            })
            .unwrap()
    };
    session("create");
    assert_eq!(applied(), 1);
    inject(&dir, &format!("DELETE {lacking}"));
    session("open");
    assert_eq!(applied(), 1);
}

#[test]
fn a_store_that_was_scanned_without_transparent_data_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let mut req = json!({"op":"create","path":dir.path().join("wallet.db"),"wallet":"fixture","network":"main","fingerprint":"00".repeat(32)});
    let handle = access(&req, &KEY).unwrap()["handle"].clone();
    access(&json!({"op":"close","handle":handle}), &KEY).unwrap();
    req["op"] = json!("open");
    inject(&dir, "UPDATE ext_stack_identity SET format = 2");
    assert!(access(&req, &KEY).is_err());
    inject(&dir, "UPDATE ext_stack_identity SET format = 3");
    assert!(access(&req, &KEY).is_ok());
}

#[test]
fn failed_delivery_insert_rolls_back_extraction_before_transport() {
    failed_handoff(
        "CREATE TRIGGER fail BEFORE INSERT ON ext_wallet_delivery
                   BEGIN SELECT RAISE(ABORT, 'test insert'); END;",
    );
}

#[test]
fn failed_delivery_commit_rolls_back_extraction_before_transport() {
    failed_handoff(
        "CREATE TABLE ext_fault(parent BLOB REFERENCES ext_wallet_delivery(txid)
                        DEFERRABLE INITIALLY DEFERRED);
                    CREATE TRIGGER fail AFTER INSERT ON ext_wallet_delivery
                        BEGIN INSERT INTO ext_fault VALUES (X'00'); END;",
    );
}

fn failed_handoff(fault: &str) {
    let dir = tempfile::tempdir().unwrap();
    let (mut open, handle, mut req) = funded(&dir, false);
    access(&json!({"op":"close","handle":handle}), &KEY).unwrap();
    inject(&dir, fault);
    open["op"] = json!("open");
    let handle = access(&open, &KEY).unwrap()["handle"].clone();
    req["handle"] = handle.clone();
    req["action"] = json!("prepare");
    req["seed"] = json!(hex::encode(SEED));
    let signed = call(&req);
    assert_eq!(signed["status"], "ok");
    let mut begin = json!({"op":"delivery","action":"begin","handle":handle,"migration":false,
        "retry":false,"txid":signed["txid"],"token":signed["token"]});
    let response = call(&begin);
    assert_ne!(response["status"], "ok");
    assert!(response.get("hex").is_none());
    access(&json!({"op":"close","handle":handle}), &KEY).unwrap();
    let handle = access(&open, &KEY).unwrap()["handle"].clone();
    let status =
        call(&json!({"op":"delivery","action":"status","handle":handle,"txid":signed["txid"]}));
    assert_eq!(status["delivery_status"], "absent");
    begin["handle"] = handle.clone();
    begin["retry"] = json!(true);
    assert!(call(&begin).get("hex").is_none());
    req["handle"] = handle.clone();
    req["action"] = json!("preview");
    assert_eq!(call(&req)["input"], 500_000);
    access(&json!({"op":"close","handle":handle}), &KEY).unwrap();
}

fn sends(handle: &Value) -> Vec<Value> {
    let reply = access(&json!({"op":"sends","handle":handle}), &KEY).unwrap();
    reply["sends"].as_array().unwrap().clone()
}

fn begin(handle: &Value, signed: &Value) -> Value {
    assert_eq!(signed["status"], "ok");
    let first = call(
        &json!({"op":"delivery","action":"begin","handle":handle,"migration":false,"retry":false,"txid":signed["txid"],"token":signed["token"]}),
    );
    assert_eq!(first["initial"], true);
    first
}

fn answer(handle: &Value, signed: &Value, attempt: &Value, action: &str) {
    let reply = call(
        &json!({"op":"delivery","action":action,"handle":handle,"txid":signed["txid"],"attempt":attempt}),
    );
    assert_eq!(reply["status"], "ok");
}

// What a payment is and pays, from the moment it may have left the wallet and
// after a restart, a rewind and the block that holds it.
#[test]
fn sends_tell_a_payment_from_its_handoff_on() {
    let dir = tempfile::tempdir().unwrap();
    let (mut open, handle, mut req, advance) = fixture(&dir, false, 1, false);
    assert!(sends(&handle).is_empty());
    let network = TestBuilder::<(), ()>::DEFAULT_NETWORK
        .activating_through(NetworkUpgrade::Nu6_3, 100_000u32.into())
        .unwrap();
    let key = UnifiedSpendingKey::from_seed(&network, &SEED, zip32::AccountId::ZERO).unwrap();
    let address = |request| key.default_address(request).0;
    let own = address(UnifiedAddressRequest::ORCHARD).encode(&network);
    // Someone else's, but for a receiver of the wallet that is not paid.
    let to = req["payments"][0]["address"].as_str().unwrap();
    let Some(Address::Unified(stranger)) = Address::decode(&network, to) else {
        panic!("not a Unified Address");
    };
    let to = UnifiedAddress::from_receivers(
        stranger.orchard().copied(),
        address(UnifiedAddressRequest::ALLOW_ALL).sapling().copied(),
        None,
        None,
        None,
    );
    let to = json!(to.unwrap().encode(&network));
    req["payments"][0]["address"] = to.clone();
    let payments = req["payments"].as_array_mut().unwrap();
    payments.push(json!({"address":own,"pool":"ironwood","amount":30_000}));
    req["action"] = json!("prepare");
    req["seed"] = json!(hex::encode(SEED));
    let signed = call(&req);
    // Under review nothing is recorded, so nothing is left if the app dies.
    assert!(sends(&handle).is_empty());

    let first = begin(&handle, &signed);
    // Read while the submission is under way.
    let sent = sends(&handle);
    assert_eq!(sent.len(), 1);
    let sent = &sent[0];
    assert_eq!(sent["txid"], signed["txid"]);
    assert_eq!(sent["accepted"], false);
    assert_eq!(sent["source"], "ironwood");
    assert_eq!(sent["fee"], signed["fee"]);
    assert_eq!(sent["expiry"], req["expiry"]);
    assert_eq!(sent["created"], req["tip"]);
    assert_eq!(sent["nullifiers"], req["nullifiers"]);
    assert_eq!(sent["outpoints"], json!([]));
    let mut paid = sent["payments"].as_array().unwrap().clone();
    // The order of the outputs is random. The change is not among them.
    paid.sort_by_key(|p| p["amount"].as_u64());
    assert_eq!(
        json!(paid),
        json!([
            {"address":own,"pool":"ironwood","amount":30_000,"memo":null,"own":true},
            {"address":to,"pool":"ironwood","amount":100_000,"memo":"616263","own":false},
        ])
    );
    assert!(sent.get("hex").is_none() && sent.get("raw").is_none());

    // The app dies before the node answers.
    access(&json!({"op":"close","handle":handle}), &KEY).unwrap();
    open["op"] = json!("open");
    let handle = access(&open, &KEY).unwrap()["handle"].clone();
    assert_eq!(sends(&handle), std::slice::from_ref(sent));
    let retry = call(
        &json!({"op":"delivery","action":"begin","handle":handle,"migration":false,"retry":true,"txid":signed["txid"]}),
    );
    assert!(retry["hex"] == first["hex"]);
    answer(&handle, &signed, &retry["attempt"], "accepted");
    let mut taken = sent.clone();
    taken["accepted"] = json!(true);
    assert_eq!(sends(&handle), [taken.clone()]);

    // Neither a block nor a rescan from the birthday forgets it.
    let mut advance = advance;
    advance["handle"] = handle.clone();
    access(&advance, &KEY).unwrap();
    assert_eq!(sends(&handle), [taken.clone()]);
    access(&json!({"op":"rewind","handle":handle,"height":null}), &KEY).unwrap();
    assert_eq!(sends(&handle), [taken]);
    access(&json!({"op":"close","handle":handle}), &KEY).unwrap();
}

// The user cancels a send that had no answer, or prepares another. The token
// was used up by the handoff, so discarding it changes nothing on file.
#[test]
fn discarding_an_unanswered_send_keeps_it_and_its_notes() {
    let dir = tempfile::tempdir().unwrap();
    let (mut open, handle, mut req) = funded(&dir, false);
    req["action"] = json!("prepare");
    req["seed"] = json!(hex::encode(SEED));
    let signed = call(&req);
    let first = begin(&handle, &signed);
    let state = || {
        let balances = access(&json!({"op":"balances","handle":handle}), &KEY).unwrap();
        (sends(&handle), balances)
    };
    let discard = || {
        let reply = call(
            &json!({"op":"delivery","action":"discard","handle":handle,"txid":signed["txid"],"token":signed["token"]}),
        );
        assert_ne!(reply["status"], "ok");
    };
    let before = state();
    assert_eq!(before.0.len(), 1);
    assert_eq!(before.0[0]["nullifiers"], req["nullifiers"]);

    // Also while the node is being asked.
    discard();
    assert_eq!(state(), before);
    answer(&handle, &signed, &first["attempt"], "unknown");
    discard();
    assert_eq!(state(), before);
    // Its note is not given to another send.
    assert_ne!(call(&req)["status"], "ok");
    access(&json!({"op":"close","handle":handle}), &KEY).unwrap();

    let count = |sql: &str| {
        raw(&dir)
            .query_row(sql, [], |r| r.get::<_, i64>(0))
            .unwrap()
    };
    assert_eq!(
        count("SELECT COUNT(*) FROM ext_wallet_delivery WHERE status='unknown'"),
        1
    );
    assert_eq!(
        count(
            "SELECT COUNT(*) FROM transactions t
             JOIN ironwood_received_note_spends s ON s.transaction_id=t.id_tx
             WHERE t.raw IS NOT NULL"
        ),
        1
    );

    // It can be handed over again, as the same bytes.
    open["op"] = json!("open");
    let handle = access(&open, &KEY).unwrap()["handle"].clone();
    let retry = call(
        &json!({"op":"delivery","action":"begin","handle":handle,"migration":false,"retry":true,"txid":signed["txid"]}),
    );
    assert!(retry["hex"].is_string() && retry["hex"] == first["hex"]);
    answer(&handle, &signed, &retry["attempt"], "accepted");
    assert_eq!(sends(&handle)[0]["accepted"], true);
    access(&json!({"op":"close","handle":handle}), &KEY).unwrap();
}

#[test]
fn a_refused_send_is_not_listed_and_a_sapling_move_pays_the_wallet() {
    let dir = tempfile::tempdir().unwrap();
    let (_, handle, mut req) = funded(&dir, true);
    provide_parameters(&dir, &mut req);
    req["action"] = json!("prepare");
    req["seed"] = json!(hex::encode(SEED));
    let signed = call(&req);
    let first = begin(&handle, &signed);
    let sent = sends(&handle);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["source"], "sapling");
    assert_eq!(sent[0]["nullifiers"], req["nullifiers"]);
    assert_eq!(sent[0]["fee"], signed["fee"]);
    assert_eq!(
        sent[0]["payments"],
        json!([{"address":null,"pool":"ironwood","amount":signed["amount"],"memo":null,"own":true}])
    );
    answer(&handle, &signed, &first["attempt"], "refused");
    assert!(sends(&handle).is_empty());
    access(&json!({"op":"close","handle":handle}), &KEY).unwrap();
}

// The steps have a record of their own in the application.
#[test]
fn sends_leave_out_migration_steps_and_other_accounts() {
    let dir = tempfile::tempdir().unwrap();
    let (mut open, handle, mut req) = funded(&dir, false);
    req["action"] = json!("prepare");
    req["seed"] = json!(hex::encode(SEED));
    let signed = call(&req);
    begin(&handle, &signed);
    access(&json!({"op":"close","handle":handle}), &KEY).unwrap();
    open["op"] = json!("open");
    let listed = |sql: &str| {
        inject(&dir, sql);
        let handle = access(&open, &KEY).unwrap()["handle"].clone();
        let count = sends(&handle).len();
        access(&json!({"op":"close","handle":handle}), &KEY).unwrap();
        count
    };
    assert_eq!(listed(""), 1);
    let step = "UPDATE ext_wallet_delivery SET migration=X'01', step=0";
    assert_eq!(listed(step), 0);
    let payment = "UPDATE ext_wallet_delivery SET migration=NULL, step=NULL";
    assert_eq!(listed(payment), 1);
    let other = "UPDATE ext_wallet_delivery SET account=X'00'";
    assert_eq!(listed(other), 0);
}
