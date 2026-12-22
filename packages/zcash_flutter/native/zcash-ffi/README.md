# zcash-ffi

C ABI over the librustzcash crates, used by `zcash_ffi`. Most exports return
a JSON string (`{"ffi_result_version":1,"status":"ok"|"error",...}`); the
caller frees every returned string with `zcash_ffi_free_string`.
`tests/abi_surface.rs` lists the exported symbols.

Features:

| Feature | Default | Enables |
|---|---|---|
| `ironwood-tx-build` | yes | the wallet database, ZIP 318 planning, timing and fees, and `zcash_ffi_fund_regtest_wallet` |
| `deterministic-build-rng` | no | accepts `rng_seed` in a ZIP 318 plan request (tests only) |
The minimum Rust version is 1.91.
