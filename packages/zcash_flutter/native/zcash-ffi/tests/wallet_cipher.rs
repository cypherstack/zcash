use rusqlite::Connection;
#[cfg(feature = "ironwood-tx-build")]
fn fingerprint(ufvk: &str) -> String {
    use sha2::{Digest, Sha256};
    hex::encode(Sha256::digest(format!(
        "zcash-account-fingerprint-v1\0mainnet\0{}\0{ufvk}",
        0
    )))
}

#[test]
fn sqlcipher_uses_the_provider_of_this_crate() {
    let conn = Connection::open_in_memory().unwrap();
    conn.pragma_update(None, "key", "a passphrase").unwrap();
    let pragma = |name| {
        conn.pragma_query_value(None, name, |r| r.get::<_, String>(0))
            .unwrap()
    };
    assert_eq!(pragma("cipher_provider"), "rustcrypto");
    // Before you change this, compare `Provider` in src/sqlcipher.rs with
    // `struct sqlcipher_provider` of the new version.
    assert!(pragma("cipher_version").starts_with("4.21."));
}

/// SQLCipher 4.6.1 wrote the file with the cryptography of OpenSSL 3.0.13.
#[test]
fn a_database_that_openssl_encrypted_opens() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("wallet.db");
    std::fs::write(&file, include_bytes!("fixtures/sqlcipher_openssl.db")).unwrap();
    let open = |passphrase| {
        let conn = Connection::open(&file)?;
        conn.pragma_update(None, "key", passphrase)?;
        let notes = conn
            .prepare("SELECT memo FROM notes ORDER BY id")?
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<Vec<String>>>()?;
        let damaged = conn
            .prepare("PRAGMA cipher_integrity_check")?
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<Vec<String>>>()?;
        Ok::<_, rusqlite::Error>((notes, damaged))
    };
    let (notes, damaged) = open("a passphrase").unwrap();
    assert_eq!(notes, [1, 2, 3].map(|id| format!("note {id} ").repeat(100)));
    assert!(damaged.is_empty(), "{damaged:?}");
    assert!(open("another").is_err());
}

#[cfg(feature = "ironwood-tx-build")]
#[test]
fn a_reopened_wallet_requires_the_original_key_and_identity() {
    use serde_json::json;
    use zcash_ffi::wallet_db::access;
    use zcash_keys::keys::UnifiedSpendingKey;
    use zcash_protocol::consensus::MainNetwork;
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("wallet.db");
    let key = [7; 32];
    let ufvk = UnifiedSpendingKey::from_seed(&MainNetwork, &[42; 32], zip32::AccountId::ZERO)
        .unwrap()
        .to_unified_full_viewing_key()
        .encode(&MainNetwork)
        .unwrap();
    let marker = "public-fixture-account-marker";
    let mut req = json!({"op":"create","path":file,"wallet":marker,"network":"main","fingerprint":fingerprint(&ufvk)});
    let handle = access(&req, &key).unwrap()["handle"].clone();
    let init = json!({"op":"initialize","handle":handle,"ufvk":ufvk,"birthday":{"height":419199,"hash":"00".repeat(32)}});
    let mut wrong = init.clone();
    wrong["ufvk"] =
        json!(
            UnifiedSpendingKey::from_seed(&MainNetwork, &[67; 32], zip32::AccountId::ZERO)
                .unwrap()
                .to_unified_full_viewing_key()
                .encode(&MainNetwork)
                .unwrap()
        );
    assert!(access(&wrong, &key).is_err());
    assert_eq!(access(&init, &key).unwrap()["birthday"], 419200);
    assert_eq!(access(&init, &key).unwrap()["birthday"], 419200);
    wrong = init.clone();
    wrong["birthday"]["height"] = json!(419200);
    assert!(access(&wrong, &key).is_err());
    access(&json!({"op":"close","handle":handle}), &key).unwrap();
    assert!(access(&req, &key).is_err());
    req["op"] = json!("open");
    let opened = access(&req, &key).unwrap();
    assert_eq!(opened["birthday"], 419200);
    access(&json!({"op":"close","handle":opened["handle"]}), &key).unwrap();
    assert!(access(&req, &[1; 32]).is_err());
    req["wallet"] = json!("another");
    assert!(access(&req, &key).is_err());
    let bytes = std::fs::read(file).unwrap();
    for needle in ["SQLite format 3", marker, &ufvk] {
        assert!(!bytes.windows(needle.len()).any(|v| v == needle.as_bytes()));
    }
}

/// Every block has one, and no two transactions share an id.
#[cfg(feature = "ironwood-tx-build")]
fn coinbase(block: u8) -> zcash_client_backend::proto::compact_formats::CompactTx {
    zcash_client_backend::proto::compact_formats::CompactTx {
        txid: vec![100 + block; 32],
        ..Default::default()
    }
}

/// Most of these are fields that upstream's scan reads without checking them,
/// and panics on when they are malformed.
#[cfg(feature = "ironwood-tx-build")]
#[test]
fn a_scan_refuses_malformed_compact_block_fields() {
    use base64::{engine::general_purpose::STANDARD, Engine};
    use prost::Message;
    use serde_json::json;
    use zcash_client_backend::proto::compact_formats::{
        CompactBlock, CompactOrchardAction, CompactTxIn,
    };
    use zcash_client_backend::scanning::testing::fake_compact_block;
    use zcash_ffi::wallet_db::access;
    use zcash_keys::keys::UnifiedSpendingKey;
    use zcash_primitives::block::BlockHash;
    use zcash_protocol::consensus::{BlockHeight, MainNetwork};
    use zcash_protocol::value::Zatoshis;

    fn short_action() -> CompactOrchardAction {
        CompactOrchardAction {
            nullifier: vec![3; 32],
            cmx: vec![4; 31],
            ephemeral_key: vec![5; 32],
            ciphertext: vec![6; 52],
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let key = [21; 32];
    let viewing = UnifiedSpendingKey::from_seed(&MainNetwork, &[42; 32], zip32::AccountId::ZERO)
        .unwrap()
        .to_unified_full_viewing_key();
    let ufvk = viewing.encode(&MainNetwork).unwrap();
    let prior = json!({"height":419199,"hash":"00".repeat(32)});
    let handle = access(
        &json!({"op":"create","path":dir.path().join("wallet.db"),"wallet":"fixture","network":"main","fingerprint":fingerprint(&ufvk)}),
        &key,
    )
    .unwrap()["handle"]
        .clone();
    access(
        &json!({"op":"initialize","handle":handle,"ufvk":ufvk,"birthday":prior}),
        &key,
    )
    .unwrap();

    let chain = || {
        let dfvk = viewing.sapling().expect("the account has a Sapling key");
        let first = fake_compact_block(
            BlockHeight::from_u32(419200),
            BlockHash([0; 32]),
            sapling::Nullifier([1; 32]),
            dfvk,
            Zatoshis::from_u64(5_000).unwrap(),
            false,
            Some((0, 0)),
        );
        let mut second = fake_compact_block(
            BlockHeight::from_u32(419201),
            BlockHash([0; 32]),
            sapling::Nullifier([2; 32]),
            dfvk,
            Zatoshis::from_u64(9_000).unwrap(),
            false,
            Some((2, 0)),
        );
        second.prev_hash = first.hash.clone();
        [first, second]
    };
    let scan = |blocks: &[CompactBlock; 2]| {
        access(
            &json!({
                "op":"scan","handle":handle,"prior":prior,
                "blocks":[
                    STANDARD.encode(blocks[0].encode_to_vec()),
                    STANDARD.encode(blocks[1].encode_to_vec()),
                ],
            }),
            &key,
        )
    };
    type Change = fn(&mut CompactBlock);
    let cases: [(&str, usize, Change); 13] = [
        ("no coinbase transaction", 1, |b| {
            b.vtx.remove(0);
        }),
        ("31-byte transparent prevout", 1, |b| {
            b.vtx[1].vin.push(CompactTxIn {
                prevout_txid: vec![7; 31],
                prevout_index: 0,
            })
        }),
        ("height above u32::MAX", 0, |b| {
            b.height = u64::from(u32::MAX) + 1
        }),
        ("31-byte block hash", 0, |b| b.hash.truncate(31)),
        ("31-byte block hash", 1, |b| b.hash.truncate(31)),
        ("31-byte parent hash", 1, |b| b.prev_hash.truncate(31)),
        ("no parent hash", 1, |b| b.prev_hash.clear()),
        ("31-byte txid", 1, |b| b.vtx[1].txid.truncate(31)),
        ("no txid", 0, |b| b.vtx[0].txid.clear()),
        ("transaction index above u16::MAX", 1, |b| {
            b.vtx[1].index = u64::from(u16::MAX) + 1
        }),
        ("31-byte Sapling note commitment", 1, |b| {
            b.vtx[1].outputs[0].cmu.truncate(31)
        }),
        ("31-byte Orchard note commitment", 1, |b| {
            b.vtx[1].actions.push(short_action())
        }),
        ("31-byte Ironwood note commitment", 1, |b| {
            b.vtx[1].ironwood_actions.push(short_action())
        }),
    ];
    for (case, at, damage) in cases {
        let mut blocks = chain();
        damage(&mut blocks[at]);
        assert!(scan(&blocks).is_err(), "{case}");
        let info = access(&json!({"op":"info","handle":handle}), &key).unwrap();
        assert!(info["scanned"].is_null(), "{case}: {info}");
    }
    assert_eq!(scan(&chain()).unwrap()["scanned"], 419201);
}

#[cfg(feature = "ironwood-tx-build")]
#[test]
fn a_failed_scan_leaves_the_last_successful_checkpoint_intact() {
    use base64::{engine::general_purpose::STANDARD, Engine};
    use prost::Message;
    use serde_json::json;
    use zcash_client_backend::proto::compact_formats::CompactBlock;
    use zcash_ffi::wallet_db::access;
    use zcash_keys::keys::UnifiedSpendingKey;
    use zcash_protocol::consensus::MainNetwork;
    let dir = tempfile::tempdir().unwrap();
    let key = [12; 32];
    let ufvk = UnifiedSpendingKey::from_seed(&MainNetwork, &[42; 32], zip32::AccountId::ZERO)
        .unwrap()
        .to_unified_full_viewing_key()
        .encode(&MainNetwork)
        .unwrap();
    let prior = json!({"height":419199,"hash":"00".repeat(32)});
    let mut req = json!({"op":"create","path":dir.path().join("wallet.db"),"wallet":"fixture","network":"main","fingerprint":fingerprint(&ufvk)});
    let size = || {
        std::fs::metadata(dir.path().join("wallet.db"))
            .unwrap()
            .len()
    };
    let start = std::time::Instant::now();
    let handle = access(&req, &key).unwrap()["handle"].clone();
    access(
        &json!({"op":"initialize","handle":handle,"ufvk":ufvk,"birthday":prior}),
        &key,
    )
    .unwrap();
    eprintln!("New database: {:?}, {} bytes", start.elapsed(), size());
    let block = |h: u64| {
        STANDARD.encode(
            CompactBlock {
                height: h,
                hash: vec![1; 32],
                prev_hash: vec![0; 32],
                chain_metadata: Some(Default::default()),
                vtx: vec![coinbase((h % 100) as u8)],
                ..Default::default()
            }
            .encode_to_vec(),
        )
    };
    let mut scan = json!({"op":"scan","handle":handle,"prior":prior});
    let mut wrong = scan.clone();
    wrong["prior"]["hash"] = json!("02".repeat(32));
    wrong["blocks"] = json!([STANDARD.encode(
        CompactBlock {
            height: 419200,
            hash: vec![1; 32],
            prev_hash: vec![2; 32],
            chain_metadata: Some(Default::default()),
            vtx: vec![coinbase(0)],
            ..Default::default()
        }
        .encode_to_vec()
    )]);
    assert_eq!(
        access(&wrong, &key).unwrap(),
        json!({"reorg":419200}),
        "the caller substituted a different birthday block"
    );
    scan["blocks"] = json!([block(419200)]);
    let before = access(&json!({"op":"info","handle":handle}), &key).unwrap();
    assert!(before["scanned"].is_null());
    let start = std::time::Instant::now();
    let scanned = access(&scan, &key).unwrap();
    assert_eq!(scanned["scanned"], 419200);
    assert_eq!(
        access(&json!({"op":"info","handle":handle}), &key).unwrap()["scanned"],
        419200
    );
    let unknown = access(
        &json!({
            "op":"memos", "handle": handle, "txid":"07".repeat(32), "height":419200
        }),
        &key,
    )
    .unwrap();
    assert_eq!(unknown, json!({"mined":false,"known":false,"memos":[]}));
    eprintln!(
        "One empty block with warm handle: {:?}, {} bytes",
        start.elapsed(),
        size()
    );
    scan["blocks"] = json!([block(419202)]);
    assert!(access(&scan, &key).is_err());
    access(&json!({"op":"close","handle":handle}), &key).unwrap();
    req["op"] = json!("open");
    for _ in 0..5 {
        let start = std::time::Instant::now();
        let opened = access(&req, &key).unwrap();
        eprintln!("Reopen: {:?}", start.elapsed());
        assert_eq!(opened["scanned"], 419200);
        access(&json!({"op":"close","handle":opened["handle"]}), &key).unwrap();
    }
}

#[cfg(feature = "ironwood-tx-build")]
#[test]
fn only_the_live_owner_can_use_or_relinquish_a_wallet() {
    use serde_json::json;
    use zcash_ffi::wallet_db::access;
    let dir = tempfile::tempdir().unwrap();
    let key = [4; 32];
    let file = dir.path().join("wallet.db");
    let mut req = json!({"op":"create","path":file,"wallet":"fixture","network":"main",
                         "fingerprint":"fixture-account"});
    let handle = access(&req, &key).unwrap()["handle"].clone();
    assert_eq!(handle.as_str().unwrap().len(), 64);
    req["op"] = json!("open");
    assert!(access(&req, &key).is_err());
    let read = json!({"op":"read","handle":handle});
    assert_eq!(
        access(&read, &key).unwrap(),
        json!({"revision":0,"value":null})
    );
    let close = json!({"op":"close","handle":handle});
    assert!(access(&close, &key).is_ok());
    let reopened = access(&req, &key).unwrap()["handle"].clone();
    assert_ne!(handle, reopened);
    assert!(access(&read, &key).is_err());
    assert!(access(&close, &key).is_err());
    access(&json!({"op":"close","handle":reopened}), &key).unwrap();
}

#[cfg(feature = "ironwood-tx-build")]
#[test]
fn a_stale_document_does_not_replace_a_newer_one() {
    use serde_json::json;
    use zcash_ffi::wallet_db::access;
    let dir = tempfile::tempdir().unwrap();
    let key = [7; 32];
    let file = dir.path().join("wallet.db");
    let mut req = json!({"op":"create","path":file,"wallet":"fixture","network":"main","fingerprint":"fixture-account"});
    let handle = access(&req, &key).unwrap()["handle"].clone();
    let write =
        |value: u32| json!({"op":"write","handle":handle,"revision":0,"value":{"marker":value}});
    assert_eq!(access(&write(1), &key).unwrap(), json!({"revision":1}));
    assert!(access(&write(2), &key).is_err());
    access(&json!({"op":"close","handle":handle}), &key).unwrap();
    req["op"] = json!("open");
    let handle = access(&req, &key).unwrap()["handle"].clone();
    assert_eq!(
        access(&json!({"op":"read","handle":handle}), &key).unwrap(),
        json!({"revision":1,"value":{"marker":1}})
    );
    access(&json!({"op":"close","handle":handle}), &key).unwrap();
}

#[cfg(feature = "ironwood-tx-build")]
#[test]
fn a_rewind_keeps_the_document_of_the_application() {
    use base64::{engine::general_purpose::STANDARD, Engine};
    use prost::Message;
    use serde_json::json;
    use zcash_client_backend::proto::compact_formats::CompactBlock;
    use zcash_ffi::wallet_db::access;
    use zcash_keys::keys::UnifiedSpendingKey;
    use zcash_protocol::consensus::MainNetwork;
    let dir = tempfile::tempdir().unwrap();
    let key = [12; 32];
    let ufvk = UnifiedSpendingKey::from_seed(&MainNetwork, &[42; 32], zip32::AccountId::ZERO)
        .unwrap()
        .to_unified_full_viewing_key()
        .encode(&MainNetwork)
        .unwrap();
    let prior = json!({"height":419199,"hash":"00".repeat(32)});
    let mut req = json!({"op":"create","path":dir.path().join("wallet.db"),"wallet":"fixture","network":"main","fingerprint":fingerprint(&ufvk)});
    let handle = access(&req, &key).unwrap()["handle"].clone();
    access(
        &json!({"op":"initialize","handle":handle,"ufvk":ufvk,"birthday":prior}),
        &key,
    )
    .unwrap();
    let blocks: Vec<String> = (1..=2)
        .map(|n: u8| {
            STANDARD.encode(
                CompactBlock {
                    height: 419199 + u64::from(n),
                    hash: vec![n; 32],
                    prev_hash: vec![n - 1; 32],
                    chain_metadata: Some(Default::default()),
                    vtx: vec![coinbase(n)],
                    ..Default::default()
                }
                .encode_to_vec(),
            )
        })
        .collect();
    access(
        &json!({"op":"write","value":{"hold":true},"revision":0,"handle":handle}),
        &key,
    )
    .unwrap();
    access(
        &json!({"op":"scan","handle":handle,"prior":prior,"blocks":blocks}),
        &key,
    )
    .unwrap();
    access(&json!({"op":"close","handle":handle}), &key).unwrap();
    req["op"] = json!("open");
    let reopened = access(&req, &key).unwrap();
    assert_eq!(reopened["scanned"], 419201);
    let handle = reopened["handle"].clone();
    for (height, hash) in [(json!(419200), "01"), (json!(null), "00")] {
        let rewind = json!({"op":"rewind","handle":handle,"height":height});
        let info =
            json!({"account_count":1,"birthday":419200,"scanned":height,"hash":hash.repeat(32)});
        assert_eq!(access(&rewind, &key).unwrap(), info);
    }
    assert_eq!(
        access(&json!({"op":"read","handle":handle}), &key).unwrap()["value"],
        json!({"hold":true})
    );
    access(&json!({"op":"close","handle":handle}), &key).unwrap();
}

#[cfg(feature = "ironwood-tx-build")]
#[test]
fn deletion_is_fenced_and_scoped_to_one_wallet() {
    use serde_json::json;
    use zcash_ffi::wallet_db::access;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("zcash");
    std::fs::create_dir(&root).unwrap();
    let key = [23; 32];
    let file = root.join("fixture.db");
    let sibling = root.join("another.db");
    let delete = json!({"op":"delete","wallet":"fixture","path":file});
    let req = json!({"op":"create","path":file,"wallet":"fixture","network":"main","fingerprint":"fixture-account"});
    let handle = access(&req, &key).unwrap()["handle"].clone();
    assert!(access(&delete, &key).is_err());
    access(&json!({"op":"close","handle":handle}), &key).unwrap();
    std::fs::write(&sibling, b"another wallet").unwrap();
    assert!(access(
        &json!({"op":"delete","wallet":"fixture","path":sibling}),
        &key
    )
    .is_err());
    for ext in ["-wal", "-shm", "-journal"] {
        std::fs::write(root.join(format!("fixture.db{ext}")), b"data").unwrap();
    }
    #[cfg(unix)]
    {
        let link = root.join("fixture.db-shm");
        std::fs::remove_file(&link).unwrap();
        std::os::unix::fs::symlink(&sibling, &link).unwrap();
        assert!(access(&delete, &key).is_err());
        assert!(file.exists());
        std::fs::remove_file(link).unwrap();
    }
    access(&delete, &[0; 32]).unwrap();
    access(&delete, &[0; 32]).unwrap();
    assert_eq!(std::fs::read_dir(root).unwrap().count(), 1);
    assert_eq!(std::fs::read(sibling).unwrap(), b"another wallet");
}

#[cfg(feature = "ironwood-tx-build")]
#[test]
fn a_displaced_or_truncated_database_revokes_cached_access() {
    use serde_json::json;
    use zcash_ffi::wallet_db::access;
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("wallet.db");
    let key = [5; 32];
    let req = json!({"op":"create","path":file,"wallet":"fixture","network":"main","fingerprint":"fixture-account"});
    let handle = access(&req, &key).unwrap()["handle"].clone();
    let read = json!({"op":"read","handle":handle});
    access(&read, &key).unwrap();
    #[cfg(unix)]
    {
        let old = dir.path().join("old");
        std::fs::rename(&file, &old).unwrap();
        std::fs::copy(&old, &file).unwrap();
        assert!(access(&read, &key).is_err());
        std::fs::rename(&old, &file).unwrap();
    }
    std::fs::write(file, b"interrupted write").unwrap();
    assert!(access(&read, &key).is_err());
    access(&json!({"op":"close","handle":handle}), &key).unwrap();
}

#[cfg(feature = "ironwood-tx-build")]
#[test]
fn a_staged_regtest_wallet_uses_the_bridges_testnet_ufvk_encoding() {
    use serde_json::json;
    use sha2::{Digest, Sha256};
    use zcash_ffi::wallet_db::access;
    use zcash_keys::keys::UnifiedSpendingKey;
    use zcash_protocol::consensus::TestNetwork;
    let dir = tempfile::tempdir().unwrap();
    let key = [12; 32];
    let ufvk = UnifiedSpendingKey::from_seed(&TestNetwork, &[42; 32], zip32::AccountId::ZERO)
        .unwrap()
        .to_unified_full_viewing_key()
        .encode(&TestNetwork)
        .unwrap();
    let fingerprint = hex::encode(Sha256::digest(format!(
        "zcash-account-fingerprint-v1\0regtest\0{}\0{ufvk}",
        0
    )));
    let mut req = json!({"op":"create","path":dir.path().join("wallet.db"),"wallet":"fixture","network":"regtest","fingerprint":fingerprint,"regtest_nu63_activation_height":30});
    let handle = access(&req, &key).unwrap()["handle"].clone();
    access(&json!({"op":"initialize","handle":handle,"ufvk":ufvk,"birthday":{"height":0,"hash":"00".repeat(32)}}),&key).unwrap();
    access(&json!({"op":"close","handle":handle}), &key).unwrap();
    req["op"] = json!("open");
    let mut wrong = req.clone();
    wrong["regtest_nu63_activation_height"] = json!(40);
    assert!(access(&wrong, &key).is_err());
    let reopened = access(&req, &key).unwrap();
    assert_eq!(reopened["birthday"], 1);
    access(&json!({"op":"close","handle":reopened["handle"]}), &key).unwrap();
}
