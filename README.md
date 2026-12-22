# zcash

Dart packages for Zcash wallets, backed by a Rust FFI crate.

- `packages/zcash`: pure Dart models, node clients (Zebra, lightwalletd)
  and the generated lightwalletd protobuf types.
- `packages/zcash_flutter`: `dart:ffi` bindings and build hooks over
  `packages/zcash_flutter/native/zcash-ffi`, with a Flutter example app and
  device check under `example/`.
- `packages/zcash_cli`: unpublished developer CLI over `zcash_flutter`.

## Build and test

```sh
dart pub get
dart run melos bootstrap
dart run melos run analyze
dart run melos run test

cd packages/zcash_flutter/native/zcash-ffi
cargo test --release                 # default features
cargo test --release --all-features
cargo clippy --all-targets --all-features
```

## Live suites

The suites in `packages/zcash_flutter/test/integration` skip unless enabled. They
run a regtest chain from local binaries, and pass with zebrad 7.0.0 and
lightwalletd 0.6.1:

```sh
export ZEBRA_INTEGRATION=1 LIGHTWALLETD_INTEGRATION=1
export ZEBRA_BIN=/path/to/zebrad
export LIGHTWALLETD_BIN=/path/to/lightwalletd
cd packages/zcash_flutter

# The wallet database suites use the library the build hook makes.
# Leave ZCASH_FFI_LIB unset for them.
dart test -j 1 test/integration/zebra_spend_material_live_test.dart
dart test -j 1 test/integration/zebra_zip318_transfer_live_test.dart

# This one needs a library of its own.
export ZCASH_FFI_LIB=/path/to/libzcash_ffi.dylib
dart test -j 1 test/integration/zebra_ironwood_live_test.dart
```

`zebra_zip318_transfer_live_test.dart` fails with `ZCASH_FFI_LIB` set to another
library than the hook's: a ZIP 318 plan is previewed in the library the bindings
load and committed in the one the wallet database loads, and a plan is known
only to the library that previewed it.

Build `ZCASH_FFI_LIB` with
`cargo build --release --features orchard-tx-build`.

Two native tests of a Sapling move in `native/zcash-ffi/src/tests.rs` skip unless
`ZCASH_SAPLING_SPEND_PARAMS` and `ZCASH_SAPLING_OUTPUT_PARAMS` name the Sapling
parameters: the concatenated `sapling-spend-{1..5}.params` from
the `wagyu-zcash-parameters-{1..5}` crates (sha256 `8e48ffd2…c13`) and
`sapling-output-1.params` from `wagyu-zcash-parameters-6` (sha256 `2f0ebbcb…0e4`).
