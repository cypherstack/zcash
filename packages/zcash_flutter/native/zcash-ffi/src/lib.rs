use std::collections::{HashMap, HashSet};
use std::ffi::{CStr, CString};
use std::os::raw::c_char;

use base64::{engine::general_purpose::STANDARD as BASE64_STANDARD, Engine as _};
use prost::Message;
use serde_json::{json, Map, Value};
use zcash_address::{
    unified::{self, Container},
    ConversionError, ToAddress, TryFromAddress, ZcashAddress,
};
use zcash_client_backend::{
    data_api::BlockMetadata,
    proto::compact_formats::CompactBlock,
    scanning::{scan_block, ScanBlockError, ScanningKeys, SpendIdentifiers},
};
use zcash_keys::keys::transparent::{AccountPrivKey, IncomingViewingKey, NonHardenedChildIndex};
use zcash_keys::{
    address::{Address, UnifiedAddress},
    encoding::{
        decode_extended_full_viewing_key, decode_extended_spending_key,
        encode_extended_spending_key, encode_payment_address,
    },
    keys::{ReceiverRequirement, UnifiedAddressRequest, UnifiedFullViewingKey, UnifiedSpendingKey},
};
use zcash_primitives::transaction::{Transaction, TxVersion};
use zcash_protocol::{
    consensus::{
        BranchId, MainNetwork, Network, NetworkConstants, NetworkType, NetworkUpgrade, Parameters,
        TestNetwork,
    },
    value::{COIN, MAX_MONEY},
};
use zcash_script::script::{self, Evaluable};
use zcash_transparent::address::TransparentAddress;
use zip32::{AccountId, DiversifierIndex};

const VERSION: &str = env!("CARGO_PKG_VERSION");
const FFI_RESULT_VERSION: u64 = 1;
const SCAN_INPUT_VERSION: u64 = 1;
const FFI_RESULT_VERSION_KEY: &str = "ffi_result_version";
const FFI_RESULT_STATUS_KEY: &str = "status";
const FFI_RESULT_ERROR_STATUS: &str = "error";
const FFI_RESULT_OK_STATUS: &str = "ok";

#[no_mangle]
pub extern "C" fn zcash_ffi_version() -> *mut c_char {
    ffi_guard(panic_json, || CString::new(VERSION).unwrap().into_raw())
}

#[no_mangle]
pub extern "C" fn zcash_ffi_capabilities() -> *mut c_char {
    ffi_guard(panic_json, || {
        json_success(json!({
            "capabilities": {
                "unified_address_derivation": "supported",
                "transparent_address_derivation": "supported",
                "sapling_scan": "supported",
                "equihash_solver": "supported",
                "orchard_receiver_exposure": "exposed",
                "orchard_compact_block_parsing": "parsedOnly",
                "orchard_note_discovery": ORCHARD_NOTE_DISCOVERY_STATUS,
                "transparent_transaction_build": TRANSPARENT_TX_BUILD_STATUS,
                "sapling_transaction_build": SAPLING_TX_BUILD_STATUS,
                "orchard_transaction_build": ORCHARD_TX_BUILD_STATUS,
                "ironwood_note_discovery": IRONWOOD_NOTE_DISCOVERY_STATUS,
                "ironwood_transaction_build": IRONWOOD_TX_BUILD_STATUS,
                "zip318_scheduling": IRONWOOD_TX_BUILD_STATUS,
                "zip318_engine": IRONWOOD_TX_BUILD_STATUS,
                "memo_read": "supported",
            }
        }))
    })
}

#[cfg(not(feature = "ironwood-note-discovery"))]
const IRONWOOD_NOTE_DISCOVERY_STATUS: &str = "unsupported";
#[cfg(feature = "ironwood-note-discovery")]
const IRONWOOD_NOTE_DISCOVERY_STATUS: &str = "supported";

#[cfg(not(feature = "ironwood-tx-build"))]
const IRONWOOD_TX_BUILD_STATUS: &str = "unsupported";
#[cfg(feature = "ironwood-tx-build")]
const IRONWOOD_TX_BUILD_STATUS: &str = "supported";

#[cfg(not(feature = "sapling-spend-build"))]
const SAPLING_TX_BUILD_STATUS: &str = "unsupported";
#[cfg(feature = "sapling-spend-build")]
const SAPLING_TX_BUILD_STATUS: &str = "experimental";

#[cfg(not(feature = "transparent-tx-build"))]
const TRANSPARENT_TX_BUILD_STATUS: &str = "unsupported";
#[cfg(feature = "transparent-tx-build")]
const TRANSPARENT_TX_BUILD_STATUS: &str = "experimental";

#[cfg(not(feature = "orchard-tx-build"))]
const ORCHARD_TX_BUILD_STATUS: &str = "unsupported";
#[cfg(feature = "orchard-tx-build")]
const ORCHARD_TX_BUILD_STATUS: &str = "experimental";

#[cfg(not(feature = "orchard-note-discovery"))]
const ORCHARD_NOTE_DISCOVERY_STATUS: &str = "unsupported";
#[cfg(feature = "orchard-note-discovery")]
const ORCHARD_NOTE_DISCOVERY_STATUS: &str = "experimental";

/// # Safety
///
/// `ptr` is null or an unfreed string from a `zcash_ffi_*` export.
#[no_mangle]
pub unsafe extern "C" fn zcash_ffi_free_string(ptr: *mut c_char) {
    ffi_guard(
        || (),
        || {
            if ptr.is_null() {
                return;
            }
            drop(CString::from_raw(ptr));
        },
    )
}

#[derive(Debug, Eq, PartialEq)]
enum FfiStringError {
    Null,
    MalformedUtf8,
}

fn ffi_success_value(value: Value) -> Value {
    let mut object = match value {
        Value::Object(object) => object,
        other => {
            let mut object = Map::new();
            object.insert("value".to_string(), other);
            object
        }
    };
    object.insert(
        FFI_RESULT_VERSION_KEY.to_string(),
        json!(FFI_RESULT_VERSION),
    );
    object.insert(
        FFI_RESULT_STATUS_KEY.to_string(),
        json!(FFI_RESULT_OK_STATUS),
    );
    Value::Object(object)
}

fn ffi_error_value(category: &str, msg: &str) -> Value {
    let mut object = Map::new();
    object.insert(
        FFI_RESULT_VERSION_KEY.to_string(),
        json!(FFI_RESULT_VERSION),
    );
    object.insert(
        FFI_RESULT_STATUS_KEY.to_string(),
        json!(FFI_RESULT_ERROR_STATUS),
    );
    object.insert("category".to_string(), json!(category));
    object.insert("error".to_string(), json!(msg));
    Value::Object(object)
}

fn json_success(value: Value) -> *mut c_char {
    json_value_ptr(ffi_success_value(value))
}

fn json_err(category: &str, msg: &str) -> *mut c_char {
    json_value_ptr(ffi_error_value(category, msg))
}

fn scanner_json_err(category: &str, msg: &str) -> *mut c_char {
    scanner_json_err_context(category, msg, None, None)
}

fn scanner_json_err_context(
    category: &str,
    msg: &str,
    block_index: Option<usize>,
    height: Option<u64>,
) -> *mut c_char {
    let mut v = ffi_error_value(category, msg);
    if let Some(block_index) = block_index {
        v["block_index"] = json!(block_index);
    }
    if let Some(height) = height {
        v["height"] = json!(height);
    }
    json_value_ptr(v)
}

fn json_value_ptr(value: Value) -> *mut c_char {
    CString::new(value.to_string().replace('\0', ""))
        .unwrap()
        .into_raw()
}

/// Runs the body of an export and gives `on_panic()` if it panics. A panic
/// cannot unwind out of a C function, so it aborts the process, and the app
/// with it. Every export runs its body here, so that a bug, or an input that
/// nothing checks, comes back as the export's failure value instead.
fn ffi_guard<T>(on_panic: impl FnOnce() -> T, body: impl FnOnce() -> T) -> T {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(body)).unwrap_or_else(|_| on_panic())
}

/// The failure value of an export that returns a string. The panic's own
/// message is left out: it can hold whatever the code that panicked put in it.
fn panic_json() -> *mut c_char {
    json_err("internal_panic", "the native library panicked")
}

fn c_str_to_str<'a>(ptr: *const c_char) -> Result<&'a str, FfiStringError> {
    if ptr.is_null() {
        return Err(FfiStringError::Null);
    }
    unsafe { CStr::from_ptr(ptr) }
        .to_str()
        .map_err(|_| FfiStringError::MalformedUtf8)
}

fn parse_network_label(label: &str) -> Option<Network> {
    match label {
        "main" | "mainnet" => Some(Network::MainNetwork),
        "test" | "testnet" | "regtest" => Some(Network::TestNetwork),
        _ => None,
    }
}

fn parse_network_type_label(label: &str) -> Option<NetworkType> {
    match label {
        "main" | "mainnet" => Some(NetworkType::Main),
        "test" | "testnet" => Some(NetworkType::Test),
        "regtest" => Some(NetworkType::Regtest),
        _ => None,
    }
}

fn network_type_label(net: NetworkType) -> &'static str {
    match net {
        NetworkType::Main => "mainnet",
        NetworkType::Test => "testnet",
        NetworkType::Regtest => "regtest",
    }
}

/// # Safety
///
/// `hex_ptr` is null or a C string, and `out` is null or has room for
/// `out_len` bytes.
#[no_mangle]
pub unsafe extern "C" fn zcash_ffi_hex_decode(
    hex_ptr: *const c_char,
    out: *mut u8,
    out_len: usize,
) -> i64 {
    ffi_guard(
        || -1,
        || {
            if hex_ptr.is_null() || out.is_null() {
                return -1;
            }
            let hex_str = match CStr::from_ptr(hex_ptr).to_str() {
                Ok(v) => v,
                Err(_) => return -1,
            };
            let bytes = match hex::decode(hex_str) {
                Ok(v) => v,
                Err(_) => return -1,
            };
            let n = bytes.len().min(out_len);
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), out, n);
            n as i64
        },
    )
}

#[no_mangle]
pub extern "C" fn zcash_ffi_scan_compact_blocks(
    ufvk_ptr: *const c_char,
    network_ptr: *const c_char,
    blocks_json_ptr: *const c_char,
) -> *mut c_char {
    ffi_guard(panic_json, || {
        let ufvk_str = match c_str_to_str(ufvk_ptr) {
            Ok(s) => normalize_ufvk(s),
            Err(FfiStringError::Null) => {
                return scanner_json_err("null_pointer", "null ufvk pointer")
            }
            Err(FfiStringError::MalformedUtf8) => {
                return scanner_json_err("malformed_utf8", "ufvk is not valid UTF-8")
            }
        };
        let blocks_json = match c_str_to_str(blocks_json_ptr) {
            Ok(s) => s,
            Err(FfiStringError::Null) => {
                return scanner_json_err("null_pointer", "null blocks JSON pointer")
            }
            Err(FfiStringError::MalformedUtf8) => {
                return scanner_json_err("malformed_utf8", "blocks JSON is not valid UTF-8")
            }
        };
        let parsed_json = match serde_json::from_str::<Value>(blocks_json) {
            Ok(v) => v,
            Err(_) => return scanner_json_err("invalid_json", "invalid JSON payload"),
        };
        let network_label = match c_str_to_str(network_ptr) {
            Ok(s) => s,
            Err(FfiStringError::Null) => {
                return scanner_json_err("null_pointer", "null network pointer")
            }
            Err(FfiStringError::MalformedUtf8) => {
                return scanner_json_err("malformed_utf8", "network is not valid UTF-8")
            }
        };
        let net = match parse_network_label(network_label) {
            Some(n) => n,
            None => {
                return scanner_json_err(
                    "unsupported_network",
                    "network must be 'main', 'test', or 'regtest'",
                )
            }
        };
        let net_type = match parse_network_type_label(network_label) {
            Some(t) => t,
            None => {
                return scanner_json_err(
                    "unsupported_network",
                    "network must be 'main', 'test', or 'regtest'",
                )
            }
        };
        let ufvk = match net {
            Network::MainNetwork => UnifiedFullViewingKey::decode(&MainNetwork, &ufvk_str),
            Network::TestNetwork => UnifiedFullViewingKey::decode(&TestNetwork, &ufvk_str),
        };
        let ufvk = match ufvk {
            Ok(ufvk) => ufvk,
            Err(_) => return scanner_json_err("invalid_ufvk", "invalid UFVK for network"),
        };

        match scan_compact_blocks_json(&net, net_type, ufvk, parsed_json) {
            Ok(v) => json_success(v),
            Err(e) => scanner_json_err_context(&e.category, &e.message, e.block_index, e.height),
        }
    })
}

fn normalize_ufvk(raw: &str) -> String {
    let trimmed = raw.trim();
    match trimmed.find('|') {
        Some(idx) => trimmed[..idx].to_string(),
        None => trimmed.to_string(),
    }
}

struct ScannerError {
    category: String,
    message: String,
    block_index: Option<usize>,
    height: Option<u64>,
}

impl ScannerError {
    fn new(category: &str, message: &str) -> Self {
        Self {
            category: category.to_string(),
            message: message.to_string(),
            block_index: None,
            height: None,
        }
    }

    fn at_block(mut self, block_index: usize, height: Option<u64>) -> Self {
        self.block_index = Some(block_index);
        self.height = height;
        self
    }
}

fn validate_scan_envelope(
    payload: &Value,
    net: &Network,
) -> Result<Option<(u64, u64)>, ScannerError> {
    let version = match payload.get("scan_input_version") {
        None | Some(Value::Null) => return Ok(None),
        Some(v) => v,
    };
    if version.as_u64() != Some(SCAN_INPUT_VERSION) {
        return Err(ScannerError::new(
            "unsupported_scan_input_version",
            "scan_input_version must be 1",
        ));
    }
    if let Some(network_value) = payload.get("network") {
        if !network_value.is_null() {
            let label = network_value.as_str().ok_or_else(|| {
                ScannerError::new("invalid_network", "envelope network must be a string")
            })?;
            match parse_network_label(label) {
                Some(envelope_net)
                    if std::mem::discriminant(&envelope_net) == std::mem::discriminant(net) => {}
                Some(_) => {
                    return Err(ScannerError::new(
                        "network_mismatch",
                        "envelope network does not match the scan network",
                    ))
                }
                None => {
                    return Err(ScannerError::new(
                        "unsupported_network",
                        "envelope network must be 'main', 'test', or 'regtest'",
                    ))
                }
            }
        }
    }
    match payload.get("range") {
        None | Some(Value::Null) => Ok(None),
        Some(range_value) => {
            let obj = range_value
                .as_object()
                .ok_or_else(|| ScannerError::new("invalid_range", "range must be an object"))?;
            let start = obj.get("start").and_then(Value::as_u64).ok_or_else(|| {
                ScannerError::new(
                    "invalid_range",
                    "range.start must be a non-negative integer",
                )
            })?;
            let end = obj.get("end").and_then(Value::as_u64).ok_or_else(|| {
                ScannerError::new("invalid_range", "range.end must be a non-negative integer")
            })?;
            if start > end {
                return Err(ScannerError::new(
                    "invalid_range",
                    "range.start must be less than or equal to range.end",
                ));
            }
            Ok(Some((start, end)))
        }
    }
}

/// A spend is matched by `(pool, nullifier)`, never by nullifier alone.
const SPEND_POOLS: [&str; 3] = ["sapling", "orchard", "ironwood"];
const POOL_SAPLING: usize = 0;
const POOL_ORCHARD: usize = 1;
const POOL_IRONWOOD: usize = 2;

#[cfg(any(
    feature = "orchard-note-discovery",
    feature = "ironwood-note-discovery"
))]
fn spend_pool_index(pool: &str) -> usize {
    SPEND_POOLS
        .iter()
        .position(|candidate| *candidate == pool)
        .unwrap_or(POOL_SAPLING)
}

type WatchedNullifiers = [HashSet<[u8; 32]>; 3];

fn parse_watched_nullifiers(payload: &Value) -> Result<WatchedNullifiers, ScannerError> {
    fn invalid(message: &str) -> ScannerError {
        ScannerError::new("invalid_watched_nullifiers", message)
    }

    let mut watched: WatchedNullifiers = Default::default();
    let value = match payload.get("watched_nullifiers") {
        None | Some(Value::Null) => return Ok(watched),
        Some(value) => value,
    };
    let entries = value
        .as_object()
        .ok_or_else(|| invalid("watched_nullifiers must be an object keyed by pool"))?;
    for (pool, nullifiers) in entries {
        let index = SPEND_POOLS
            .iter()
            .position(|candidate| candidate == pool)
            .ok_or_else(|| {
                invalid("watched_nullifiers keys must be 'sapling', 'orchard', or 'ironwood'")
            })?;
        let list = nullifiers
            .as_array()
            .ok_or_else(|| invalid("each watched_nullifiers pool must be an array"))?;
        for entry in list {
            let hex_str = entry
                .as_str()
                .ok_or_else(|| invalid("each watched nullifier must be a hex string"))?;
            let bytes = hex::decode(hex_str)
                .map_err(|_| invalid("each watched nullifier must be valid hex"))?;
            let nullifier = <[u8; 32]>::try_from(bytes.as_slice())
                .map_err(|_| invalid("each watched nullifier must be 32 bytes"))?;
            watched[index].insert(nullifier);
        }
    }
    Ok(watched)
}

#[cfg(any(
    feature = "orchard-note-discovery",
    feature = "ironwood-note-discovery"
))]
type PoolWitnessCollectors = (Vec<[u8; 32]>, Vec<([u8; 32], usize)>);

/// The witnesses of the notes a scan found, by note index, the witnesses it
/// was given to advance, by their caller's id, and the root of the tree
/// after the last block.
#[cfg(any(
    feature = "sapling-spend-build",
    feature = "orchard-note-discovery",
    feature = "ironwood-note-discovery"
))]
type WitnessExport = (Vec<(usize, String)>, Vec<(String, String)>, Option<String>);

/// The `tracked_witnesses` of one pool: witnesses from an earlier scan, each
/// with an id that means something to the caller only. A scan appends its
/// commitments to them, so that a range can be scanned in pieces.
fn parse_tracked_witnesses(
    payload: &Value,
    pool: &str,
) -> Result<Vec<(String, String)>, ScannerError> {
    fn invalid(message: &str) -> ScannerError {
        ScannerError::new("invalid_tracked_witnesses", message)
    }

    let value = match payload.get("tracked_witnesses") {
        None | Some(Value::Null) => return Ok(Vec::new()),
        Some(value) => value,
    };
    let pools = value
        .as_object()
        .ok_or_else(|| invalid("tracked_witnesses must be an object keyed by pool"))?;
    if pools.keys().any(|key| !SPEND_POOLS.contains(&key.as_str())) {
        return Err(invalid(
            "tracked_witnesses keys must be 'sapling', 'orchard', or 'ironwood'",
        ));
    }
    let list = match pools.get(pool) {
        None | Some(Value::Null) => return Ok(Vec::new()),
        Some(list) => list
            .as_array()
            .ok_or_else(|| invalid("each tracked_witnesses pool must be an array"))?,
    };
    let mut tracked = Vec::with_capacity(list.len());
    for entry in list {
        let id = entry
            .get("id")
            .and_then(Value::as_str)
            .ok_or_else(|| invalid("each tracked witness needs a string id"))?;
        let witness = entry
            .get("witness")
            .and_then(Value::as_str)
            .ok_or_else(|| invalid("each tracked witness needs a hex witness"))?;
        if tracked.iter().any(|(existing, _)| existing == id) {
            return Err(invalid("tracked witness ids must be unique within a pool"));
        }
        tracked.push((id.to_string(), witness.to_string()));
    }
    Ok(tracked)
}

/// The roots of the complete subtrees of 2^16 leaves of a pool's tree, from
/// the first, as a lightwalletd server reports them. A scan of no blocks
/// checks them against its prior frontier, and with them completes a tracked
/// witness that was advanced to the end of its note's subtree only.
fn parse_subtree_roots(payload: &Value, pool: &str) -> Result<Option<Vec<[u8; 32]>>, ScannerError> {
    fn invalid(message: &str) -> ScannerError {
        ScannerError::new("invalid_subtree_roots", message)
    }

    let value = match payload.get("subtree_roots") {
        None | Some(Value::Null) => return Ok(None),
        Some(value) => value,
    };
    let pools = value
        .as_object()
        .ok_or_else(|| invalid("subtree_roots must be an object keyed by pool"))?;
    if pools.keys().any(|key| !SPEND_POOLS.contains(&key.as_str())) {
        return Err(invalid(
            "subtree_roots keys must be 'sapling', 'orchard', or 'ironwood'",
        ));
    }
    let list = match pools.get(pool) {
        None | Some(Value::Null) => return Ok(None),
        Some(list) => list
            .as_array()
            .ok_or_else(|| invalid("each subtree_roots pool must be an array"))?,
    };
    let mut roots = Vec::with_capacity(list.len());
    for entry in list {
        let bytes = entry
            .as_str()
            .and_then(|root| hex::decode(root.trim()).ok())
            .and_then(|bytes| <[u8; 32]>::try_from(bytes).ok())
            .ok_or_else(|| invalid("each subtree root must be 32 bytes of hex"))?;
        roots.push(bytes);
    }
    Ok(Some(roots))
}

#[cfg(any(
    feature = "sapling-spend-build",
    feature = "orchard-note-discovery",
    feature = "ironwood-note-discovery"
))]
fn completion_error(error: witness_completion::CompletionError, frontier: &str) -> ScannerError {
    use witness_completion::CompletionError;
    match error {
        CompletionError::MissingRoots { have, need } => ScannerError::new(
            "invalid_subtree_roots",
            &format!(
                "the tree of {frontier} has {need} complete subtrees and {have} roots were given"
            ),
        ),
        CompletionError::RootMismatch => ScannerError::new(
            "subtree_root_mismatch",
            &format!("the subtree roots do not hash to the root of {frontier}"),
        ),
        CompletionError::ShardIncomplete => ScannerError::new(
            "tracked_witness_mismatch",
            "a tracked witness was not advanced to the end of its note's subtree",
        ),
        CompletionError::NotCompletable => ScannerError::new(
            "tracked_witness_mismatch",
            &format!("a tracked witness is not rooted at {frontier}"),
        ),
    }
}

/// Reads a note commitment tree from outside, such as the frontier of a
/// lightwalletd tree state. `read_commitment_tree` takes a right leaf
/// without a left one, which no tree has and on which the size of the tree
/// panics, so this refuses it.
#[cfg(any(
    feature = "sapling-spend-build",
    feature = "orchard-note-discovery",
    feature = "ironwood-note-discovery",
    feature = "orchard-tx-build",
    feature = "ironwood-tx-build"
))]
fn read_frontier<H: zcash_primitives::merkle_tree::HashSer, const DEPTH: u8>(
    bytes: &[u8],
) -> std::io::Result<incrementalmerkletree::frontier::CommitmentTree<H, DEPTH>> {
    let tree = zcash_primitives::merkle_tree::read_commitment_tree::<H, _, DEPTH>(bytes)?;
    if tree.left().is_none() && tree.right().is_some() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "the tree has a right leaf and no left one",
        ));
    }
    Ok(tree)
}

fn advanced_witnesses_json(advanced: Vec<(String, String)>) -> Value {
    Value::Array(
        advanced
            .into_iter()
            .map(|(id, witness)| json!({ "id": id, "witness": witness }))
            .collect(),
    )
}

fn scan_compact_blocks_json(
    net: &Network,
    net_type: NetworkType,
    ufvk: UnifiedFullViewingKey,
    payload: Value,
) -> Result<Value, ScannerError> {
    #[cfg(not(feature = "sapling-spend-build"))]
    let _ = net_type;
    let declared_range = validate_scan_envelope(&payload, net)?;
    let include_sapling_witnesses = payload
        .get("include_sapling_witnesses")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    #[cfg(not(feature = "sapling-spend-build"))]
    if include_sapling_witnesses {
        return Err(ScannerError::new(
            "witness_export_unavailable",
            "sapling witness export requires the sapling-spend-build build feature",
        ));
    }
    let include_orchard_witnesses = payload
        .get("include_orchard_witnesses")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    #[cfg(not(any(
        feature = "orchard-note-discovery",
        feature = "ironwood-note-discovery"
    )))]
    if include_orchard_witnesses {
        return Err(ScannerError::new(
            "witness_export_unavailable",
            "Orchard-family witness export requires the orchard-note-discovery or \
             ironwood-note-discovery build feature",
        ));
    }
    let tracked_sapling = parse_tracked_witnesses(&payload, "sapling")?;
    let tracked_orchard = parse_tracked_witnesses(&payload, "orchard")?;
    let tracked_ironwood = parse_tracked_witnesses(&payload, "ironwood")?;
    let roots_sapling = parse_subtree_roots(&payload, "sapling")?;
    let roots_orchard = parse_subtree_roots(&payload, "orchard")?;
    let roots_ironwood = parse_subtree_roots(&payload, "ironwood")?;
    if (!include_sapling_witnesses && !tracked_sapling.is_empty())
        || (!include_orchard_witnesses
            && !(tracked_orchard.is_empty() && tracked_ironwood.is_empty()))
    {
        return Err(ScannerError::new(
            "invalid_tracked_witnesses",
            "tracked witnesses of a pool need that pool's witness export",
        ));
    }
    let mut advanced_witnesses = serde_json::Map::new();
    let blocks = payload
        .get("blocks")
        .and_then(Value::as_array)
        .ok_or_else(|| ScannerError::new("invalid_json", "payload must contain a blocks array"))?;
    if roots_sapling.is_some() || roots_orchard.is_some() || roots_ironwood.is_some() {
        // A witness completed from subtree roots cannot be advanced, so the
        // roots are for the tree the scan starts from, and it ends there.
        if !blocks.is_empty() {
            return Err(ScannerError::new(
                "invalid_subtree_roots",
                "subtree roots are for a scan of no blocks",
            ));
        }
        if (!include_sapling_witnesses && roots_sapling.is_some())
            || (!include_orchard_witnesses && (roots_orchard.is_some() || roots_ironwood.is_some()))
        {
            return Err(ScannerError::new(
                "invalid_subtree_roots",
                "subtree roots of a pool need that pool's witness export",
            ));
        }
    }

    let mut watched = parse_watched_nullifiers(&payload)?;
    let mut discovered_nullifiers: [HashMap<[u8; 32], usize>; 3] = Default::default();
    let mut spends = Vec::new();

    type AccountId = u32;
    let scanning_keys: ScanningKeys<AccountId, (AccountId, zip32::Scope)> =
        ScanningKeys::from_account_ufvks(std::iter::once((0u32, ufvk)));
    let spend_ids = SpendIdentifiers::<AccountId>::empty();
    let mut prior_meta: Option<BlockMetadata> = None;
    let mut notes = Vec::new();
    let mut total_value: u64 = 0;
    let mut diagnostics = Vec::with_capacity(blocks.len());
    let mut min_height: Option<u64> = None;
    let mut max_height: Option<u64> = None;
    let mut ordered_blocks: u64 = 0;
    let mut prev_height: Option<u64> = None;
    let mut total_orchard_actions: u64 = 0;
    let mut total_ironwood_actions: u64 = 0;
    #[cfg(feature = "sapling-spend-build")]
    let mut sapling_cmu_stream: Vec<[u8; 32]> = Vec::new();
    #[cfg(feature = "sapling-spend-build")]
    // A discovered note's commitment, its position in the tree, and its
    // index among the notes. Two notes can share a commitment (a sender
    // chooses rcm), so a witness is matched to its note by position.
    let mut discovered_sapling: Vec<([u8; 32], u64, usize)> = Vec::new();
    #[cfg(any(
        feature = "orchard-note-discovery",
        feature = "ironwood-note-discovery"
    ))]
    #[allow(unused_mut)]
    let (mut orchard_cmx_stream, mut discovered_orchard): PoolWitnessCollectors =
        (Vec::new(), Vec::new());
    #[cfg(any(
        feature = "orchard-note-discovery",
        feature = "ironwood-note-discovery"
    ))]
    #[allow(unused_mut)]
    let (mut ironwood_cmx_stream, mut discovered_ironwood): PoolWitnessCollectors =
        (Vec::new(), Vec::new());

    for (block_index, block_value) in blocks.iter().enumerate() {
        let declared_height = block_value.get("height").and_then(Value::as_u64);
        if let (Some((start, end)), Some(height)) = (declared_range, declared_height) {
            if height < start || height > end {
                return Err(ScannerError::new(
                    "height_out_of_range",
                    "block height is outside the declared scan range",
                )
                .at_block(block_index, Some(height)));
            }
        }
        let encoded = compact_block_base64(block_value).ok_or_else(|| {
            ScannerError::new(
                "invalid_json",
                "block entry must be a base64 string or object with data",
            )
            .at_block(block_index, declared_height)
        })?;
        let bytes = BASE64_STANDARD.decode(encoded.as_bytes()).map_err(|_| {
            ScannerError::new("invalid_base64", "invalid compact block base64")
                .at_block(block_index, declared_height)
        })?;
        let block = CompactBlock::decode(bytes.as_slice()).map_err(|_| {
            ScannerError::new("invalid_protobuf", "invalid compact block protobuf")
                .at_block(block_index, declared_height)
        })?;
        check_compact_block_fields(&block).map_err(|message| {
            ScannerError::new("invalid_protobuf", message).at_block(block_index, declared_height)
        })?;
        let block_orchard_actions: u64 = block.vtx.iter().map(|tx| tx.actions.len() as u64).sum();
        let block_orchard_tree_size = block
            .chain_metadata
            .as_ref()
            .map(|meta| meta.orchard_commitment_tree_size);
        let block_ironwood_actions: u64 = block
            .vtx
            .iter()
            .map(|tx| tx.ironwood_actions.len() as u64)
            .sum();
        let block_ironwood_tree_size = block
            .chain_metadata
            .as_ref()
            .map(|meta| meta.ironwood_commitment_tree_size);
        #[cfg(feature = "sapling-spend-build")]
        if include_sapling_witnesses {
            for tx in &block.vtx {
                for out in &tx.outputs {
                    // 32 bytes: check_compact_block_fields refused any other length.
                    let mut cmu = [0u8; 32];
                    cmu.copy_from_slice(&out.cmu);
                    sapling_cmu_stream.push(cmu);
                }
            }
        }
        #[cfg(any(
            feature = "orchard-note-discovery",
            feature = "ironwood-note-discovery"
        ))]
        if include_orchard_witnesses {
            for tx in &block.vtx {
                for (actions, stream) in [
                    (&tx.actions, &mut orchard_cmx_stream),
                    (&tx.ironwood_actions, &mut ironwood_cmx_stream),
                ] {
                    for action in actions.iter() {
                        if action.cmx.len() != 32 {
                            return Err(ScannerError::new(
                                "invalid_protobuf",
                                "compact block has a malformed action commitment",
                            )
                            .at_block(block_index, declared_height));
                        }
                        let mut cmx = [0u8; 32];
                        cmx.copy_from_slice(&action.cmx);
                        stream.push(cmx);
                    }
                }
            }
        }
        let mut block_spends: Vec<(String, usize, usize, [u8; 32])> = Vec::new();
        if watched.iter().any(|pool| !pool.is_empty()) {
            for tx in &block.vtx {
                // Protocol byte order, the reverse of the txid an RPC or explorer displays.
                let txid = hex::encode(&tx.txid);
                for (pool, pool_nullifiers) in [
                    (
                        POOL_SAPLING,
                        tx.spends
                            .iter()
                            .map(|s| s.nf.as_slice())
                            .collect::<Vec<_>>(),
                    ),
                    (
                        POOL_ORCHARD,
                        tx.actions
                            .iter()
                            .map(|a| a.nullifier.as_slice())
                            .collect::<Vec<_>>(),
                    ),
                    (
                        POOL_IRONWOOD,
                        tx.ironwood_actions
                            .iter()
                            .map(|a| a.nullifier.as_slice())
                            .collect::<Vec<_>>(),
                    ),
                ] {
                    if watched[pool].is_empty() {
                        continue;
                    }
                    for (index, nullifier) in pool_nullifiers.into_iter().enumerate() {
                        let Ok(nullifier) = <[u8; 32]>::try_from(nullifier) else {
                            continue;
                        };
                        if watched[pool].contains(&nullifier) {
                            block_spends.push((txid.clone(), pool, index, nullifier));
                        }
                    }
                }
            }
        }
        let scanned = match net_type {
            NetworkType::Regtest => scan_block(
                &staged_regtest::params(None),
                block,
                &scanning_keys,
                &spend_ids,
                prior_meta.as_ref(),
            ),
            _ => scan_block(net, block, &scanning_keys, &spend_ids, prior_meta.as_ref()),
        }
        .map_err(|e: ScanBlockError<std::convert::Infallible>| match e {
            ScanBlockError::Scan(e) => {
                let at_height = u64::from(u32::from(e.at_height()));
                if e.is_continuity_error() {
                    ScannerError::new(
                        "chain_discontinuity",
                        "compact blocks are not a continuous ascending chain",
                    )
                    .at_block(block_index, Some(at_height))
                } else {
                    ScannerError::new("scan_error", "compact block could not be scanned")
                        .at_block(block_index, Some(at_height))
                }
            }
            ScanBlockError::AddressLookup(infallible) => match infallible {},
            _ => ScannerError::new("scan_error", "compact block could not be scanned")
                .at_block(block_index, declared_height),
        })?;
        let height = u64::from(u32::from(scanned.height()));

        let mut block_notes: u64 = 0;
        let mut block_discovered: Vec<(usize, [u8; 32], usize)> = Vec::new();
        for tx in scanned.transactions() {
            let txid = hex::encode(tx.txid().as_ref());
            for output in tx.sapling_outputs() {
                let value = output.note().value().inner();
                total_value = total_value.saturating_add(value);
                block_notes += 1;
                let nullifier_bytes = output.nf().map(|nf| nf.0);
                let nullifier = nullifier_bytes.map(hex::encode);
                let commitment_position = u64::from(output.note_commitment_tree_position());
                let note_idx = notes.len();
                if let Some(bytes) = nullifier_bytes {
                    block_discovered.push((POOL_SAPLING, bytes, note_idx));
                }
                notes.push(json!({
                    "height": height,
                    "tx": txid,
                    "output": output.index(),
                    "value": value,
                    "pool": "sapling",
                    "nullifier": nullifier,
                    "commitment_position": commitment_position,
                    "is_change": output.is_change(),
                }));
                #[cfg(feature = "sapling-spend-build")]
                if include_sapling_witnesses {
                    discovered_sapling.push((
                        output.note().cmu().to_bytes(),
                        commitment_position,
                        note_idx,
                    ));
                    let recipient = encode_payment_address(
                        zcash_address::constants::hrp_sapling_payment_address(net_type),
                        &output.note().recipient(),
                    );
                    // A note from before ZIP 212 has no rseed. Its commitment
                    // randomness was sent as it is, and rebuilds the note.
                    let (rseed, rcm) = match output.note().rseed() {
                        sapling::Rseed::AfterZip212(bytes) => (Some(hex::encode(bytes)), None),
                        sapling::Rseed::BeforeZip212(rcm) => {
                            (None, Some(hex::encode(rcm.to_bytes())))
                        }
                    };
                    if let Some(obj) = notes[note_idx].as_object_mut() {
                        obj.insert("recipient".to_string(), json!(recipient));
                        obj.insert("rseed".to_string(), json!(rseed));
                        if let Some(rcm) = rcm {
                            obj.insert("rcm".to_string(), json!(rcm));
                        }
                    }
                }
                #[cfg(not(feature = "sapling-spend-build"))]
                let _ = note_idx;
            }
            #[cfg(feature = "orchard-note-discovery")]
            for output in tx.orchard_outputs() {
                let (note, value_pool) = output.note();
                let value = note.value().inner();
                total_value = total_value.saturating_add(value);
                block_notes += 1;
                let nullifier_bytes = output.nf().map(|nf| (*nf).to_bytes());
                let nullifier = nullifier_bytes.map(hex::encode);
                let commitment_position = u64::from(output.note_commitment_tree_position());
                let note_idx = notes.len();
                let pool_label = orchard_value_pool_label(*value_pool);
                if let Some(bytes) = nullifier_bytes {
                    block_discovered.push((spend_pool_index(pool_label), bytes, note_idx));
                }
                notes.push(json!({
                    "height": height,
                    "tx": txid,
                    "output": output.index(),
                    "value": value,
                    "pool": pool_label,
                    "nullifier": nullifier,
                    "commitment_position": commitment_position,
                    "is_change": output.is_change(),
                }));
                if include_orchard_witnesses {
                    discovered_orchard.push((
                        orchard::note::ExtractedNoteCommitment::from(note.commitment()).to_bytes(),
                        note_idx,
                    ));
                    if let Some(obj) = notes[note_idx].as_object_mut() {
                        obj.insert(
                            "recipient".to_string(),
                            json!(encode_orchard_receiver_ua(net_type, &note.recipient())),
                        );
                        obj.insert(
                            "rseed".to_string(),
                            json!(hex::encode(note.rseed().as_bytes())),
                        );
                        obj.insert("rho".to_string(), json!(hex::encode(note.rho().to_bytes())));
                        obj.insert(
                            "note_version".to_string(),
                            json!(match note.version() {
                                orchard::note::NoteVersion::V2 => "v2",
                                orchard::note::NoteVersion::V3 => "v3",
                            }),
                        );
                    }
                }
            }
            #[cfg(feature = "ironwood-note-discovery")]
            for output in tx.ironwood_outputs() {
                let (note, value_pool) = output.note();
                let value = note.value().inner();
                total_value = total_value.saturating_add(value);
                block_notes += 1;
                let nullifier_bytes = output.nf().map(|nf| (*nf).to_bytes());
                let nullifier = nullifier_bytes.map(hex::encode);
                let commitment_position = u64::from(output.note_commitment_tree_position());
                let note_idx = notes.len();
                let pool_label = orchard_value_pool_label(*value_pool);
                if let Some(bytes) = nullifier_bytes {
                    block_discovered.push((spend_pool_index(pool_label), bytes, note_idx));
                }
                notes.push(json!({
                    "height": height,
                    "tx": txid,
                    "output": output.index(),
                    "value": value,
                    "pool": pool_label,
                    "nullifier": nullifier,
                    "commitment_position": commitment_position,
                    "is_change": output.is_change(),
                }));
                if include_orchard_witnesses {
                    discovered_ironwood.push((
                        orchard::note::ExtractedNoteCommitment::from(note.commitment()).to_bytes(),
                        note_idx,
                    ));
                    if let Some(obj) = notes[note_idx].as_object_mut() {
                        obj.insert(
                            "recipient".to_string(),
                            json!(encode_orchard_receiver_ua(net_type, &note.recipient())),
                        );
                        obj.insert(
                            "rseed".to_string(),
                            json!(hex::encode(note.rseed().as_bytes())),
                        );
                        obj.insert("rho".to_string(), json!(hex::encode(note.rho().to_bytes())));
                        obj.insert(
                            "note_version".to_string(),
                            json!(match note.version() {
                                orchard::note::NoteVersion::V2 => "v2",
                                orchard::note::NoteVersion::V3 => "v3",
                            }),
                        );
                    }
                }
            }
        }

        for (txid, pool, index, nullifier) in block_spends {
            spends.push(json!({
                "height": height,
                "tx": txid,
                "pool": SPEND_POOLS[pool],
                "nullifier": hex::encode(nullifier),
                "index": index,
                "note_index": discovered_nullifiers[pool].get(&nullifier),
            }));
        }
        for (pool, nullifier, note_idx) in block_discovered {
            watched[pool].insert(nullifier);
            discovered_nullifiers[pool].insert(nullifier, note_idx);
        }

        match prev_height {
            None => ordered_blocks += 1,
            Some(prev) if height > prev => ordered_blocks += 1,
            Some(_) => {}
        }
        prev_height = Some(height);
        min_height = Some(min_height.map_or(height, |m| m.min(height)));
        max_height = Some(max_height.map_or(height, |m| m.max(height)));
        total_orchard_actions = total_orchard_actions.saturating_add(block_orchard_actions);
        total_ironwood_actions = total_ironwood_actions.saturating_add(block_ironwood_actions);

        diagnostics.push(json!({
            "block_index": block_index,
            "height": height,
            "category": if block_notes > 0 { "notes_found" } else { "empty" },
            "notes": block_notes,
            "orchard_actions": block_orchard_actions,
            "orchard_commitment_tree_size": block_orchard_tree_size,
            "ironwood_actions": block_ironwood_actions,
            "ironwood_commitment_tree_size": block_ironwood_tree_size,
        }));

        prior_meta = Some(scanned.to_block_metadata());
    }

    let scanned_height_range = match (min_height, max_height) {
        (Some(start), Some(end)) => json!({ "start": start, "end": end }),
        _ => Value::Null,
    };

    #[cfg(feature = "sapling-spend-build")]
    let sapling_anchor = if include_sapling_witnesses {
        use sapling::CommitmentTree;
        let initial_tree = match payload
            .get("prior_sapling_frontier")
            .and_then(Value::as_str)
        {
            Some(hex_str) => {
                let bytes = hex::decode(hex_str.trim()).map_err(|_| {
                    ScannerError::new(
                        "invalid_prior_frontier",
                        "prior_sapling_frontier is not valid hex",
                    )
                })?;
                let tree: CommitmentTree = read_frontier(&bytes).map_err(|_| {
                    ScannerError::new(
                        "invalid_prior_frontier",
                        "prior_sapling_frontier is not a valid Sapling commitment tree",
                    )
                })?;
                tree
            }
            None => CommitmentTree::empty(),
        };
        let (witnesses, advanced, anchor) = build_sapling_witnesses(
            initial_tree,
            &sapling_cmu_stream,
            &discovered_sapling,
            &tracked_sapling,
            roots_sapling.as_deref(),
        )?;
        for (idx, witness_hex) in witnesses {
            if let Some(obj) = notes[idx].as_object_mut() {
                obj.insert("witness".to_string(), json!(witness_hex));
            }
        }
        advanced_witnesses.insert("sapling".to_string(), advanced_witnesses_json(advanced));
        anchor.map_or(Value::Null, Value::from)
    } else {
        Value::Null
    };
    #[cfg(not(feature = "sapling-spend-build"))]
    let sapling_anchor = Value::Null;

    #[cfg(any(
        feature = "orchard-note-discovery",
        feature = "ironwood-note-discovery"
    ))]
    let (orchard_anchor, ironwood_anchor) = if include_orchard_witnesses {
        let mut anchors = Vec::with_capacity(2);
        for (pool, frontier_field, stream, discovered, tracked, roots) in [
            (
                "orchard",
                "prior_orchard_frontier",
                &orchard_cmx_stream,
                &discovered_orchard,
                &tracked_orchard,
                &roots_orchard,
            ),
            (
                "ironwood",
                "prior_ironwood_frontier",
                &ironwood_cmx_stream,
                &discovered_ironwood,
                &tracked_ironwood,
                &roots_ironwood,
            ),
        ] {
            let prior = payload.get(frontier_field).and_then(Value::as_str);
            let (witnesses, advanced, anchor) = build_orchard_family_witnesses(
                prior,
                frontier_field,
                stream,
                discovered,
                tracked,
                roots.as_deref(),
            )?;
            for (idx, witness_hex) in witnesses {
                if let Some(obj) = notes[idx].as_object_mut() {
                    obj.insert("witness".to_string(), json!(witness_hex));
                }
            }
            advanced_witnesses.insert(pool.to_string(), advanced_witnesses_json(advanced));
            anchors.push(anchor.map_or(Value::Null, Value::from));
        }
        let ironwood = anchors.pop().expect("two anchors");
        let orchard = anchors.pop().expect("two anchors");
        (orchard, ironwood)
    } else {
        (Value::Null, Value::Null)
    };
    #[cfg(not(any(
        feature = "orchard-note-discovery",
        feature = "ironwood-note-discovery"
    )))]
    let (orchard_anchor, ironwood_anchor) = (Value::Null, Value::Null);

    Ok(json!({
        "scanned_blocks": blocks.len(),
        "discovered_notes": notes.len(),
        "total_value": total_value,
        "notes": notes,
        "spends": spends,
        "scanned_height_range": scanned_height_range,
        "ordered_blocks": ordered_blocks,
        "diagnostics": diagnostics,
        "orchard_actions": total_orchard_actions,
        "ironwood_actions": total_ironwood_actions,
        "sapling_anchor": sapling_anchor,
        "orchard_anchor": orchard_anchor,
        "ironwood_anchor": ironwood_anchor,
        "advanced_witnesses": advanced_witnesses,
    }))
}

/// ZIP 229: Ironwood shares the Orchard receiver and address encoding.
#[cfg(any(
    feature = "orchard-note-discovery",
    feature = "ironwood-note-discovery"
))]
fn encode_orchard_receiver_ua(network: NetworkType, recipient: &orchard::Address) -> String {
    use zcash_address::unified::{Encoding, Receiver, Revision, Uitem};
    zcash_address::unified::Address::try_from_items(
        Revision::R0,
        vec![Uitem::Data(Receiver::Orchard(
            recipient.to_raw_address_bytes(),
        ))],
    )
    .expect("a single Orchard receiver is a valid Unified Address")
    .encode(&network)
}

#[cfg(any(
    feature = "orchard-note-discovery",
    feature = "ironwood-note-discovery"
))]
fn build_orchard_family_witnesses(
    prior_frontier: Option<&str>,
    frontier_field: &str,
    cmx_stream: &[[u8; 32]],
    discovered: &[([u8; 32], usize)],
    carried: &[(String, String)],
    subtree_roots: Option<&[[u8; 32]]>,
) -> Result<WitnessExport, ScannerError> {
    use incrementalmerkletree::witness::IncrementalWitness;
    use orchard::tree::MerkleHashOrchard;
    use zcash_primitives::merkle_tree::{
        read_commitment_tree, read_incremental_witness, write_incremental_witness,
    };

    const DEPTH: u8 = orchard::NOTE_COMMITMENT_TREE_DEPTH as u8;
    const EMPTY_TREE: [u8; 3] = [0, 0, 0];

    fn witness_err() -> ScannerError {
        ScannerError::new(
            "witness_build_failed",
            "could not build an Orchard-family note-commitment witness",
        )
    }

    let mut tree = match prior_frontier {
        Some(hex_str) => {
            let bytes = hex::decode(hex_str.trim()).map_err(|_| {
                ScannerError::new(
                    "invalid_prior_frontier",
                    &format!("{frontier_field} is not valid hex"),
                )
            })?;
            read_frontier::<MerkleHashOrchard, DEPTH>(&bytes).map_err(|_| {
                ScannerError::new(
                    "invalid_prior_frontier",
                    &format!("{frontier_field} is not a valid note commitment tree"),
                )
            })?
        }
        None => read_commitment_tree::<MerkleHashOrchard, _, DEPTH>(&EMPTY_TREE[..])
            .map_err(|_| witness_err())?,
    };

    let shards = subtree_roots
        .map(|roots| {
            let roots = roots
                .iter()
                .map(|root| Option::<MerkleHashOrchard>::from(MerkleHashOrchard::from_bytes(root)))
                .collect::<Option<Vec<_>>>()
                .ok_or_else(|| {
                    ScannerError::new(
                        "invalid_subtree_roots",
                        "a subtree root is not a note commitment tree node",
                    )
                })?;
            witness_completion::Shards::at_anchor(&tree, &roots, witness_completion::SHARD_HEIGHT)
                .map_err(|error| completion_error(error, frontier_field))
        })
        .transpose()?;

    // A witness from an earlier scan continues here only if that scan ended
    // on the tree this one starts from, or on the end of its note's subtree
    // when the roots of the subtrees after it are given.
    let mut advancing: Vec<IncrementalWitness<MerkleHashOrchard, DEPTH>> =
        Vec::with_capacity(carried.len());
    for (_, witness_hex) in carried {
        let mut witness: IncrementalWitness<MerkleHashOrchard, DEPTH> =
            hex::decode(witness_hex.trim())
                .ok()
                .and_then(|bytes| read_incremental_witness(&bytes[..]).ok())
                .ok_or_else(|| {
                    ScannerError::new(
                        "invalid_tracked_witnesses",
                        "a tracked witness is not a valid note commitment witness",
                    )
                })?;
        if witness.root() != tree.root() {
            witness = match &shards {
                Some(shards) => shards
                    .complete(&witness)
                    .map_err(|error| completion_error(error, frontier_field))?,
                None => {
                    return Err(ScannerError::new(
                        "tracked_witness_mismatch",
                        &format!("a tracked witness is not rooted at {frontier_field}"),
                    ))
                }
            };
        }
        advancing.push(witness);
    }

    let mut tracked = Vec::with_capacity(discovered.len());
    for cmx in cmx_stream {
        let leaf = Option::<MerkleHashOrchard>::from(MerkleHashOrchard::from_bytes(cmx))
            .ok_or_else(witness_err)?;
        for witness in advancing.iter_mut() {
            IncrementalWitness::append(witness, leaf).map_err(|_| witness_err())?;
        }
        for (_, witness) in tracked.iter_mut() {
            IncrementalWitness::append(witness, leaf).map_err(|_| witness_err())?;
        }
        tree.append(leaf).map_err(|_| witness_err())?;
        if let Some((_, idx)) = discovered
            .iter()
            .find(|(discovered_cmx, _)| discovered_cmx == cmx)
        {
            let witness = IncrementalWitness::from_tree(tree.clone()).ok_or_else(witness_err)?;
            tracked.push((*idx, witness));
        }
    }

    let anchor = if tree.size() == 0 {
        None
    } else {
        Some(hex::encode(tree.root().to_bytes()))
    };
    let mut out = Vec::with_capacity(tracked.len());
    for (idx, witness) in &tracked {
        let mut buf = Vec::new();
        write_incremental_witness(witness, &mut buf).map_err(|_| witness_err())?;
        out.push((*idx, hex::encode(buf)));
    }
    let mut advanced = Vec::with_capacity(advancing.len());
    for ((id, _), witness) in carried.iter().zip(&advancing) {
        let mut buf = Vec::new();
        write_incremental_witness(witness, &mut buf).map_err(|_| witness_err())?;
        advanced.push((id.clone(), hex::encode(buf)));
    }
    Ok((out, advanced, anchor))
}

#[cfg(feature = "sapling-spend-build")]
fn build_sapling_witnesses(
    mut tree: sapling::CommitmentTree,
    cmu_stream: &[[u8; 32]],
    discovered: &[([u8; 32], u64, usize)],
    carried: &[(String, String)],
    subtree_roots: Option<&[[u8; 32]]>,
) -> Result<WitnessExport, ScannerError> {
    use sapling::{IncrementalWitness, Node};
    use zcash_primitives::merkle_tree::{read_incremental_witness, write_incremental_witness};

    fn witness_err() -> ScannerError {
        ScannerError::new(
            "witness_build_failed",
            "could not build a Sapling note-commitment witness",
        )
    }

    let shards = subtree_roots
        .map(|roots| {
            let roots = roots
                .iter()
                .map(|root| Option::<Node>::from(Node::from_bytes(*root)))
                .collect::<Option<Vec<_>>>()
                .ok_or_else(|| {
                    ScannerError::new(
                        "invalid_subtree_roots",
                        "a subtree root is not a Sapling note commitment tree node",
                    )
                })?;
            witness_completion::Shards::at_anchor(&tree, &roots, witness_completion::SHARD_HEIGHT)
                .map_err(|error| completion_error(error, "prior_sapling_frontier"))
        })
        .transpose()?;

    // A witness from an earlier scan continues here only if that scan ended
    // on the tree this one starts from, or on the end of its note's subtree
    // when the roots of the subtrees after it are given.
    let mut advancing: Vec<IncrementalWitness> = Vec::with_capacity(carried.len());
    for (_, witness_hex) in carried {
        let mut witness: IncrementalWitness = hex::decode(witness_hex.trim())
            .ok()
            .and_then(|bytes| read_incremental_witness(&bytes[..]).ok())
            .ok_or_else(|| {
                ScannerError::new(
                    "invalid_tracked_witnesses",
                    "a tracked witness is not a valid Sapling witness",
                )
            })?;
        if witness.root() != tree.root() {
            witness = match &shards {
                Some(shards) => shards
                    .complete(&witness)
                    .map_err(|error| completion_error(error, "prior_sapling_frontier"))?,
                None => {
                    return Err(ScannerError::new(
                        "tracked_witness_mismatch",
                        "a tracked witness is not rooted at prior_sapling_frontier",
                    ))
                }
            };
        }
        advancing.push(witness);
    }

    let mut tracked: Vec<(usize, IncrementalWitness)> = Vec::with_capacity(discovered.len());

    for cmu in cmu_stream {
        let node = Option::<Node>::from(Node::from_bytes(*cmu)).ok_or_else(witness_err)?;
        for witness in advancing.iter_mut() {
            witness.append(node).map_err(|_| witness_err())?;
        }
        for (_, witness) in tracked.iter_mut() {
            witness.append(node).map_err(|_| witness_err())?;
        }
        let position = tree.size() as u64;
        tree.append(node).map_err(|_| witness_err())?;
        if let Some((discovered_cmu, _, idx)) = discovered
            .iter()
            .find(|(_, discovered_position, _)| *discovered_position == position)
        {
            if discovered_cmu != cmu {
                return Err(ScannerError::new(
                    "witness_position_mismatch",
                    "a discovered Sapling note is not at its position in the tree \
                     the scan built from prior_sapling_frontier",
                ));
            }
            let witness = IncrementalWitness::from_tree(tree.clone()).ok_or_else(witness_err)?;
            tracked.push((*idx, witness));
        }
    }
    if tracked.len() != discovered.len() {
        return Err(ScannerError::new(
            "witness_position_mismatch",
            "a discovered Sapling note's position is outside the tree the scan \
             built from prior_sapling_frontier",
        ));
    }

    let anchor = if tree.size() == 0 {
        None
    } else {
        Some(hex::encode(tree.root().to_bytes()))
    };

    let mut out = Vec::with_capacity(tracked.len());
    for (idx, witness) in &tracked {
        let mut buf = Vec::new();
        write_incremental_witness(witness, &mut buf).map_err(|_| witness_err())?;
        out.push((*idx, hex::encode(buf)));
    }
    let mut advanced = Vec::with_capacity(advancing.len());
    for ((id, _), witness) in carried.iter().zip(&advancing) {
        let mut buf = Vec::new();
        write_incremental_witness(witness, &mut buf).map_err(|_| witness_err())?;
        advanced.push((id.clone(), hex::encode(buf)));
    }
    Ok((out, advanced, anchor))
}

fn compact_block_base64(block_value: &Value) -> Option<&str> {
    block_value.as_str().or_else(|| {
        block_value
            .get("data")
            .or_else(|| block_value.get("block"))
            .or_else(|| block_value.get("compactBlock"))
            .and_then(Value::as_str)
    })
}

/// Refuses the fields of a compact block that the scanner reads without
/// checking them, and panics on when they are malformed. The parent hash is
/// read only to chain a block to the one before it in the same scan, but
/// every block has one, the genesis block too, and the wallet refuses a
/// block without one before it scans.
fn check_compact_block_fields(block: &CompactBlock) -> Result<(), &'static str> {
    if block.height > u64::from(u32::MAX) {
        return Err("compact block height is above the largest block height");
    }
    if block.hash.len() != 32 {
        return Err("compact block has a malformed block hash");
    }
    if block.prev_hash.len() != 32 {
        return Err("compact block has a malformed parent block hash");
    }
    for tx in &block.vtx {
        if tx.txid.len() != 32 {
            return Err("compact block has a malformed transaction id");
        }
        if tx.index > u64::from(u16::MAX) {
            return Err("compact block has a transaction index above 65535");
        }
        if tx.outputs.iter().any(|out| out.cmu.len() != 32) {
            return Err("compact block has a malformed Sapling output commitment");
        }
    }
    Ok(())
}

/// A placeholder.
#[no_mangle]
pub extern "C" fn zcash_ffi_estimate_scan_work(tx_count: u32) -> u32 {
    ffi_guard(|| 0, || tx_count.saturating_mul(2))
}

/// # Safety
///
/// `header_ptr` is null or points to `header_len` readable bytes.
#[no_mangle]
pub unsafe extern "C" fn zcash_ffi_solve_equihash(
    header_ptr: *const u8,
    header_len: usize,
) -> *mut c_char {
    ffi_guard(panic_json, || {
        if header_ptr.is_null() {
            return json_err("null_pointer", "null header pointer");
        }
        let header = std::slice::from_raw_parts(header_ptr, header_len);

        let mut counter: u64 = 0;
        const MAX_TRIES: u64 = 1_000_000;
        let solutions = equihash::tromp::solve_200_9::<32>(header, || {
            if counter >= MAX_TRIES {
                return None;
            }
            let mut nonce = [0u8; 32];
            nonce[..8].copy_from_slice(&counter.to_le_bytes());
            counter += 1;
            Some(nonce)
        });

        if solutions.is_empty() {
            return json_err(
                "solver_exhausted",
                "no equihash solution found within nonce budget",
            );
        }

        let matched = counter.saturating_sub(1);
        let mut nonce_bytes = [0u8; 32];
        nonce_bytes[..8].copy_from_slice(&matched.to_le_bytes());

        json_success(json!({
            "nonce": hex::encode(nonce_bytes),
            "solution": hex::encode(&solutions[0]),
        }))
    })
}

pub const ADDR_TYPE_UNKNOWN: i32 = 0;
pub const ADDR_TYPE_TRANSPARENT: i32 = 1;
pub const ADDR_TYPE_SAPLING: i32 = 2;
pub const ADDR_TYPE_UNIFIED: i32 = 3;

#[derive(Debug)]
struct DecodedAddress {
    network: NetworkType,
    receiver_type: &'static str,
    pool: &'static str,
    transparent_kind: Option<&'static str>,
    has_sprout: bool,
    has_orchard: bool,
    has_sapling: bool,
    has_transparent: bool,
    unknown_receivers: usize,
    total_receivers: usize,
    unified: Option<UnifiedMetadata>,
}

#[derive(Debug)]
struct UnifiedReceiverInventory {
    network: NetworkType,
    receivers: Vec<UnifiedReceiverInventoryEntry>,
    metadata: UnifiedMetadata,
}

/// ZIP 316 Revision 2 metadata; the parser has already rejected unknown
/// MUST-understand items.
#[derive(Debug)]
struct UnifiedMetadata {
    revision: unified::Revision,
    expiry_height: Option<u32>,
    expiry_time: Option<u64>,
}

impl UnifiedMetadata {
    fn of(data: &unified::Address) -> Self {
        let mut expiry_height = None;
        let mut expiry_time = None;
        for item in data.items_as_parsed() {
            match item {
                unified::Uitem::Metadata(unified::MetadataItem::ExpiryHeight(h)) => {
                    expiry_height = Some(*h)
                }
                unified::Uitem::Metadata(unified::MetadataItem::ExpiryTime(t)) => {
                    expiry_time = Some(*t)
                }
                _ => {}
            }
        }
        Self {
            revision: data.revision(),
            expiry_height,
            expiry_time,
        }
    }

    fn insert_into(metadata: Option<&Self>, object: &mut Value) {
        let object = object.as_object_mut().expect("address JSON is an object");
        object.insert(
            "unified_revision".to_string(),
            json!(metadata.map(|m| match m.revision {
                unified::Revision::R0 => "r0",
                unified::Revision::R2 => "r2",
            })),
        );
        object.insert(
            "expiry_height".to_string(),
            json!(metadata.and_then(|m| m.expiry_height)),
        );
        object.insert(
            "expiry_time".to_string(),
            json!(metadata.and_then(|m| m.expiry_time)),
        );
    }
}

#[derive(Debug)]
struct UnifiedReceiverInventoryEntry {
    index: usize,
    kind: &'static str,
    pool: &'static str,
    address: Option<String>,
}

#[derive(Debug)]
struct TransparentAddressClassification {
    network: NetworkType,
    address: TransparentAddress,
}

#[derive(Debug)]
struct TransparentClassification {
    network: Option<NetworkType>,
    input_type: &'static str,
    kind: &'static str,
    pool: &'static str,
    is_standard: bool,
    is_transparent: bool,
    script_size: usize,
}

impl TransparentClassification {
    fn from_transparent_address(
        network: Option<NetworkType>,
        input_type: &'static str,
        address: TransparentAddress,
    ) -> Self {
        let kind = match address {
            TransparentAddress::PublicKeyHash(_) => "p2pkh",
            TransparentAddress::ScriptHash(_) => "p2sh",
        };

        Self {
            network,
            input_type,
            kind,
            pool: "transparent",
            is_standard: true,
            is_transparent: true,
            script_size: address.script().to_bytes().len(),
        }
    }

    fn non_standard_script(script_size: usize) -> Self {
        Self {
            network: None,
            input_type: "script",
            kind: "non_standard",
            pool: "unknown",
            is_standard: false,
            is_transparent: false,
            script_size,
        }
    }

    fn into_json(self) -> Value {
        let mut object = Map::new();
        if let Some(network) = self.network {
            object.insert("network".to_string(), json!(network_type_label(network)));
        }
        object.insert("input_type".to_string(), json!(self.input_type));
        object.insert("kind".to_string(), json!(self.kind));
        object.insert("pool".to_string(), json!(self.pool));
        object.insert("standard".to_string(), json!(self.is_standard));
        object.insert("transparent".to_string(), json!(self.is_transparent));
        object.insert("script_size".to_string(), json!(self.script_size));
        Value::Object(object)
    }
}

impl TryFromAddress for TransparentAddressClassification {
    type Error = &'static str;

    fn try_from_sprout(
        _net: NetworkType,
        _data: [u8; 64],
    ) -> Result<Self, ConversionError<Self::Error>> {
        Err(ConversionError::User("not_transparent_address"))
    }

    fn try_from_sapling(
        _net: NetworkType,
        _data: [u8; 43],
    ) -> Result<Self, ConversionError<Self::Error>> {
        Err(ConversionError::User("not_transparent_address"))
    }

    fn try_from_unified(
        _net: NetworkType,
        _data: unified::Address,
    ) -> Result<Self, ConversionError<Self::Error>> {
        Err(ConversionError::User("not_transparent_address"))
    }

    fn try_from_transparent_p2pkh(
        net: NetworkType,
        data: [u8; 20],
    ) -> Result<Self, ConversionError<Self::Error>> {
        Ok(Self {
            network: net,
            address: TransparentAddress::PublicKeyHash(data),
        })
    }

    fn try_from_transparent_p2sh(
        net: NetworkType,
        data: [u8; 20],
    ) -> Result<Self, ConversionError<Self::Error>> {
        Ok(Self {
            network: net,
            address: TransparentAddress::ScriptHash(data),
        })
    }

    fn try_from_tex(
        _net: NetworkType,
        _data: [u8; 20],
    ) -> Result<Self, ConversionError<Self::Error>> {
        Err(ConversionError::User("not_transparent_address"))
    }
}

impl UnifiedReceiverInventory {
    fn into_json(self) -> Value {
        let metadata = self.metadata;
        let mut orchard = 0usize;
        let mut sapling = 0usize;
        let mut transparent = 0usize;
        let mut p2pkh = 0usize;
        let mut p2sh = 0usize;
        let mut unknown = 0usize;

        for receiver in &self.receivers {
            match receiver.kind {
                "orchard" => orchard += 1,
                "sapling" => sapling += 1,
                "p2pkh" => {
                    transparent += 1;
                    p2pkh += 1;
                }
                "p2sh" => {
                    transparent += 1;
                    p2sh += 1;
                }
                "unknown" => unknown += 1,
                _ => {}
            }
        }

        let mut object = json!({
            "network": network_type_label(self.network),
            "address_type": "unified",
            "receiver_count": self.receivers.len(),
            "receivers": self.receivers.into_iter().map(|receiver| {
                json!({
                    "index": receiver.index,
                    "kind": receiver.kind,
                    "pool": receiver.pool,
                    "address": receiver.address,
                })
            }).collect::<Vec<_>>(),
            "counts": {
                "orchard": orchard,
                "sapling": sapling,
                "transparent": transparent,
                "p2pkh": p2pkh,
                "p2sh": p2sh,
                "unknown": unknown,
                "total": orchard + sapling + transparent + unknown,
            }
        });
        UnifiedMetadata::insert_into(Some(&metadata), &mut object);
        object
    }
}

impl TryFromAddress for UnifiedReceiverInventory {
    type Error = &'static str;

    fn try_from_sprout(
        _net: NetworkType,
        _data: [u8; 64],
    ) -> Result<Self, ConversionError<Self::Error>> {
        Err(ConversionError::User("not_unified_address"))
    }

    fn try_from_sapling(
        _net: NetworkType,
        _data: [u8; 43],
    ) -> Result<Self, ConversionError<Self::Error>> {
        Err(ConversionError::User("not_unified_address"))
    }

    fn try_from_unified(
        net: NetworkType,
        data: unified::Address,
    ) -> Result<Self, ConversionError<Self::Error>> {
        let receivers = data
            .items_as_parsed()
            .iter()
            .filter_map(|item| match item {
                unified::Uitem::Data(receiver) => Some(receiver),
                unified::Uitem::Metadata(_) => None,
            })
            .enumerate()
            .map(|(index, receiver)| {
                let (kind, pool, address) = match receiver {
                    unified::Receiver::Orchard(_) => ("orchard", "orchard", None),
                    unified::Receiver::Sapling(data) => (
                        "sapling",
                        "sapling",
                        Some(ZcashAddress::from_sapling(net, *data).encode()),
                    ),
                    unified::Receiver::P2pkh(data) => (
                        "p2pkh",
                        "transparent",
                        Some(ZcashAddress::from_transparent_p2pkh(net, *data).encode()),
                    ),
                    unified::Receiver::P2sh(data) => (
                        "p2sh",
                        "transparent",
                        Some(ZcashAddress::from_transparent_p2sh(net, *data).encode()),
                    ),
                    unified::Receiver::PqP2sh(_) | unified::Receiver::Unknown { .. } => {
                        ("unknown", "unknown", None)
                    }
                };
                UnifiedReceiverInventoryEntry {
                    index,
                    kind,
                    pool,
                    address,
                }
            })
            .collect();

        Ok(Self {
            network: net,
            receivers,
            metadata: UnifiedMetadata::of(&data),
        })
    }

    fn try_from_transparent_p2pkh(
        _net: NetworkType,
        _data: [u8; 20],
    ) -> Result<Self, ConversionError<Self::Error>> {
        Err(ConversionError::User("not_unified_address"))
    }

    fn try_from_transparent_p2sh(
        _net: NetworkType,
        _data: [u8; 20],
    ) -> Result<Self, ConversionError<Self::Error>> {
        Err(ConversionError::User("not_unified_address"))
    }

    fn try_from_tex(
        _net: NetworkType,
        _data: [u8; 20],
    ) -> Result<Self, ConversionError<Self::Error>> {
        Err(ConversionError::User("not_unified_address"))
    }
}

impl DecodedAddress {
    fn single(
        network: NetworkType,
        receiver_type: &'static str,
        pool: &'static str,
        transparent_kind: Option<&'static str>,
    ) -> Self {
        Self {
            network,
            receiver_type,
            pool,
            transparent_kind,
            has_sprout: receiver_type == "sprout",
            has_orchard: receiver_type == "orchard",
            has_sapling: receiver_type == "sapling",
            has_transparent: pool == "transparent",
            unknown_receivers: 0,
            total_receivers: 1,
            unified: None,
        }
    }

    fn into_json(self) -> Value {
        let mut object = json!({
            "network": network_type_label(self.network),
            "receiver_type": self.receiver_type,
            "pool": self.pool,
            "receivers": {
                "sprout": self.has_sprout,
                "orchard": self.has_orchard,
                "sapling": self.has_sapling,
                "transparent": self.has_transparent,
                "transparent_kind": self.transparent_kind,
                "unknown": self.unknown_receivers,
                "total": self.total_receivers,
            }
        });
        UnifiedMetadata::insert_into(self.unified.as_ref(), &mut object);
        object
    }
}

impl TryFromAddress for DecodedAddress {
    type Error = &'static str;

    fn try_from_sprout(
        net: NetworkType,
        _data: [u8; 64],
    ) -> Result<Self, ConversionError<Self::Error>> {
        Ok(Self::single(net, "sprout", "sprout", None))
    }

    fn try_from_sapling(
        net: NetworkType,
        _data: [u8; 43],
    ) -> Result<Self, ConversionError<Self::Error>> {
        Ok(Self::single(net, "sapling", "sapling", None))
    }

    fn try_from_unified(
        net: NetworkType,
        data: unified::Address,
    ) -> Result<Self, ConversionError<Self::Error>> {
        let mut has_orchard = false;
        let mut has_sapling = false;
        let mut transparent_kind = None;
        let mut unknown_receivers = 0usize;
        let mut total_receivers = 0usize;

        for item in data.items_as_parsed() {
            let unified::Uitem::Data(receiver) = item else {
                continue;
            };
            total_receivers += 1;
            match receiver {
                unified::Receiver::Orchard(_) => has_orchard = true,
                unified::Receiver::Sapling(_) => has_sapling = true,
                unified::Receiver::P2pkh(_) => transparent_kind = Some("p2pkh"),
                unified::Receiver::P2sh(_) => transparent_kind = Some("p2sh"),
                unified::Receiver::PqP2sh(_) | unified::Receiver::Unknown { .. } => {
                    unknown_receivers += 1
                }
            }
        }

        let has_transparent = transparent_kind.is_some();
        let known_pool_count =
            usize::from(has_orchard) + usize::from(has_sapling) + usize::from(has_transparent);
        let pool = if known_pool_count == 1 && unknown_receivers == 0 {
            if has_orchard {
                "orchard"
            } else if has_sapling {
                "sapling"
            } else {
                "transparent"
            }
        } else {
            "mixed"
        };

        Ok(Self {
            network: net,
            receiver_type: "unified",
            pool,
            transparent_kind,
            has_sprout: false,
            has_orchard,
            has_sapling,
            has_transparent,
            unknown_receivers,
            total_receivers,
            unified: Some(UnifiedMetadata::of(&data)),
        })
    }

    fn try_from_transparent_p2pkh(
        net: NetworkType,
        _data: [u8; 20],
    ) -> Result<Self, ConversionError<Self::Error>> {
        Ok(Self::single(net, "p2pkh", "transparent", Some("p2pkh")))
    }

    fn try_from_transparent_p2sh(
        net: NetworkType,
        _data: [u8; 20],
    ) -> Result<Self, ConversionError<Self::Error>> {
        Ok(Self::single(net, "p2sh", "transparent", Some("p2sh")))
    }

    fn try_from_tex(
        net: NetworkType,
        _data: [u8; 20],
    ) -> Result<Self, ConversionError<Self::Error>> {
        Ok(Self::single(net, "tex", "transparent", Some("tex")))
    }
}

fn classify_zaddr(s: &str) -> i32 {
    let Ok(zaddr) = s.parse::<ZcashAddress>() else {
        return ADDR_TYPE_UNKNOWN;
    };
    let addr = Address::decode(&MainNetwork, s).or_else(|| Address::decode(&TestNetwork, s));
    match addr {
        Some(Address::Transparent(_)) => ADDR_TYPE_TRANSPARENT,
        Some(Address::Sapling(_)) => ADDR_TYPE_SAPLING,
        Some(Address::Unified(_)) => ADDR_TYPE_UNIFIED,
        _ => {
            if zaddr.is_transparent_only() {
                ADDR_TYPE_TRANSPARENT
            } else {
                ADDR_TYPE_UNKNOWN
            }
        }
    }
}

#[no_mangle]
pub extern "C" fn zcash_ffi_decode_address(
    addr_ptr: *const c_char,
    network_ptr: *const c_char,
) -> *mut c_char {
    ffi_guard(panic_json, || {
        let addr_str = match c_str_to_str(addr_ptr) {
            Ok(s) => s,
            Err(FfiStringError::Null) => return json_err("null_pointer", "null address pointer"),
            Err(FfiStringError::MalformedUtf8) => {
                return json_err("malformed_utf8", "address is not valid UTF-8")
            }
        };
        let network_label = match c_str_to_str(network_ptr) {
            Ok(s) => s,
            Err(FfiStringError::Null) => return json_err("null_pointer", "null network pointer"),
            Err(FfiStringError::MalformedUtf8) => {
                return json_err("malformed_utf8", "network is not valid UTF-8")
            }
        };
        let expected_network = match parse_network_type_label(network_label) {
            Some(n) => n,
            None => {
                return json_err(
                    "unsupported_network",
                    "network must be 'main', 'test', or 'regtest'",
                )
            }
        };

        let zaddr = match ZcashAddress::try_from_encoded(addr_str) {
            Ok(zaddr) => zaddr,
            Err(_) => return json_err("invalid_address", "invalid Zcash address"),
        };

        match zaddr.convert_if_network::<DecodedAddress>(expected_network) {
            Ok(decoded) => json_success(decoded.into_json()),
            Err(ConversionError::IncorrectNetwork { .. }) => {
                json_err("wrong_network", "address is not valid for expected network")
            }
            Err(ConversionError::Unsupported(_)) => {
                json_err("unsupported_address", "address type is unsupported")
            }
            Err(ConversionError::User(_)) => json_err("invalid_address", "invalid Zcash address"),
        }
    })
}

#[no_mangle]
pub extern "C" fn zcash_ffi_unified_address_receivers(
    addr_ptr: *const c_char,
    network_ptr: *const c_char,
) -> *mut c_char {
    ffi_guard(panic_json, || {
        let addr_str = match c_str_to_str(addr_ptr) {
            Ok(s) => s,
            Err(FfiStringError::Null) => return json_err("null_pointer", "null address pointer"),
            Err(FfiStringError::MalformedUtf8) => {
                return json_err("malformed_utf8", "address is not valid UTF-8")
            }
        };
        let network_label = match c_str_to_str(network_ptr) {
            Ok(s) => s,
            Err(FfiStringError::Null) => return json_err("null_pointer", "null network pointer"),
            Err(FfiStringError::MalformedUtf8) => {
                return json_err("malformed_utf8", "network is not valid UTF-8")
            }
        };
        let expected_network = match parse_network_type_label(network_label) {
            Some(n) => n,
            None => {
                return json_err(
                    "unsupported_network",
                    "network must be 'main', 'test', or 'regtest'",
                )
            }
        };

        let zaddr = match ZcashAddress::try_from_encoded(addr_str) {
            Ok(zaddr) => zaddr,
            Err(_) => return json_err("invalid_address", "invalid Zcash address"),
        };

        match zaddr.convert_if_network::<UnifiedReceiverInventory>(expected_network) {
            Ok(inventory) => json_success(inventory.into_json()),
            Err(ConversionError::IncorrectNetwork { .. }) => {
                json_err("wrong_network", "address is not valid for expected network")
            }
            Err(ConversionError::User("not_unified_address")) => {
                json_err("not_unified_address", "address is not a Unified Address")
            }
            Err(ConversionError::Unsupported(_)) | Err(ConversionError::User(_)) => {
                json_err("unsupported_address", "address type is unsupported")
            }
        }
    })
}

#[no_mangle]
pub extern "C" fn zcash_ffi_classify_transparent_address(
    addr_ptr: *const c_char,
    network_ptr: *const c_char,
) -> *mut c_char {
    ffi_guard(panic_json, || {
        let addr_str = match c_str_to_str(addr_ptr) {
            Ok(s) => s,
            Err(FfiStringError::Null) => return json_err("null_pointer", "null address pointer"),
            Err(FfiStringError::MalformedUtf8) => {
                return json_err("malformed_utf8", "address is not valid UTF-8")
            }
        };
        let network_label = match c_str_to_str(network_ptr) {
            Ok(s) => s,
            Err(FfiStringError::Null) => return json_err("null_pointer", "null network pointer"),
            Err(FfiStringError::MalformedUtf8) => {
                return json_err("malformed_utf8", "network is not valid UTF-8")
            }
        };
        let expected_network = match parse_network_type_label(network_label) {
            Some(n) => n,
            None => {
                return json_err(
                    "unsupported_network",
                    "network must be 'main', 'test', or 'regtest'",
                )
            }
        };

        let zaddr = match ZcashAddress::try_from_encoded(addr_str) {
            Ok(zaddr) => zaddr,
            Err(_) => return json_err("invalid_address", "invalid Zcash address"),
        };

        match zaddr.convert_if_network::<TransparentAddressClassification>(expected_network) {
            Ok(classification) => json_success(
                TransparentClassification::from_transparent_address(
                    Some(classification.network),
                    "address",
                    classification.address,
                )
                .into_json(),
            ),
            Err(ConversionError::IncorrectNetwork { .. }) => {
                json_err("wrong_network", "address is not valid for expected network")
            }
            Err(ConversionError::User("not_transparent_address")) => {
                json_err("not_transparent_address", "address is not transparent")
            }
            Err(ConversionError::Unsupported(_)) | Err(ConversionError::User(_)) => {
                json_err("unsupported_address", "address type is unsupported")
            }
        }
    })
}

#[no_mangle]
pub extern "C" fn zcash_ffi_classify_transparent_script(
    script_hex_ptr: *const c_char,
) -> *mut c_char {
    ffi_guard(panic_json, || {
        let script_hex = match c_str_to_str(script_hex_ptr) {
            Ok(s) => s,
            Err(FfiStringError::Null) => return json_err("null_pointer", "null script pointer"),
            Err(FfiStringError::MalformedUtf8) => {
                return json_err("malformed_utf8", "script is not valid UTF-8")
            }
        };

        let bytes = match hex::decode(script_hex) {
            Ok(bytes) => bytes,
            Err(_) => return json_err("invalid_hex", "script must be hex encoded"),
        };

        let script = match script::FromChain::parse(&script::Code(bytes.clone())) {
            Ok(script) => script,
            Err(_) => return json_err("invalid_script", "script bytes are not parseable"),
        };

        match TransparentAddress::from_script_from_chain(&script) {
            Some(address) => json_success(
                TransparentClassification::from_transparent_address(None, "script", address)
                    .into_json(),
            ),
            None => json_success(
                TransparentClassification::non_standard_script(bytes.len()).into_json(),
            ),
        }
    })
}

fn network_constants_json(network: NetworkType) -> Value {
    json!({
        "network": network_type_label(network),
        "network_kind": network_type_label(network),
        "coin_type": network.coin_type(),
        "zatoshis_per_zec": COIN,
        "max_money_zatoshis": MAX_MONEY,
        "coinbase_maturity_blocks": zcash_protocol::consensus::COINBASE_MATURITY_BLOCKS,
        "address_prefixes": {
            "sapling_payment_address_hrp": zcash_address::constants::hrp_sapling_payment_address(network),
            "sapling_extended_spending_key_hrp": zcash_keys::constants::hrp_sapling_extended_spending_key(network),
            "sapling_extended_full_viewing_key_hrp": zcash_keys::constants::hrp_sapling_extended_full_viewing_key(network),
            "tex_address_hrp": zcash_address::constants::hrp_tex_address(network),
            "unified_address_hrp": zcash_address::constants::hrp_unified_address(network),
            "unified_full_viewing_key_hrp": zcash_address::constants::hrp_unified_fvk(network),
            "unified_incoming_viewing_key_hrp": zcash_address::constants::hrp_unified_ivk(network),
            "sprout_address_b58_prefix": zcash_address::constants::b58_sprout_address_prefix(network),
            "transparent_pubkey_address_b58_prefix": zcash_address::constants::b58_pubkey_address_prefix(network),
            "transparent_script_address_b58_prefix": zcash_address::constants::b58_script_address_prefix(network),
            "transparent_secret_key_b58_prefix": zcash_keys::constants::b58_secret_key_prefix(network),
        },
        "activation_heights": activation_heights_json(network),
    })
}

fn activation_heights_json(network: NetworkType) -> Vec<Value> {
    match network {
        NetworkType::Main => activation_heights_for_params(&MainNetwork),
        NetworkType::Test => activation_heights_for_params(&TestNetwork),
        NetworkType::Regtest => Vec::new(),
    }
}

fn activation_heights_for_params<P: Parameters>(params: &P) -> Vec<Value> {
    [
        NetworkUpgrade::Overwinter,
        NetworkUpgrade::Sapling,
        NetworkUpgrade::Blossom,
        NetworkUpgrade::Heartwood,
        NetworkUpgrade::Canopy,
        NetworkUpgrade::Nu5,
        NetworkUpgrade::Nu6,
        NetworkUpgrade::Nu6_1,
        NetworkUpgrade::Nu6_2,
        NetworkUpgrade::Nu6_3,
        NetworkUpgrade::Nu7,
        NetworkUpgrade::Nu8,
    ]
    .into_iter()
    .filter_map(|upgrade| {
        params.activation_height(upgrade).map(|height| {
            let branch_id = BranchId::for_height(params, height);
            json!({
                "name": upgrade.to_string(),
                "activation_height": u32::from(height),
                "branch_id": format!("{:08x}", u32::from(branch_id)),
            })
        })
    })
    .collect()
}

#[no_mangle]
pub extern "C" fn zcash_ffi_network_constants(network_ptr: *const c_char) -> *mut c_char {
    ffi_guard(panic_json, || {
        let network_label = match c_str_to_str(network_ptr) {
            Ok(s) => s,
            Err(FfiStringError::Null) => return json_err("null_pointer", "null network pointer"),
            Err(FfiStringError::MalformedUtf8) => {
                return json_err("malformed_utf8", "network is not valid UTF-8")
            }
        };
        let network = match parse_network_type_label(network_label) {
            Some(network) => network,
            None => {
                return json_err(
                    "unsupported_network",
                    "network must be 'main', 'test', or 'regtest'",
                )
            }
        };

        json_success(network_constants_json(network))
    })
}

/// 0 unknown, 1 transparent, 2 Sapling, 3 unified.
#[no_mangle]
pub extern "C" fn zcash_ffi_address_type(addr_ptr: *const c_char) -> i32 {
    ffi_guard(
        || ADDR_TYPE_UNKNOWN,
        || match c_str_to_str(addr_ptr) {
            Ok(s) => classify_zaddr(s),
            Err(_) => ADDR_TYPE_UNKNOWN,
        },
    )
}

#[no_mangle]
pub extern "C" fn zcash_ffi_is_transparent_address(addr_ptr: *const c_char) -> bool {
    ffi_guard(
        || false,
        || zcash_ffi_address_type(addr_ptr) == ADDR_TYPE_TRANSPARENT,
    )
}

#[no_mangle]
pub extern "C" fn zcash_ffi_is_shielded_address(addr_ptr: *const c_char) -> bool {
    ffi_guard(
        || false,
        || {
            let t = zcash_ffi_address_type(addr_ptr);
            t == ADDR_TYPE_SAPLING || t == ADDR_TYPE_UNIFIED
        },
    )
}

#[no_mangle]
pub extern "C" fn zcash_ffi_mnemonic_from_entropy(entropy_ptr: *const c_char) -> *mut c_char {
    ffi_guard(panic_json, || {
        let entropy_hex = match c_str_to_str(entropy_ptr) {
            Ok(s) => s,
            Err(FfiStringError::Null) => return json_err("null_pointer", "null entropy pointer"),
            Err(FfiStringError::MalformedUtf8) => {
                return json_err("malformed_utf8", "entropy is not valid UTF-8")
            }
        };
        let entropy = match hex::decode(entropy_hex.trim()) {
            Ok(b) => b,
            Err(_) => return json_err("invalid_hex", "entropy is not valid hex"),
        };
        match bip0039::Mnemonic::<bip0039::English>::from_entropy(entropy) {
            Ok(mnemonic) => json_success(json!({
                "phrase": mnemonic.phrase(),
                "word_count": mnemonic.phrase().split(' ').count(),
            })),
            Err(_) => json_err(
                "invalid_entropy",
                "entropy must be 16, 20, 24, 28 or 32 bytes",
            ),
        }
    })
}

/// `passphrase` is the optional BIP 39 passphrase, empty for none.
#[no_mangle]
pub extern "C" fn zcash_ffi_mnemonic_to_seed(
    phrase_ptr: *const c_char,
    passphrase_ptr: *const c_char,
) -> *mut c_char {
    ffi_guard(panic_json, || {
        let phrase = match c_str_to_str(phrase_ptr) {
            Ok(s) => s,
            Err(FfiStringError::Null) => return json_err("null_pointer", "null phrase pointer"),
            Err(FfiStringError::MalformedUtf8) => {
                return json_err("malformed_utf8", "phrase is not valid UTF-8")
            }
        };
        let passphrase = match c_str_to_str(passphrase_ptr) {
            Ok(s) => s,
            Err(FfiStringError::Null) => {
                return json_err("null_pointer", "null passphrase pointer")
            }
            Err(FfiStringError::MalformedUtf8) => {
                return json_err("malformed_utf8", "passphrase is not valid UTF-8")
            }
        };
        match bip0039::Mnemonic::<bip0039::English>::from_phrase(phrase) {
            Ok(mnemonic) => json_success(json!({
                "seed": hex::encode(mnemonic.to_seed(passphrase)),
                "word_count": mnemonic.phrase().split(' ').count(),
            })),
            Err(bip0039::Error::BadWordCount(count)) => json_err(
                "invalid_mnemonic_word_count",
                &format!("a phrase has 12, 15, 18, 21 or 24 words, not {count}"),
            ),
            Err(bip0039::Error::UnknownWord(_)) => json_err(
                "invalid_mnemonic_word",
                "the phrase contains a word that is not in the BIP 39 English list",
            ),
            Err(bip0039::Error::InvalidChecksum) => json_err(
                "invalid_mnemonic_checksum",
                "the phrase's checksum does not match; a word is wrong or out of order",
            ),
            Err(_) => json_err("invalid_mnemonic", "the phrase is not a BIP 39 mnemonic"),
        }
    })
}

#[no_mangle]
pub extern "C" fn zcash_ffi_seed_to_account_ufvk(
    seed_ptr: *const c_char,
    network_ptr: *const c_char,
    account_index: u32,
) -> *mut c_char {
    ffi_guard(panic_json, || {
        let seed_hex = match c_str_to_str(seed_ptr) {
            Ok(s) => s,
            Err(FfiStringError::Null) => return json_err("null_pointer", "null seed pointer"),
            Err(FfiStringError::MalformedUtf8) => {
                return json_err("malformed_utf8", "seed is not valid UTF-8")
            }
        };
        let seed_bytes = match hex::decode(seed_hex) {
            Ok(b) => b,
            Err(_) => return json_err("invalid_hex", "seed is not valid hex"),
        };
        if seed_bytes.len() < 32 {
            return json_err("invalid_seed", "seed must be at least 32 bytes");
        }
        let network_label = match c_str_to_str(network_ptr) {
            Ok(s) => s,
            Err(FfiStringError::Null) => return json_err("null_pointer", "null network pointer"),
            Err(FfiStringError::MalformedUtf8) => {
                return json_err("malformed_utf8", "network is not valid UTF-8")
            }
        };
        let net = match parse_network_label(network_label) {
            Some(n) => n,
            None => {
                return json_err(
                    "unsupported_network",
                    "network must be 'main', 'test', or 'regtest'",
                )
            }
        };
        let account_id = match AccountId::try_from(account_index) {
            Ok(id) => id,
            Err(_) => return json_err("invalid_account", "account_index out of range"),
        };

        let ufvk_str = match derive_ufvk_str(&seed_bytes, &net, account_id) {
            Ok(s) => s,
            Err(e) => return json_err("derivation_error", &e),
        };

        json_success(json!({ "ufvk": ufvk_str }))
    })
}

#[no_mangle]
pub extern "C" fn zcash_ffi_seed_to_account_metadata(
    seed_ptr: *const c_char,
    network_ptr: *const c_char,
    account_index: u32,
) -> *mut c_char {
    ffi_guard(panic_json, || {
        let seed_hex = match c_str_to_str(seed_ptr) {
            Ok(s) => s,
            Err(FfiStringError::Null) => return json_err("null_pointer", "null seed pointer"),
            Err(FfiStringError::MalformedUtf8) => {
                return json_err("malformed_utf8", "seed is not valid UTF-8")
            }
        };
        let seed_bytes = match hex::decode(seed_hex) {
            Ok(b) => b,
            Err(_) => return json_err("invalid_hex", "seed is not valid hex"),
        };
        if seed_bytes.len() < 32 {
            return json_err("invalid_seed", "seed must be at least 32 bytes");
        }
        let network_label = match c_str_to_str(network_ptr) {
            Ok(s) => s,
            Err(FfiStringError::Null) => return json_err("null_pointer", "null network pointer"),
            Err(FfiStringError::MalformedUtf8) => {
                return json_err("malformed_utf8", "network is not valid UTF-8")
            }
        };
        let network_type = match parse_network_type_label(network_label) {
            Some(n) => n,
            None => {
                return json_err(
                    "unsupported_network",
                    "network must be 'main', 'test', or 'regtest'",
                )
            }
        };
        let net = match parse_network_label(network_label) {
            Some(n) => n,
            None => {
                return json_err(
                    "unsupported_network",
                    "network must be 'main', 'test', or 'regtest'",
                )
            }
        };
        let account_id = match AccountId::try_from(account_index) {
            Ok(id) => id,
            Err(_) => return json_err("invalid_account", "account_index out of range"),
        };

        match derive_account_metadata_json(
            &seed_bytes,
            &net,
            network_type,
            account_id,
            account_index,
        ) {
            Ok(value) => json_success(value),
            Err(e) => json_err("derivation_error", &e),
        }
    })
}

#[no_mangle]
pub extern "C" fn zcash_ffi_seed_to_viewing_keys(
    seed_ptr: *const c_char,
    network_ptr: *const c_char,
    account_index: u32,
) -> *mut c_char {
    ffi_guard(panic_json, || {
        let seed_hex = match c_str_to_str(seed_ptr) {
            Ok(s) => s,
            Err(FfiStringError::Null) => return json_err("null_pointer", "null seed pointer"),
            Err(FfiStringError::MalformedUtf8) => {
                return json_err("malformed_utf8", "seed is not valid UTF-8")
            }
        };
        let seed_bytes = match hex::decode(seed_hex) {
            Ok(b) => b,
            Err(_) => return json_err("invalid_hex", "seed is not valid hex"),
        };
        if seed_bytes.len() < 32 {
            return json_err("invalid_seed", "seed must be at least 32 bytes");
        }
        let network_label = match c_str_to_str(network_ptr) {
            Ok(s) => s,
            Err(FfiStringError::Null) => return json_err("null_pointer", "null network pointer"),
            Err(FfiStringError::MalformedUtf8) => {
                return json_err("malformed_utf8", "network is not valid UTF-8")
            }
        };
        let network_type = match parse_network_type_label(network_label) {
            Some(n) => n,
            None => {
                return json_err(
                    "unsupported_network",
                    "network must be 'main', 'test', or 'regtest'",
                )
            }
        };
        let net = match parse_network_label(network_label) {
            Some(n) => n,
            None => {
                return json_err(
                    "unsupported_network",
                    "network must be 'main', 'test', or 'regtest'",
                )
            }
        };
        let regtest_hrp = network_label == "regtest";
        let account_id = match AccountId::try_from(account_index) {
            Ok(id) => id,
            Err(_) => return json_err("invalid_account", "account_index out of range"),
        };

        match derive_viewing_keys_json(
            &seed_bytes,
            &net,
            network_type,
            account_id,
            account_index,
            regtest_hrp,
        ) {
            Ok(value) => json_success(value),
            Err(e) => json_err("derivation_error", &e),
        }
    })
}

fn derive_ufvk_str(seed: &[u8], net: &Network, account: AccountId) -> Result<String, String> {
    let usk = match net {
        Network::MainNetwork => UnifiedSpendingKey::from_seed(&MainNetwork, seed, account),
        Network::TestNetwork => UnifiedSpendingKey::from_seed(&TestNetwork, seed, account),
    }
    .map_err(|e| format!("key derivation error: {:?}", e))?;
    let ufvk = usk.to_unified_full_viewing_key();
    match net {
        Network::MainNetwork => ufvk.encode(&MainNetwork),
        Network::TestNetwork => ufvk.encode(&TestNetwork),
    }
    .map_err(|e| format!("ufvk encoding error: {:?}", e))
}

fn derive_account_metadata_json(
    seed: &[u8],
    net: &Network,
    network_type: NetworkType,
    account: AccountId,
    account_index: u32,
) -> Result<Value, String> {
    let usk = match net {
        Network::MainNetwork => UnifiedSpendingKey::from_seed(&MainNetwork, seed, account),
        Network::TestNetwork => UnifiedSpendingKey::from_seed(&TestNetwork, seed, account),
    }
    .map_err(|e| format!("key derivation error: {:?}", e))?;
    let ufvk = usk.to_unified_full_viewing_key();
    let ufvk_str = match net {
        Network::MainNetwork => ufvk.encode(&MainNetwork),
        Network::TestNetwork => ufvk.encode(&TestNetwork),
    }
    .map_err(|e| format!("ufvk encoding error: {:?}", e))?;
    let transparent_xpub = ufvk
        .p2pkh()
        .map(|account_pub_key| encode_transparent_xpub(account_pub_key, net, account_index))
        .transpose()?;

    let receiver_kinds = account_receiver_kinds_json(&ufvk);

    Ok(json!({
        "network": network_type_label(network_type),
        "account_index": account_index,
        "ufvk": ufvk_str,
        "transparent_account_xpub": transparent_xpub,
        "receivers": {
            "orchard": ufvk.orchard().is_some(),
            "sapling": ufvk.sapling().is_some(),
            "transparent": ufvk.p2pkh().is_some(),
            "p2pkh": ufvk.p2pkh().is_some(),
            "p2sh": false,
            "unknown": 0,
            "total": receiver_kinds.len(),
        },
        "receiver_kinds": receiver_kinds,
    }))
}

fn account_receiver_kinds_json(ufvk: &UnifiedFullViewingKey) -> Vec<Value> {
    let mut receiver_kinds = Vec::new();
    if ufvk.orchard().is_some() {
        receiver_kinds.push(json!({"kind": "orchard", "pool": "orchard"}));
    }
    if ufvk.sapling().is_some() {
        receiver_kinds.push(json!({"kind": "sapling", "pool": "sapling"}));
    }
    if ufvk.p2pkh().is_some() {
        receiver_kinds.push(json!({"kind": "p2pkh", "pool": "transparent"}));
    }
    receiver_kinds
}

fn derive_viewing_keys_json(
    seed: &[u8],
    net: &Network,
    network_type: NetworkType,
    account: AccountId,
    account_index: u32,
    regtest_hrp: bool,
) -> Result<Value, String> {
    let usk = match net {
        Network::MainNetwork => UnifiedSpendingKey::from_seed(&MainNetwork, seed, account),
        Network::TestNetwork => UnifiedSpendingKey::from_seed(&TestNetwork, seed, account),
    }
    .map_err(|e| format!("key derivation error: {:?}", e))?;
    let ufvk = usk.to_unified_full_viewing_key();

    let transparent = match ufvk.p2pkh() {
        Some(account_pub_key) => {
            let external_ivk = account_pub_key
                .derive_external_ivk()
                .map_err(|e| format!("external ivk derivation error: {:?}", e))?;
            let internal_ivk = account_pub_key
                .derive_internal_ivk()
                .map_err(|e| format!("internal ivk derivation error: {:?}", e))?;
            let (default_addr, default_index) = external_ivk.default_address();
            let default_addr_str = match net {
                Network::MainNetwork => Address::Transparent(default_addr).encode(&MainNetwork),
                Network::TestNetwork => Address::Transparent(default_addr).encode(&TestNetwork),
            };
            json!({
                "available": true,
                "external_ivk": hex::encode(external_ivk.serialize()),
                "internal_ivk": hex::encode(internal_ivk.serialize()),
                "default_external_address": default_addr_str,
                "default_external_index": default_index.index(),
            })
        }
        None => json!({ "available": false }),
    };

    let sapling = match ufvk.sapling() {
        Some(dfvk) => {
            let (div_index, payment_address) = dfvk.default_address();
            let default_addr_str = if regtest_hrp {
                encode_payment_address(
                    zcash_address::constants::regtest::HRP_SAPLING_PAYMENT_ADDRESS,
                    &payment_address,
                )
            } else {
                let addr = Address::Sapling(Box::new(payment_address));
                match net {
                    Network::MainNetwork => addr.encode(&MainNetwork),
                    Network::TestNetwork => addr.encode(&TestNetwork),
                }
            };
            let div_index_u64 = u64::try_from(div_index)
                .map_err(|_| "default diversifier index exceeds supported range".to_string())?;
            json!({
                "available": true,
                "default_address": default_addr_str,
                "default_diversifier_index": div_index_u64,
            })
        }
        None => json!({ "available": false }),
    };

    Ok(json!({
        "network": network_type_label(network_type),
        "account_index": account_index,
        "transparent": transparent,
        "sapling": sapling,
        "orchard": {
            "available": ufvk.orchard().is_some(),
        },
    }))
}

/// Never echoes the key.
#[no_mangle]
pub extern "C" fn zcash_ffi_validate_key(
    key_ptr: *const c_char,
    network_ptr: *const c_char,
    key_type_ptr: *const c_char,
) -> *mut c_char {
    ffi_guard(panic_json, || {
        let key_str = match c_str_to_str(key_ptr) {
            Ok(s) => s,
            Err(FfiStringError::Null) => return json_err("null_pointer", "null key pointer"),
            Err(FfiStringError::MalformedUtf8) => {
                return json_err("malformed_utf8", "key is not valid UTF-8")
            }
        };
        let network_label = match c_str_to_str(network_ptr) {
            Ok(s) => s,
            Err(FfiStringError::Null) => return json_err("null_pointer", "null network pointer"),
            Err(FfiStringError::MalformedUtf8) => {
                return json_err("malformed_utf8", "network is not valid UTF-8")
            }
        };
        let network_type = match parse_network_type_label(network_label) {
            Some(n) => n,
            None => {
                return json_err(
                    "unsupported_network",
                    "network must be 'main', 'test', or 'regtest'",
                )
            }
        };
        let key_type_label = match c_str_to_str(key_type_ptr) {
            Ok(s) => s,
            Err(FfiStringError::Null) => return json_err("null_pointer", "null key_type pointer"),
            Err(FfiStringError::MalformedUtf8) => {
                return json_err("malformed_utf8", "key_type is not valid UTF-8")
            }
        };

        let key_str = key_str.trim();
        let validation = match key_type_label {
            "ufvk" => validate_ufvk_key(key_str, network_type),
            "sapling_extended_full_viewing_key" => {
                validate_sapling_key(key_str, network_type, false)
            }
            "sapling_extended_spending_key" => validate_sapling_key(key_str, network_type, true),
            "transparent_xpub" => validate_transparent_xpub_key(key_str, network_type),
            _ => {
                return json_err(
                    "unsupported_key_type",
                    "key_type must be 'ufvk', 'sapling_extended_full_viewing_key', \
                 'sapling_extended_spending_key', or 'transparent_xpub'",
                )
            }
        };

        json_success(validation)
    })
}

fn validation_result(key_type: &str, network_type: NetworkType, body: Value) -> Value {
    let mut obj = Map::new();
    obj.insert("key_type".to_string(), json!(key_type));
    obj.insert(
        "network".to_string(),
        json!(network_type_label(network_type)),
    );
    if let Value::Object(extra) = body {
        for (k, v) in extra {
            obj.insert(k, v);
        }
    }
    Value::Object(obj)
}

fn ufvk_for_network_type(key: &str, network_type: NetworkType) -> Option<UnifiedFullViewingKey> {
    match network_type {
        NetworkType::Main => UnifiedFullViewingKey::decode(&MainNetwork, key).ok(),
        NetworkType::Test | NetworkType::Regtest => {
            UnifiedFullViewingKey::decode(&TestNetwork, key).ok()
        }
    }
}

fn validate_ufvk_key(key: &str, network_type: NetworkType) -> Value {
    if let Some(ufvk) = ufvk_for_network_type(key, network_type) {
        return validation_result(
            "ufvk",
            network_type,
            json!({
                "valid": true,
                "components": {
                    "orchard": ufvk.orchard().is_some(),
                    "sapling": ufvk.sapling().is_some(),
                    "transparent": ufvk.p2pkh().is_some() || ufvk.p2sh().is_some(),
                    "p2pkh": ufvk.p2pkh().is_some(),
                    "p2sh": ufvk.p2sh().is_some(),
                },
                "expiry_height": ufvk.expiry_height().map(u32::from),
                "expiry_time": ufvk.expiry_time(),
            }),
        );
    }
    let other = match network_type {
        NetworkType::Main => UnifiedFullViewingKey::decode(&TestNetwork, key).is_ok(),
        NetworkType::Test | NetworkType::Regtest => {
            UnifiedFullViewingKey::decode(&MainNetwork, key).is_ok()
        }
    };
    let reason = if other { "wrong_network" } else { "invalid" };
    validation_result(
        "ufvk",
        network_type,
        json!({ "valid": false, "reason": reason }),
    )
}

fn sapling_hrps(network_type: NetworkType, spending: bool) -> &'static str {
    if spending {
        zcash_keys::constants::hrp_sapling_extended_spending_key(network_type)
    } else {
        zcash_keys::constants::hrp_sapling_extended_full_viewing_key(network_type)
    }
}

fn sapling_key_decodes(hrp: &str, key: &str, spending: bool) -> bool {
    if spending {
        decode_extended_spending_key(hrp, key).is_ok()
    } else {
        decode_extended_full_viewing_key(hrp, key).is_ok()
    }
}

fn validate_sapling_key(key: &str, network_type: NetworkType, spending: bool) -> Value {
    let key_type = if spending {
        "sapling_extended_spending_key"
    } else {
        "sapling_extended_full_viewing_key"
    };
    let hrp = sapling_hrps(network_type, spending);
    if sapling_key_decodes(hrp, key, spending) {
        return validation_result(key_type, network_type, json!({ "valid": true }));
    }
    let other_networks = [NetworkType::Main, NetworkType::Test, NetworkType::Regtest];
    let wrong_network = other_networks.iter().any(|&other| {
        other != network_type && sapling_key_decodes(sapling_hrps(other, spending), key, spending)
    });
    let reason = if wrong_network {
        "wrong_network"
    } else {
        "invalid"
    };
    validation_result(
        key_type,
        network_type,
        json!({ "valid": false, "reason": reason }),
    )
}

const XPUB_VERSION_MAIN: [u8; 4] = [0x04, 0x88, 0xB2, 0x1E];
const XPUB_VERSION_TEST: [u8; 4] = [0x04, 0x35, 0x87, 0xCF];

fn expected_xpub_version(network_type: NetworkType) -> [u8; 4] {
    match network_type {
        NetworkType::Main => XPUB_VERSION_MAIN,
        NetworkType::Test | NetworkType::Regtest => XPUB_VERSION_TEST,
    }
}

fn validate_transparent_xpub_key(key: &str, network_type: NetworkType) -> Value {
    let decoded = match bs58::decode(key).with_check(None).into_vec() {
        Ok(b) if b.len() == 78 => b,
        _ => {
            return validation_result(
                "transparent_xpub",
                network_type,
                json!({ "valid": false, "reason": "invalid" }),
            )
        }
    };
    let version = [decoded[0], decoded[1], decoded[2], decoded[3]];
    let payload = &decoded[4..];
    let mut key_data = [0u8; 65];
    key_data[..32].copy_from_slice(&payload[9..41]);
    key_data[32..].copy_from_slice(&payload[41..74]);
    let key_data_ok = zcash_keys::keys::transparent::AccountPubKey::deserialize(&key_data).is_ok();

    if !key_data_ok {
        return validation_result(
            "transparent_xpub",
            network_type,
            json!({ "valid": false, "reason": "invalid" }),
        );
    }
    if version != expected_xpub_version(network_type) {
        let reason = if version == XPUB_VERSION_MAIN || version == XPUB_VERSION_TEST {
            "wrong_network"
        } else {
            "invalid"
        };
        return validation_result(
            "transparent_xpub",
            network_type,
            json!({ "valid": false, "reason": reason }),
        );
    }
    validation_result("transparent_xpub", network_type, json!({ "valid": true }))
}

#[no_mangle]
pub extern "C" fn zcash_ffi_seed_to_sapling_spending_key(
    seed_ptr: *const c_char,
    network_ptr: *const c_char,
    account_index: u32,
) -> *mut c_char {
    ffi_guard(panic_json, || {
        let seed_hex = match c_str_to_str(seed_ptr) {
            Ok(s) => s,
            Err(FfiStringError::Null) => return json_err("null_pointer", "null seed pointer"),
            Err(FfiStringError::MalformedUtf8) => {
                return json_err("malformed_utf8", "seed is not valid UTF-8")
            }
        };
        let seed_bytes = match hex::decode(seed_hex) {
            Ok(b) => b,
            Err(_) => return json_err("invalid_hex", "seed is not valid hex"),
        };
        if seed_bytes.len() < 32 {
            return json_err("invalid_seed", "seed must be at least 32 bytes");
        }
        let network_name = match c_str_to_str(network_ptr) {
            Ok(s) => s,
            Err(FfiStringError::Null) => return json_err("null_pointer", "null network pointer"),
            Err(FfiStringError::MalformedUtf8) => {
                return json_err("malformed_utf8", "network is not valid UTF-8")
            }
        };
        let net = match parse_network_label(network_name) {
            Some(n) => n,
            None => {
                return json_err(
                    "unsupported_network",
                    "network must be 'main', 'test', or 'regtest'",
                )
            }
        };
        let account_id = match AccountId::try_from(account_index) {
            Ok(id) => id,
            Err(_) => return json_err("invalid_account", "account_index out of range"),
        };
        let hrp = match network_name {
            "main" | "mainnet" => zcash_keys::constants::mainnet::HRP_SAPLING_EXTENDED_SPENDING_KEY,
            "test" | "testnet" => zcash_keys::constants::testnet::HRP_SAPLING_EXTENDED_SPENDING_KEY,
            "regtest" => zcash_keys::constants::regtest::HRP_SAPLING_EXTENDED_SPENDING_KEY,
            _ => {
                return json_err(
                    "unsupported_network",
                    "network must be 'main', 'test', or 'regtest'",
                )
            }
        };

        let sk = match derive_sapling_spending_key_str(&seed_bytes, &net, account_id, hrp) {
            Ok(s) => s,
            Err(e) => return json_err("derivation_error", &e),
        };

        json_success(json!({ "sapling_spending_key": sk }))
    })
}

fn derive_sapling_spending_key_str(
    seed: &[u8],
    net: &Network,
    account: AccountId,
    hrp: &str,
) -> Result<String, String> {
    let usk = match net {
        Network::MainNetwork => UnifiedSpendingKey::from_seed(&MainNetwork, seed, account),
        Network::TestNetwork => UnifiedSpendingKey::from_seed(&TestNetwork, seed, account),
    }
    .map_err(|e| format!("key derivation error: {:?}", e))?;
    Ok(encode_extended_spending_key(
        hrp,
        usk.sapling().expect("from_seed derives the Sapling key"),
    ))
}

#[no_mangle]
pub extern "C" fn zcash_ffi_seed_to_transparent_xpub(
    seed_ptr: *const c_char,
    network_ptr: *const c_char,
    account_index: u32,
) -> *mut c_char {
    ffi_guard(panic_json, || {
        let seed_hex = match c_str_to_str(seed_ptr) {
            Ok(s) => s,
            Err(FfiStringError::Null) => return json_err("null_pointer", "null seed pointer"),
            Err(FfiStringError::MalformedUtf8) => {
                return json_err("malformed_utf8", "seed is not valid UTF-8")
            }
        };
        let seed_bytes = match hex::decode(seed_hex) {
            Ok(b) => b,
            Err(_) => return json_err("invalid_hex", "seed is not valid hex"),
        };
        if seed_bytes.len() < 32 {
            return json_err("invalid_seed", "seed must be at least 32 bytes");
        }
        let network_label = match c_str_to_str(network_ptr) {
            Ok(s) => s,
            Err(FfiStringError::Null) => return json_err("null_pointer", "null network pointer"),
            Err(FfiStringError::MalformedUtf8) => {
                return json_err("malformed_utf8", "network is not valid UTF-8")
            }
        };
        let net = match parse_network_label(network_label) {
            Some(n) => n,
            None => {
                return json_err(
                    "unsupported_network",
                    "network must be 'main', 'test', or 'regtest'",
                )
            }
        };
        let account_id = match AccountId::try_from(account_index) {
            Ok(id) => id,
            Err(_) => return json_err("invalid_account", "account_index out of range"),
        };

        let xpub_str = match derive_transparent_xpub(&seed_bytes, &net, account_id, account_index) {
            Ok(s) => s,
            Err(e) => return json_err("derivation_error", &e),
        };

        json_success(json!({ "xpub": xpub_str }))
    })
}

/// Derives one BIP-44 transparent child spending key and its bound P2PKH
/// address. The caller must keep the returned secret ephemeral and must match
/// the returned address against the UTXO being signed.
#[no_mangle]
pub extern "C" fn zcash_ffi_seed_to_transparent_spending_key(
    seed_ptr: *const c_char,
    network_ptr: *const c_char,
    account_index: u32,
    child_index: u32,
    scope: u32,
) -> *mut c_char {
    ffi_guard(panic_json, || {
        let seed_hex = match c_str_to_str(seed_ptr) {
            Ok(s) => s,
            Err(FfiStringError::Null) => return json_err("null_pointer", "null seed pointer"),
            Err(FfiStringError::MalformedUtf8) => {
                return json_err("malformed_utf8", "seed is not valid UTF-8")
            }
        };
        let mut seed_bytes = match hex::decode(seed_hex) {
            Ok(b) => b,
            Err(_) => return json_err("invalid_hex", "seed is not valid hex"),
        };
        if seed_bytes.len() < 32 {
            seed_bytes.fill(0);
            return json_err("invalid_seed", "seed must be at least 32 bytes");
        }
        let network_label = match c_str_to_str(network_ptr) {
            Ok(s) => s,
            Err(FfiStringError::Null) => {
                seed_bytes.fill(0);
                return json_err("null_pointer", "null network pointer");
            }
            Err(FfiStringError::MalformedUtf8) => {
                seed_bytes.fill(0);
                return json_err("malformed_utf8", "network is not valid UTF-8");
            }
        };
        let net = match parse_network_label(network_label) {
            Some(n) => n,
            None => {
                seed_bytes.fill(0);
                return json_err(
                    "unsupported_network",
                    "network must be 'main', 'test', or 'regtest'",
                );
            }
        };
        let account_id = match AccountId::try_from(account_index) {
            Ok(id) => id,
            Err(_) => {
                seed_bytes.fill(0);
                return json_err("invalid_account", "account_index out of range");
            }
        };
        let child = match NonHardenedChildIndex::from_index(child_index) {
            Some(index) => index,
            None => {
                seed_bytes.fill(0);
                return json_err("invalid_child_index", "child_index must be < 2^31");
            }
        };
        let account_key = match net {
            Network::MainNetwork => {
                AccountPrivKey::from_seed(&MainNetwork, &seed_bytes, account_id)
            }
            Network::TestNetwork => {
                AccountPrivKey::from_seed(&TestNetwork, &seed_bytes, account_id)
            }
        };
        seed_bytes.fill(0);
        let account_key = match account_key {
            Ok(key) => key,
            Err(error) => {
                return json_err(
                    "derivation_error",
                    &format!("transparent key derivation error: {:?}", error),
                )
            }
        };
        let secret_key = match scope {
            0 => account_key.derive_external_secret_key(child),
            1 => account_key.derive_internal_secret_key(child),
            _ => {
                return json_err(
                    "invalid_scope",
                    "scope must be 0 (external) or 1 (internal)",
                )
            }
        };
        let secret_key = match secret_key {
            Ok(key) => key,
            Err(error) => {
                return json_err(
                    "derivation_error",
                    &format!("transparent child derivation error: {:?}", error),
                )
            }
        };
        let public_key = secp256k1::PublicKey::from_secret_key(&secret_key);
        let transparent_address = TransparentAddress::from_pubkey(&public_key);
        let address = match net {
            Network::MainNetwork => Address::Transparent(transparent_address).encode(&MainNetwork),
            Network::TestNetwork => Address::Transparent(transparent_address).encode(&TestNetwork),
        };

        json_success(json!({
            "secret_key": hex::encode(secret_key.to_secret_bytes()),
            "address": address,
            "account_index": account_index,
            "child_index": child_index,
            "scope": if scope == 0 { "external" } else { "internal" },
        }))
    })
}

fn derive_transparent_xpub(
    seed: &[u8],
    net: &Network,
    account: AccountId,
    account_index: u32,
) -> Result<String, String> {
    let account_priv_key = match net {
        Network::MainNetwork => AccountPrivKey::from_seed(&MainNetwork, seed, account),
        Network::TestNetwork => AccountPrivKey::from_seed(&TestNetwork, seed, account),
    }
    .map_err(|e| format!("transparent key derivation error: {:?}", e))?;

    let account_pub_key = account_priv_key.to_account_pubkey();
    encode_transparent_xpub(&account_pub_key, net, account_index)
}

fn encode_transparent_xpub(
    account_pub_key: &zcash_keys::keys::transparent::AccountPubKey,
    net: &Network,
    account_index: u32,
) -> Result<String, String> {
    let serialized = account_pub_key.serialize();
    let chain_code = &serialized[..32];
    let pubkey = &serialized[32..];

    // BIP 32 version bytes
    let version: [u8; 4] = match net {
        Network::MainNetwork => [0x04, 0x88, 0xB2, 0x1E],
        Network::TestNetwork => [0x04, 0x35, 0x87, 0xCF],
    };
    let child_number = 0x8000_0000u32 | account_index;

    let mut xpub_bytes: Vec<u8> = Vec::with_capacity(78);
    xpub_bytes.extend_from_slice(&version);
    xpub_bytes.push(3);
    xpub_bytes.extend_from_slice(&[0u8; 4]);
    xpub_bytes.extend_from_slice(&child_number.to_be_bytes());
    xpub_bytes.extend_from_slice(chain_code);
    xpub_bytes.extend_from_slice(pubkey);

    Ok(bs58::encode(xpub_bytes).with_check().into_string())
}

/// Uses the first valid diversifier at or after `diversifier_index`.
#[no_mangle]
pub extern "C" fn zcash_ffi_ufvk_to_address(
    ufvk_ptr: *const c_char,
    network_ptr: *const c_char,
    diversifier_index: u32,
) -> *mut c_char {
    ffi_guard(panic_json, || {
        let ufvk_str = match c_str_to_str(ufvk_ptr) {
            Ok(s) => s,
            Err(FfiStringError::Null) => return json_err("null_pointer", "null ufvk pointer"),
            Err(FfiStringError::MalformedUtf8) => {
                return json_err("malformed_utf8", "ufvk is not valid UTF-8")
            }
        };
        let network_label = match c_str_to_str(network_ptr) {
            Ok(s) => s,
            Err(FfiStringError::Null) => return json_err("null_pointer", "null network pointer"),
            Err(FfiStringError::MalformedUtf8) => {
                return json_err("malformed_utf8", "network is not valid UTF-8")
            }
        };
        let network_type = match parse_network_type_label(network_label) {
            Some(n) => n,
            None => {
                return json_err(
                    "unsupported_network",
                    "network must be 'main', 'test', or 'regtest'",
                )
            }
        };
        let net = match parse_network_label(network_label) {
            Some(n) => n,
            None => {
                return json_err(
                    "unsupported_network",
                    "network must be 'main', 'test', or 'regtest'",
                )
            }
        };

        let result = match derive_ua_json(ufvk_str, &net, network_type, diversifier_index) {
            Ok(s) => s,
            Err(e) => {
                let category = if e.starts_with("invalid ufvk") {
                    "invalid_ufvk"
                } else {
                    "derivation_error"
                };
                return json_err(category, &e);
            }
        };
        json_success(result)
    })
}

fn derive_ua_json(
    ufvk_str: &str,
    net: &Network,
    network_type: NetworkType,
    diversifier_index: u32,
) -> Result<Value, String> {
    let ufvk = match net {
        Network::MainNetwork => UnifiedFullViewingKey::decode(&MainNetwork, ufvk_str),
        Network::TestNetwork => UnifiedFullViewingKey::decode(&TestNetwork, ufvk_str),
    }
    .map_err(|e| format!("invalid ufvk: {}", e))?;

    let j = DiversifierIndex::from(diversifier_index);
    let requested_index = u64::from(diversifier_index);
    let (ua, found_index) = ufvk
        .find_address(
            j,
            UnifiedAddressRequest::unsafe_custom(
                ReceiverRequirement::Allow,
                ReceiverRequirement::Require,
                ReceiverRequirement::Allow,
            ),
        )
        .map_err(|e| format!("address generation error: {:?}", e))?;
    let next_valid_index = u64::try_from(found_index)
        .map_err(|_| "valid diversifier index exceeds supported range".to_string())?;

    let ua_str = ua.to_zcash_address(network_type).to_string();

    let sapling_str = ua
        .sapling()
        .map(|pa| ZcashAddress::from_sapling(network_type, pa.to_bytes()).to_string());

    let transparent_str = ua
        .transparent()
        .and_then(|r| r.legacy())
        .map(|ta| match ta {
            TransparentAddress::PublicKeyHash(data) => {
                ZcashAddress::from_transparent_p2pkh(network_type, *data).to_string()
            }
            TransparentAddress::ScriptHash(data) => {
                ZcashAddress::from_transparent_p2sh(network_type, *data).to_string()
            }
        });

    let orchard_str = ua.orchard().and_then(|oa| {
        let orchard_ua = UnifiedAddress::from_receivers(Some(*oa), None, None, None, None)?;
        Some(orchard_ua.to_zcash_address(network_type).to_string())
    });

    let receiver_total = usize::from(orchard_str.is_some())
        + usize::from(sapling_str.is_some())
        + usize::from(transparent_str.is_some());

    Ok(json!({
        "ua": ua_str.clone(),
        "sapling": sapling_str.clone(),
        "orchard": orchard_str.clone(),
        "transparent": transparent_str.clone(),
        "address_encoding": network_type_label(network_type),
        "requested_index": requested_index,
        "next_valid_index": next_valid_index,
        "skipped_count": next_valid_index.saturating_sub(requested_index),
        "receiver_presence": {
            "orchard": orchard_str.is_some(),
            "sapling": sapling_str.is_some(),
            "transparent": transparent_str.is_some(),
            "transparent_kind": if transparent_str.is_some() { Some("p2pkh") } else { None },
            "total": receiver_total,
        },
        "addresses": {
            "ua": ua_str,
            "sapling": sapling_str,
            "orchard": orchard_str,
            "transparent": transparent_str,
        },
    }))
}

#[no_mangle]
pub extern "C" fn zcash_ffi_transparent_address(
    xpub_ptr: *const c_char,
    network_ptr: *const c_char,
    child_index: u32,
) -> *mut c_char {
    ffi_guard(panic_json, || {
        let xpub_str = match c_str_to_str(xpub_ptr) {
            Ok(s) => s,
            Err(FfiStringError::Null) => return json_err("null_pointer", "null xpub pointer"),
            Err(FfiStringError::MalformedUtf8) => {
                return json_err("malformed_utf8", "xpub is not valid UTF-8")
            }
        };
        let network_label = match c_str_to_str(network_ptr) {
            Ok(s) => s,
            Err(FfiStringError::Null) => return json_err("null_pointer", "null network pointer"),
            Err(FfiStringError::MalformedUtf8) => {
                return json_err("malformed_utf8", "network is not valid UTF-8")
            }
        };
        let net = match parse_network_label(network_label) {
            Some(n) => n,
            None => {
                return json_err(
                    "unsupported_network",
                    "network must be 'main', 'test', or 'regtest'",
                )
            }
        };
        let child_idx = match NonHardenedChildIndex::from_index(child_index) {
            Some(i) => i,
            None => return json_err("invalid_child_index", "child_index must be < 2^31"),
        };

        let result = match derive_transparent_addr(xpub_str, &net, child_idx) {
            Ok(s) => s,
            Err(e) => return json_err("invalid_xpub", &e),
        };
        json_success(json!({ "address": result }))
    })
}

/// Derives one transparent child receiver from serialized incoming viewing
/// material. The IVK is the 65-byte `chain_code || compressed_pubkey` payload
/// returned by `zcash_ffi_seed_to_viewing_keys`; no spending key is accepted or
/// returned by this API.
#[no_mangle]
pub extern "C" fn zcash_ffi_transparent_address_from_ivk(
    ivk_ptr: *const c_char,
    network_ptr: *const c_char,
    child_index: u32,
    scope: u32,
) -> *mut c_char {
    ffi_guard(panic_json, || {
        let ivk_hex = match c_str_to_str(ivk_ptr) {
            Ok(s) => s,
            Err(FfiStringError::Null) => return json_err("null_pointer", "null ivk pointer"),
            Err(FfiStringError::MalformedUtf8) => {
                return json_err("malformed_utf8", "ivk is not valid UTF-8")
            }
        };
        let network_label = match c_str_to_str(network_ptr) {
            Ok(s) => s,
            Err(FfiStringError::Null) => return json_err("null_pointer", "null network pointer"),
            Err(FfiStringError::MalformedUtf8) => {
                return json_err("malformed_utf8", "network is not valid UTF-8")
            }
        };
        let net = match parse_network_label(network_label) {
            Some(n) => n,
            None => {
                return json_err(
                    "unsupported_network",
                    "network must be 'main', 'test', or 'regtest'",
                )
            }
        };
        let child = match NonHardenedChildIndex::from_index(child_index) {
            Some(index) => index,
            None => return json_err("invalid_child_index", "child_index must be < 2^31"),
        };
        let decoded = match hex::decode(ivk_hex) {
            Ok(bytes) => bytes,
            Err(_) => return json_err("invalid_ivk", "ivk is not valid hex"),
        };
        let key_data: [u8; 65] = match decoded.try_into() {
            Ok(data) => data,
            Err(_) => return json_err("invalid_ivk", "ivk must be exactly 65 bytes"),
        };

        let (scope_label, address) = match scope {
            0 => {
                let ivk = match zcash_keys::keys::transparent::ExternalIvk::deserialize(&key_data) {
                    Ok(ivk) => ivk,
                    Err(e) => {
                        return json_err("invalid_ivk", &format!("invalid external ivk: {e:?}"))
                    }
                };
                match ivk.derive_address(child) {
                    Ok(address) => ("external", address),
                    Err(e) => {
                        return json_err(
                            "derivation_error",
                            &format!("address derivation error: {e:?}"),
                        )
                    }
                }
            }
            1 => {
                let ivk = match zcash_keys::keys::transparent::InternalIvk::deserialize(&key_data) {
                    Ok(ivk) => ivk,
                    Err(e) => {
                        return json_err("invalid_ivk", &format!("invalid internal ivk: {e:?}"))
                    }
                };
                match ivk.derive_address(child) {
                    Ok(address) => ("internal", address),
                    Err(e) => {
                        return json_err(
                            "derivation_error",
                            &format!("address derivation error: {e:?}"),
                        )
                    }
                }
            }
            _ => {
                return json_err(
                    "invalid_scope",
                    "scope must be external (0) or internal (1)",
                )
            }
        };
        let encoded = match net {
            Network::MainNetwork => Address::Transparent(address).encode(&MainNetwork),
            Network::TestNetwork => Address::Transparent(address).encode(&TestNetwork),
        };
        json_success(json!({
            "address": encoded,
            "child_index": child_index,
            "scope": scope_label,
        }))
    })
}

fn derive_transparent_addr(
    xpub_str: &str,
    net: &Network,
    child_idx: NonHardenedChildIndex,
) -> Result<String, String> {
    let decoded = bs58::decode(xpub_str)
        .with_check(None)
        .into_vec()
        .map_err(|e| format!("invalid xpub encoding: {}", e))?;
    if decoded.len() != 78 {
        return Err(format!("xpub wrong length: {} bytes", decoded.len()));
    }
    // After the version: depth(1) fingerprint(4) child_number(4) chain_code(32)
    // pubkey(33).
    let payload = &decoded[4..];
    let mut key_data = [0u8; 65];
    key_data[..32].copy_from_slice(&payload[9..41]);
    key_data[32..].copy_from_slice(&payload[41..74]);

    let account_pub_key = zcash_keys::keys::transparent::AccountPubKey::deserialize(&key_data)
        .map_err(|e| format!("invalid xpub key data: {:?}", e))?;
    let external_ivk = account_pub_key
        .derive_external_ivk()
        .map_err(|e| format!("external ivk derivation error: {:?}", e))?;
    let addr = external_ivk
        .derive_address(child_idx)
        .map_err(|e| format!("address derivation error: {:?}", e))?;

    let addr_str = match net {
        Network::MainNetwork => Address::Transparent(addr).encode(&MainNetwork),
        Network::TestNetwork => Address::Transparent(addr).encode(&TestNetwork),
    };

    Ok(addr_str)
}

#[no_mangle]
pub extern "C" fn zcash_ffi_decode_transaction(
    tx_hex_ptr: *const c_char,
    network_ptr: *const c_char,
) -> *mut c_char {
    ffi_guard(panic_json, || {
        let tx_hex = match c_str_to_str(tx_hex_ptr) {
            Ok(s) => s,
            Err(FfiStringError::Null) => {
                return json_err("null_pointer", "null transaction pointer")
            }
            Err(FfiStringError::MalformedUtf8) => {
                return json_err("malformed_utf8", "transaction is not valid UTF-8")
            }
        };
        let network_label = match c_str_to_str(network_ptr) {
            Ok(s) => s,
            Err(FfiStringError::Null) => return json_err("null_pointer", "null network pointer"),
            Err(FfiStringError::MalformedUtf8) => {
                return json_err("malformed_utf8", "network is not valid UTF-8")
            }
        };
        let network = match parse_network_type_label(network_label) {
            Some(n) => n,
            None => {
                return json_err(
                    "unsupported_network",
                    "network must be 'main', 'test', or 'regtest'",
                )
            }
        };

        let bytes = match hex::decode(tx_hex.trim()) {
            Ok(b) => b,
            Err(_) => return json_err("invalid_hex", "transaction is not valid hex"),
        };
        if bytes.is_empty() {
            return json_err("invalid_transaction", "transaction is empty");
        }

        match decode_transaction_json(&bytes, network) {
            Ok(value) => json_success(value),
            Err(()) => json_err("invalid_transaction", "could not decode transaction"),
        }
    })
}

/// `txid` is in display order; `auth_digest` is in internal order, null before v5.
#[no_mangle]
pub extern "C" fn zcash_ffi_transaction_txid(tx_hex_ptr: *const c_char) -> *mut c_char {
    ffi_guard(panic_json, || {
        let tx_hex = match c_str_to_str(tx_hex_ptr) {
            Ok(s) => s,
            Err(FfiStringError::Null) => {
                return json_err("null_pointer", "null transaction pointer")
            }
            Err(FfiStringError::MalformedUtf8) => {
                return json_err("malformed_utf8", "transaction is not valid UTF-8")
            }
        };

        let bytes = match hex::decode(tx_hex.trim()) {
            Ok(b) => b,
            Err(_) => return json_err("invalid_hex", "transaction is not valid hex"),
        };
        if bytes.is_empty() {
            return json_err("invalid_transaction", "transaction is empty");
        }

        match read_full_transaction(&bytes) {
            Ok(tx) => {
                // Authorization digests apply from v5 onward.
                let auth_digest = match tx.version() {
                    TxVersion::V5 | TxVersion::V6 | TxVersion::V7 => {
                        match tx.auth_commitment(&()) {
                            Ok(digest) => Value::from(hex::encode(digest.as_bytes())),
                            Err(_) => {
                                return json_err(
                                    "invalid_transaction",
                                    "could not compute auth digest",
                                )
                            }
                        }
                    }
                    _ => Value::Null,
                };
                json_success(json!({
                    "txid": tx.txid().to_string(),
                    "auth_digest": auth_digest,
                }))
            }
            Err(()) => json_err("invalid_transaction", "could not decode transaction"),
        }
    })
}

/// Deterministic: the transparent bundle has no randomness and signing uses RFC 6979 nonces.
#[no_mangle]
pub extern "C" fn zcash_ffi_build_transparent_transaction(
    request_ptr: *const c_char,
) -> *mut c_char {
    ffi_guard(panic_json, || {
        let request = match c_str_to_str(request_ptr) {
            Ok(s) => s,
            Err(FfiStringError::Null) => return json_err("null_pointer", "null request pointer"),
            Err(FfiStringError::MalformedUtf8) => {
                return json_err("malformed_utf8", "request is not valid UTF-8")
            }
        };

        #[cfg(not(feature = "transparent-tx-build"))]
        {
            let _ = request;
            json_err(
                "experimental_feature_disabled",
                "transparent transaction building requires the experimental \
             'transparent-tx-build' native feature, which is disabled in this build",
            )
        }

        #[cfg(feature = "transparent-tx-build")]
        {
            let value: Value = match serde_json::from_str(request) {
                Ok(v) => v,
                Err(_) => return json_err("invalid_json", "request is not valid JSON"),
            };
            match transparent_build::build_transparent_transaction_json(&value) {
                Ok(v) => json_success(v),
                Err((category, message)) => json_err(&category, &message),
            }
        }
    })
}

#[no_mangle]
pub extern "C" fn zcash_ffi_build_sapling_transaction(request_ptr: *const c_char) -> *mut c_char {
    ffi_guard(panic_json, || {
        let request = match c_str_to_str(request_ptr) {
            Ok(s) => s,
            Err(FfiStringError::Null) => return json_err("null_pointer", "null request pointer"),
            Err(FfiStringError::MalformedUtf8) => {
                return json_err("malformed_utf8", "request is not valid UTF-8")
            }
        };

        #[cfg(not(feature = "sapling-spend-build"))]
        {
            let _ = request;
            json_err(
                "experimental_feature_disabled",
                "Sapling spend transaction building requires the experimental \
             'sapling-spend-build' native feature, which is disabled in this build",
            )
        }

        #[cfg(feature = "sapling-spend-build")]
        {
            let value: Value = match serde_json::from_str(request) {
                Ok(v) => v,
                Err(_) => return json_err("invalid_json", "request is not valid JSON"),
            };
            match sapling_build::build_sapling_transaction_json(&value) {
                Ok(v) => json_success(v),
                Err((category, message)) => json_err(&category, &message),
            }
        }
    })
}

/// `mined_height` selects ZIP 212 enforcement and should be given for a mined transaction.
#[no_mangle]
pub extern "C" fn zcash_ffi_read_note_memo(request_ptr: *const c_char) -> *mut c_char {
    ffi_guard(panic_json, || {
        let request = match c_str_to_str(request_ptr) {
            Ok(s) => s,
            Err(FfiStringError::Null) => return json_err("null_pointer", "null request pointer"),
            Err(FfiStringError::MalformedUtf8) => {
                return json_err("malformed_utf8", "request is not valid UTF-8")
            }
        };
        let value: Value = match serde_json::from_str(request) {
            Ok(v) => v,
            Err(_) => return json_err("invalid_json", "request is not valid JSON"),
        };
        match memo_read::read_note_memo_json(&value) {
            Ok(v) => json_success(v),
            Err((category, message)) => json_err(&category, &message),
        }
    })
}

/// Every output of a transaction that the key opens, with its memo, from one
/// decryption. Takes the request of [zcash_ffi_read_note_memo] without
/// `pool` and `output_index`.
#[no_mangle]
pub extern "C" fn zcash_ffi_read_transaction_memos(request_ptr: *const c_char) -> *mut c_char {
    ffi_guard(panic_json, || {
        let request = match c_str_to_str(request_ptr) {
            Ok(s) => s,
            Err(FfiStringError::Null) => return json_err("null_pointer", "null request pointer"),
            Err(FfiStringError::MalformedUtf8) => {
                return json_err("malformed_utf8", "request is not valid UTF-8")
            }
        };
        let value: Value = match serde_json::from_str(request) {
            Ok(v) => v,
            Err(_) => return json_err("invalid_json", "request is not valid JSON"),
        };
        match memo_read::read_transaction_memos_json(&value) {
            Ok(v) => json_success(v),
            Err((category, message)) => json_err(&category, &message),
        }
    })
}

#[no_mangle]
pub extern "C" fn zcash_ffi_compact_blocks_from_raw_blocks(
    request_ptr: *const c_char,
) -> *mut c_char {
    ffi_guard(panic_json, || {
        let request = match c_str_to_str(request_ptr) {
            Ok(s) => s,
            Err(FfiStringError::Null) => return json_err("null_pointer", "null request pointer"),
            Err(FfiStringError::MalformedUtf8) => {
                return json_err("malformed_utf8", "request is not valid UTF-8")
            }
        };
        let value: Value = match serde_json::from_str(request) {
            Ok(v) => v,
            Err(_) => return json_err("invalid_json", "request is not valid JSON"),
        };
        match compact_block_adapter::compact_blocks_from_raw_blocks_json(&value) {
            Ok(v) => json_success(v),
            Err((category, message)) => json_err(&category, &message),
        }
    })
}

#[no_mangle]
pub extern "C" fn zcash_ffi_build_orchard_transaction(request_ptr: *const c_char) -> *mut c_char {
    ffi_guard(panic_json, || {
        let request = match c_str_to_str(request_ptr) {
            Ok(s) => s,
            Err(FfiStringError::Null) => return json_err("null_pointer", "null request pointer"),
            Err(FfiStringError::MalformedUtf8) => {
                return json_err("malformed_utf8", "request is not valid UTF-8")
            }
        };

        #[cfg(not(feature = "orchard-tx-build"))]
        {
            let _ = request;
            json_err(
                "experimental_feature_disabled",
                "Orchard transaction building requires the experimental \
             'orchard-tx-build' native feature, which is disabled in this build",
            )
        }

        #[cfg(feature = "orchard-tx-build")]
        {
            let value: Value = match serde_json::from_str(request) {
                Ok(v) => v,
                Err(_) => return json_err("invalid_json", "request is not valid JSON"),
            };
            match orchard_build::build_orchard_transaction_json(&value) {
                Ok(v) => json_success(v),
                Err((category, message)) => json_err(&category, &message),
            }
        }
    })
}

#[no_mangle]
pub extern "C" fn zcash_ffi_plan_zip318_migration(request_ptr: *const c_char) -> *mut c_char {
    ffi_guard(panic_json, || {
        let request = match c_str_to_str(request_ptr) {
            Ok(s) => s,
            Err(FfiStringError::Null) => return json_err("null_pointer", "null request pointer"),
            Err(FfiStringError::MalformedUtf8) => {
                return json_err("malformed_utf8", "request is not valid UTF-8")
            }
        };

        #[cfg(not(feature = "ironwood-tx-build"))]
        {
            let _ = request;
            json_err(
                "experimental_feature_disabled",
                "Planning a ZIP 318 migration requires the experimental 'ironwood-tx-build' native \
             feature, which is disabled in this build",
            )
        }

        #[cfg(feature = "ironwood-tx-build")]
        {
            let value: Value = match serde_json::from_str(request) {
                Ok(v) => v,
                Err(_) => return json_err("invalid_json", "request is not valid JSON"),
            };
            match zip318::plan_zip318_migration_json(&value) {
                Ok(v) => json_success(v),
                Err((category, message)) => json_err(&category, &message),
            }
        }
    })
}

#[no_mangle]
pub extern "C" fn zcash_ffi_build_zip318_preparation(request_ptr: *const c_char) -> *mut c_char {
    ffi_guard(panic_json, || {
        let request = match c_str_to_str(request_ptr) {
            Ok(s) => s,
            Err(FfiStringError::Null) => return json_err("null_pointer", "null request pointer"),
            Err(FfiStringError::MalformedUtf8) => {
                return json_err("malformed_utf8", "request is not valid UTF-8")
            }
        };

        #[cfg(not(feature = "ironwood-tx-build"))]
        {
            let _ = request;
            json_err(
                "experimental_feature_disabled",
                "Building a ZIP 318 preparation transaction requires the experimental 'ironwood-tx-build' native \
             feature, which is disabled in this build",
            )
        }

        #[cfg(feature = "ironwood-tx-build")]
        {
            let value: Value = match serde_json::from_str(request) {
                Ok(v) => v,
                Err(_) => return json_err("invalid_json", "request is not valid JSON"),
            };
            match zip318::build_zip318_preparation_json(&value) {
                Ok(v) => json_success(v),
                Err((category, message)) => json_err(&category, &message),
            }
        }
    })
}

#[no_mangle]
pub extern "C" fn zcash_ffi_build_ironwood_transaction(request_ptr: *const c_char) -> *mut c_char {
    ffi_guard(panic_json, || {
        let request = match c_str_to_str(request_ptr) {
            Ok(s) => s,
            Err(FfiStringError::Null) => return json_err("null_pointer", "null request pointer"),
            Err(FfiStringError::MalformedUtf8) => {
                return json_err("malformed_utf8", "request is not valid UTF-8")
            }
        };

        #[cfg(not(feature = "ironwood-tx-build"))]
        {
            let _ = request;
            json_err(
                "experimental_feature_disabled",
                "Ironwood transaction building requires the experimental \
             'ironwood-tx-build' native feature, which is disabled in this build",
            )
        }

        #[cfg(feature = "ironwood-tx-build")]
        {
            let value: Value = match serde_json::from_str(request) {
                Ok(v) => v,
                Err(_) => return json_err("invalid_json", "request is not valid JSON"),
            };
            match ironwood_build::build_ironwood_transaction_json(&value) {
                Ok(v) => json_success(v),
                Err((category, message)) => json_err(&category, &message),
            }
        }
    })
}

#[cfg(any(
    feature = "transparent-tx-build",
    feature = "orchard-tx-build",
    feature = "ironwood-tx-build",
    feature = "sapling-spend-build"
))]
mod prover_shims;

#[cfg(feature = "transparent-tx-build")]
mod transparent_build;

/// Regtest with a movable NU6.3 height, so pre-activation Orchard notes can exist (ZIP 258).
mod staged_regtest;

mod memo_read;

mod compact_block_adapter;

#[cfg(any(feature = "orchard-tx-build", feature = "ironwood-tx-build"))]
mod recipient_expiry;

#[cfg(feature = "orchard-tx-build")]
mod orchard_build;

#[cfg(feature = "ironwood-tx-build")]
mod ironwood_build;

#[cfg(feature = "ironwood-tx-build")]
mod zip318;

#[cfg(feature = "sapling-spend-build")]
mod sapling_build;

#[cfg(any(
    feature = "sapling-spend-build",
    feature = "orchard-note-discovery",
    feature = "ironwood-note-discovery"
))]
mod witness_completion;

fn read_full_transaction(bytes: &[u8]) -> Result<Transaction, ()> {
    let mut cursor = std::io::Cursor::new(bytes);
    let tx = Transaction::read(&mut cursor, BranchId::Nu5).map_err(|_| ())?;
    if cursor.position() as usize != bytes.len() {
        return Err(());
    }
    Ok(tx)
}

fn decode_transaction_json(bytes: &[u8], network: NetworkType) -> Result<Value, ()> {
    let tx = read_full_transaction(bytes)?;

    let is_coinbase = zcash_primitives::transaction::coinbase::is_coinbase(&tx);
    let transparent = match tx.transparent_bundle() {
        Some(b) => {
            let inputs = b
                .vin()
                .iter()
                .map(|input| {
                    json!({
                        "prevout_txid": zcash_protocol::TxId::from_bytes(*input.prevout().hash()).to_string(),
                        "prevout_index": input.prevout().n(),
                    })
                })
                .collect::<Vec<_>>();
            let outputs = b
                .vout()
                .iter()
                .enumerate()
                .map(|(index, output)| {
                    let address = output.recipient_address().map(|address| match address {
                        TransparentAddress::PublicKeyHash(hash) => {
                            ZcashAddress::from_transparent_p2pkh(network, hash).encode()
                        }
                        TransparentAddress::ScriptHash(hash) => {
                            ZcashAddress::from_transparent_p2sh(network, hash).encode()
                        }
                    });
                    json!({
                        "output_index": index,
                        "address": address,
                        "script_hex": hex::encode(&output.script_pubkey().0.0),
                        "value_zatoshis": output.value().into_u64(),
                    })
                })
                .collect::<Vec<_>>();
            json!({
                "present": true,
                "has_pq": b.has_pq(),
                "vin": b.vin().len(),
                "vout": b.vout().len(),
                "is_coinbase": is_coinbase,
                "inputs": inputs,
                "outputs": outputs,
            })
        }
        None => json!({
            "present": false,
            "vin": 0,
            "vout": 0,
            "is_coinbase": is_coinbase,
            "inputs": [],
            "outputs": [],
        }),
    };
    let sapling = match tx.sapling_bundle() {
        Some(b) => json!({
            "present": true,
            "spends": b.shielded_spends().len(),
            "outputs": b.shielded_outputs().len(),
        }),
        None => json!({ "present": false, "spends": 0, "outputs": 0 }),
    };
    let orchard = match tx.orchard_bundle() {
        Some(b) => json!({
            "present": true,
            "actions": b.actions().len(),
        }),
        None => json!({ "present": false, "actions": 0 }),
    };
    let ironwood = match tx.ironwood_bundle() {
        Some(b) => json!({
            "present": true,
            "actions": b.actions().len(),
        }),
        None => json!({ "present": false, "actions": 0 }),
    };
    let sprout = match tx.sprout_bundle() {
        Some(b) => json!({
            "present": true,
            "joinsplits": b.joinsplits.len(),
        }),
        None => json!({ "present": false, "joinsplits": 0 }),
    };

    // Versions from v5 serialize the branch id; earlier versions report null.
    let (branch_label, branch_hex) = match tx.version() {
        TxVersion::V5 | TxVersion::V6 | TxVersion::V7 => {
            let branch = tx.consensus_branch_id();
            (
                Value::from(branch_id_label(branch)),
                Value::from(format!("{:08x}", u32::from(branch))),
            )
        }
        _ => (Value::Null, Value::Null),
    };

    Ok(json!({
        "network": network_type_label(network),
        "txid": tx.txid().to_string(),
        "version": tx_version_label(tx.version()),
        "header": tx.version().header(),
        "version_group_id": tx.version().version_group_id(),
        "consensus_branch_id": branch_label,
        "consensus_branch_id_hex": branch_hex,
        "lock_time": tx.lock_time(),
        "expiry_height": u32::from(tx.expiry_height()),
        "transparent": transparent,
        "sapling": sapling,
        "orchard": orchard,
        "ironwood": ironwood,
        "sprout": sprout,
    }))
}

fn tx_version_label(version: TxVersion) -> &'static str {
    match version {
        TxVersion::Sprout(_) => "sprout",
        TxVersion::V3 => "v3",
        TxVersion::V4 => "v4",
        TxVersion::V5 => "v5",
        TxVersion::V6 => "v6",
        TxVersion::V7 => "v7",
    }
}

#[cfg(any(
    feature = "orchard-note-discovery",
    feature = "ironwood-note-discovery"
))]
fn orchard_value_pool_label(pool: orchard::ValuePool) -> &'static str {
    match pool {
        orchard::ValuePool::Orchard => "orchard",
        orchard::ValuePool::Ironwood => "ironwood",
    }
}

fn branch_id_label(branch: BranchId) -> &'static str {
    match branch {
        BranchId::Sprout => "sprout",
        BranchId::Overwinter => "overwinter",
        BranchId::Sapling => "sapling",
        BranchId::Blossom => "blossom",
        BranchId::Heartwood => "heartwood",
        BranchId::Canopy => "canopy",
        BranchId::Nu5 => "nu5",
        BranchId::Nu6 => "nu6",
        BranchId::Nu6_1 => "nu6.1",
        BranchId::Nu6_2 => "nu6.2",
        BranchId::Nu6_3 => "nu6.3",
        BranchId::Nu7 => "nu7",
        BranchId::Nu8 => "nu8",
    }
}

#[cfg(test)]
mod tests;
