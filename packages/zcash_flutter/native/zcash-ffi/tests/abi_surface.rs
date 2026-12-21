const LIB_RS: &str = include_str!("../src/lib.rs");

const EXPECTED_SYMBOLS: &[&str] = &[
    "zcash_ffi_address_type",
    "zcash_ffi_build_ironwood_transaction",
    "zcash_ffi_build_orchard_transaction",
    "zcash_ffi_build_sapling_transaction",
    "zcash_ffi_build_transparent_transaction",
    "zcash_ffi_build_zip318_preparation",
    "zcash_ffi_capabilities",
    "zcash_ffi_classify_transparent_address",
    "zcash_ffi_classify_transparent_script",
    "zcash_ffi_compact_blocks_from_raw_blocks",
    "zcash_ffi_decode_address",
    "zcash_ffi_decode_transaction",
    "zcash_ffi_estimate_scan_work",
    "zcash_ffi_free_string",
    "zcash_ffi_hex_decode",
    "zcash_ffi_is_shielded_address",
    "zcash_ffi_is_transparent_address",
    "zcash_ffi_mnemonic_from_entropy",
    "zcash_ffi_mnemonic_to_seed",
    "zcash_ffi_network_constants",
    "zcash_ffi_plan_zip318_migration",
    "zcash_ffi_read_note_memo",
    "zcash_ffi_read_transaction_memos",
    "zcash_ffi_scan_compact_blocks",
    "zcash_ffi_seed_to_account_metadata",
    "zcash_ffi_seed_to_account_ufvk",
    "zcash_ffi_seed_to_sapling_spending_key",
    "zcash_ffi_seed_to_transparent_xpub",
    "zcash_ffi_seed_to_viewing_keys",
    "zcash_ffi_solve_equihash",
    "zcash_ffi_transaction_txid",
    "zcash_ffi_transparent_address",
    "zcash_ffi_transparent_address_from_ivk",
    "zcash_ffi_ufvk_to_address",
    "zcash_ffi_unified_address_receivers",
    "zcash_ffi_validate_key",
    "zcash_ffi_version",
    "zcash_ffi_wallet_db",
];

fn exported_symbols() -> Vec<String> {
    const MARKER: &str = "extern \"C\" fn ";
    let mut names = Vec::new();
    for (idx, _) in LIB_RS.match_indices(MARKER) {
        let rest = &LIB_RS[idx + MARKER.len()..];
        let name: String = rest
            .chars()
            .take_while(|c| c.is_alphanumeric() || *c == '_')
            .collect();
        if !name.is_empty() {
            names.push(name);
        }
    }
    names.sort();
    names.dedup();
    names
}

#[test]
fn no_mangle_marks_every_export() {
    let extern_count = LIB_RS.matches("extern \"C\" fn ").count();
    let no_mangle_count = LIB_RS.matches("#[no_mangle]").count();
    assert_eq!(
        extern_count, no_mangle_count,
        "every `extern \"C\" fn` must be paired with `#[no_mangle]` to be a \
         stable exported symbol (found {extern_count} extern fns, \
         {no_mangle_count} #[no_mangle] attributes)"
    );
}

#[test]
fn exported_symbol_set_is_pinned() {
    let actual = exported_symbols();
    let expected: Vec<String> = EXPECTED_SYMBOLS.iter().map(|s| s.to_string()).collect();

    let missing: Vec<&String> = expected.iter().filter(|s| !actual.contains(s)).collect();
    let unexpected: Vec<&String> = actual.iter().filter(|s| !expected.contains(s)).collect();

    assert!(
        missing.is_empty() && unexpected.is_empty(),
        "exported C ABI surface drifted from the pinned list.\n  missing (in \
         expected list, not in source): {missing:?}\n  unexpected (in source, \
         not in expected list): {unexpected:?}\n\nThis is an ABI change. Update \
         EXPECTED_SYMBOLS in the same commit."
    );

    assert_eq!(
        actual.len(),
        EXPECTED_SYMBOLS.len(),
        "duplicate or miscounted symbols: {actual:?}"
    );
}

/// A panic that unwinds out of an export aborts the process, so every
/// export runs its body under `ffi_guard`.
#[test]
fn every_export_runs_under_the_panic_guard() {
    const MARKER: &str = "extern \"C\" fn ";
    let mut unguarded = Vec::new();
    for (idx, _) in LIB_RS.match_indices(MARKER) {
        let rest = &LIB_RS[idx + MARKER.len()..];
        let name: String = rest
            .chars()
            .take_while(|c| c.is_alphanumeric() || *c == '_')
            .collect();
        let body = &rest[rest.find('{').expect("an export has a body") + 1..];
        if !body.trim_start().starts_with("ffi_guard(") {
            unguarded.push(name);
        }
    }
    assert!(
        unguarded.is_empty(),
        "these exports do not run their body under ffi_guard: {unguarded:?}"
    );
}

#[test]
fn experimental_exports_are_always_present() {
    let symbols = exported_symbols();
    for gated_behavior_export in [
        "zcash_ffi_build_transparent_transaction",
        "zcash_ffi_build_sapling_transaction",
        "zcash_ffi_build_orchard_transaction",
        "zcash_ffi_build_ironwood_transaction",
        "zcash_ffi_plan_zip318_migration",
        "zcash_ffi_build_zip318_preparation",
    ] {
        assert!(
            symbols.contains(&gated_behavior_export.to_string()),
            "{gated_behavior_export} must be exported in every build (behavior \
             is feature-gated, the symbol is not)"
        );
    }
}
