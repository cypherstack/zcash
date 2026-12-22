#![cfg(all(
    feature = "ironwood-tx-build",
    not(feature = "deterministic-build-rng")
))]

use std::ffi::{CStr, CString};

/// A caller's `rng_seed` makes a migration plan reproducible, so only a library built with
/// `deterministic-build-rng` takes one.
#[test]
fn a_plan_refuses_a_seed_without_the_test_feature() {
    let request = format!(
        r#"{{"network":"regtest","regtest_nu63_activation_height":1,"tip_height":10,
             "note_values":[1000000],"rng_seed":"{}"}}"#,
        "0a".repeat(32),
    );
    let request = CString::new(request).unwrap();
    let ptr = zcash_ffi::zcash_ffi_plan_zip318_migration(request.as_ptr());
    let out = unsafe { CStr::from_ptr(ptr) }.to_str().unwrap().to_owned();
    unsafe { zcash_ffi::zcash_ffi_free_string(ptr) };
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["status"], "error", "{v}");
    assert_eq!(v["category"], "rng_seed_not_permitted", "{v}");
}
