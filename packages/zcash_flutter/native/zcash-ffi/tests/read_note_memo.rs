use std::ffi::{CStr, CString};
use std::os::raw::c_char;

use serde_json::Value;

// A v6 transaction from this crate's Ironwood builder, paying MEMO and VALUE_ZATOSHIS
// to the TEST_SEED_HEX account.
const TX_HEX: &str = include_str!("fixtures/ironwood_memo_tx.hex");

const MEMO: &[u8] = b"a note for you";
const VALUE_ZATOSHIS: u64 = 58000;

const TEST_SEED_HEX: &str = "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f\
202122232425262728292a2b2c2d2e2f303132333435363738393a3b3c3d3e3f";

fn cptr(value: &str) -> CString {
    CString::new(value).expect("no interior nulls")
}

fn result_value(ptr: *mut c_char) -> Value {
    let raw = unsafe { CStr::from_ptr(ptr) }
        .to_str()
        .expect("valid UTF-8")
        .to_owned();
    unsafe { zcash_ffi::zcash_ffi_free_string(ptr) };
    serde_json::from_str(&raw).expect("valid JSON")
}

fn regtest_ufvk() -> String {
    let seed = cptr(TEST_SEED_HEX);
    let network = cptr("regtest");
    let v = result_value(zcash_ffi::zcash_ffi_seed_to_account_ufvk(
        seed.as_ptr(),
        network.as_ptr(),
        0,
    ));
    v["ufvk"].as_str().expect("ufvk field").to_owned()
}

fn read(pool: &str, index: usize, ufvk: &str) -> Value {
    let request = format!(
        r#"{{"memo_read_version":1,"network":"regtest","transaction":"{tx}",
             "pool":"{pool}","output_index":{index},"ufvk":"{ufvk}"}}"#,
        tx = TX_HEX.trim(),
    );
    let c = cptr(&request);
    result_value(zcash_ffi::zcash_ffi_read_note_memo(c.as_ptr()))
}

#[test]
fn the_default_build_reads_an_ironwood_memo() {
    let ufvk = regtest_ufvk();
    let mine: Vec<Value> = (0..6)
        .map(|index| read("ironwood", index, &ufvk))
        .inspect(|v| assert_eq!(v["status"], "ok", "{v}"))
        .filter(|v| v["outcome"] == "decrypted")
        .collect();

    assert_eq!(
        mine.len(),
        1,
        "one action of this transaction is addressed to this account and the \
         padding is not: {mine:?}"
    );
    assert_eq!(mine[0]["memo"], hex::encode(MEMO));
    assert_eq!(mine[0]["is_empty_memo"], false);
    assert_eq!(mine[0]["value_zatoshis"], VALUE_ZATOSHIS);
    assert_eq!(mine[0]["pool"], "ironwood");
    assert!(
        !mine[0].to_string().contains(&ufvk),
        "the answer names the output that was asked about, never the key"
    );
}

#[test]
fn an_ironwood_action_read_as_orchard_finds_nothing() {
    let ufvk = regtest_ufvk();
    for index in 0..6 {
        let v = read("orchard", index, &ufvk);
        assert_eq!(v["status"], "ok", "{v}");
        assert_eq!(v["outcome"], "not_for_this_key");
    }
}

#[test]
fn another_wallets_key_reads_nothing_and_learns_nothing() {
    let seed = cptr(&"7f".repeat(64));
    let network = cptr("regtest");
    let other = result_value(zcash_ffi::zcash_ffi_seed_to_account_ufvk(
        seed.as_ptr(),
        network.as_ptr(),
        0,
    ))["ufvk"]
        .as_str()
        .expect("ufvk field")
        .to_owned();

    for index in 0..6 {
        let v = read("ironwood", index, &other);
        assert_eq!(v["status"], "ok", "{v}");
        assert_eq!(v["outcome"], "not_for_this_key");
        assert!(v["memo"].is_null());
        assert!(v.get("value_zatoshis").is_none());
    }
}

fn read_all(ufvk: &str) -> Value {
    let request = format!(
        r#"{{"memo_read_version":1,"network":"regtest","transaction":"{tx}",
             "ufvk":"{ufvk}"}}"#,
        tx = TX_HEX.trim(),
    );
    let c = cptr(&request);
    result_value(zcash_ffi::zcash_ffi_read_transaction_memos(c.as_ptr()))
}

#[test]
fn one_read_of_the_transaction_gives_what_reading_each_output_gives() {
    let ufvk = regtest_ufvk();
    let all = read_all(&ufvk);
    assert_eq!(all["status"], "ok", "{all}");
    let outputs = all["outputs"].as_array().expect("outputs");
    assert_eq!(outputs.len(), 1, "{all}");

    let index = outputs[0]["output_index"].as_u64().expect("output index") as usize;
    let mut one = read("ironwood", index, &ufvk);
    let envelope = one.as_object_mut().unwrap();
    envelope.remove("status");
    envelope.remove("ffi_result_version");
    assert_eq!(outputs[0], one);
    assert_eq!(outputs[0]["memo"], hex::encode(MEMO));
    assert!(!all.to_string().contains(&ufvk));
}

#[test]
fn one_read_with_another_wallets_key_gives_nothing() {
    let seed = cptr(&"7f".repeat(64));
    let network = cptr("regtest");
    let other = result_value(zcash_ffi::zcash_ffi_seed_to_account_ufvk(
        seed.as_ptr(),
        network.as_ptr(),
        0,
    ))["ufvk"]
        .as_str()
        .expect("ufvk field")
        .to_owned();

    let all = read_all(&other);
    assert_eq!(all["status"], "ok", "{all}");
    assert_eq!(all["outputs"], serde_json::json!([]));
}

/// A v5 transaction with one Sapling output of `value`, with `memo`, to the
/// TEST_SEED_HEX account's default Sapling address. Its proof and binding
/// signature are zeros: the reader decrypts it and verifies nothing.
fn sapling_payment_hex(value: u64, memo: &[u8]) -> String {
    use rand::rand_core::UnwrapErr;
    use rand::rngs::SysRng;
    use sapling::note_encryption::{sapling_note_encryption, SaplingDomain};
    use sapling::value::{NoteValue, ValueCommitTrapdoor, ValueCommitment};
    use sapling::Rseed;
    use zcash_keys::keys::UnifiedSpendingKey;
    use zcash_note_encryption::Domain;
    use zcash_protocol::consensus::Network;

    let seed = hex::decode(TEST_SEED_HEX).expect("seed hex");
    let usk = UnifiedSpendingKey::from_seed(&Network::TestNetwork, &seed, zip32::AccountId::ZERO)
        .expect("spending key");
    let dfvk = usk
        .sapling()
        .expect("from_seed derives the Sapling key")
        .to_diversifiable_full_viewing_key();
    let note = sapling::Note::from_parts(
        dfvk.default_address().1,
        NoteValue::from_raw(value),
        Rseed::AfterZip212([7u8; 32]),
    );
    let mut rng = UnwrapErr(SysRng);
    let cv = ValueCommitment::derive(
        NoteValue::from_raw(value),
        ValueCommitTrapdoor::random(&mut rng),
    );
    let cmu = note.cmu();
    let mut plaintext_memo = [0u8; 512];
    plaintext_memo[..memo.len()].copy_from_slice(memo);
    let encryptor = sapling_note_encryption(None, note, plaintext_memo, &mut rng);

    let mut tx = Vec::new();
    tx.extend_from_slice(&0x8000_0005u32.to_le_bytes()); // v5, overwintered
    tx.extend_from_slice(&0x26A7_270Au32.to_le_bytes()); // v5 version group
    tx.extend_from_slice(&0xC2D6_D0B4u32.to_le_bytes()); // NU5 branch id
    tx.extend_from_slice(&0u32.to_le_bytes()); // lock time
    tx.extend_from_slice(&0u32.to_le_bytes()); // expiry height
    tx.push(0); // transparent inputs
    tx.push(0); // transparent outputs
    tx.push(0); // Sapling spends
    tx.push(1); // Sapling outputs
    tx.extend_from_slice(&cv.to_bytes());
    tx.extend_from_slice(&cmu.to_bytes());
    tx.extend_from_slice(&SaplingDomain::epk_bytes(encryptor.epk()).0);
    tx.extend_from_slice(encryptor.encrypt_note_plaintext().as_ref());
    tx.extend_from_slice(&encryptor.encrypt_outgoing_plaintext(&cv, &cmu, &mut rng));
    tx.extend_from_slice(&0i64.to_le_bytes()); // Sapling value balance
    tx.extend_from_slice(&[0u8; 192]); // output proof
    tx.extend_from_slice(&[0u8; 64]); // binding signature
    tx.push(0); // Orchard actions
    hex::encode(tx)
}

/// Reads the outputs of `tx` with one call, or, given a pool and an index,
/// that output alone.
fn read_built(tx: &str, ufvk: &str, output: Option<(&str, usize)>) -> Value {
    let selected = output.map_or(String::new(), |(pool, index)| {
        format!(r#","pool":"{pool}","output_index":{index}"#)
    });
    let c = cptr(&format!(
        r#"{{"memo_read_version":1,"network":"regtest","transaction":"{tx}",
             "ufvk":"{ufvk}","mined_height":10{selected}}}"#
    ));
    result_value(match output {
        Some(_) => zcash_ffi::zcash_ffi_read_note_memo(c.as_ptr()),
        None => zcash_ffi::zcash_ffi_read_transaction_memos(c.as_ptr()),
    })
}

#[test]
fn one_read_gives_a_sapling_output_as_reading_it_alone_does() {
    let ufvk = regtest_ufvk();
    let tx = sapling_payment_hex(1000, b"a sapling note");
    let all = read_built(&tx, &ufvk, None);
    assert_eq!(all["status"], "ok", "{all}");
    let outputs = all["outputs"].as_array().expect("outputs");
    assert_eq!(outputs.len(), 1, "{all}");

    let mut one = read_built(&tx, &ufvk, Some(("sapling", 0)));
    let envelope = one.as_object_mut().unwrap();
    envelope.remove("status");
    envelope.remove("ffi_result_version");
    assert_eq!(outputs[0], one);
    assert_eq!(outputs[0]["pool"], "sapling");
    assert_eq!(outputs[0]["value_zatoshis"], 1000);
    assert_eq!(outputs[0]["memo"], hex::encode(b"a sapling note"));
}

#[test]
fn an_output_worth_more_than_a_transaction_can_hold_is_left_out() {
    // Decryption does not check the value, and upstream's `note_value`
    // panics on it, which aborted the process across the FFI boundary.
    let ufvk = regtest_ufvk();
    for value in [21_000_000 * 100_000_000 + 1, u64::MAX] {
        let tx = sapling_payment_hex(value, b"too much");
        let all = read_built(&tx, &ufvk, None);
        assert_eq!(all["status"], "ok", "{all}");
        assert_eq!(all["outputs"], serde_json::json!([]), "{all}");
        for pool in ["sapling", "ironwood"] {
            let one = read_built(&tx, &ufvk, Some((pool, 0)));
            assert_eq!(one["status"], "ok", "{one}");
            assert_eq!(one["outcome"], "not_for_this_key", "{one}");
        }
    }
}
