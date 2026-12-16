# zcash_flutter

`dart:ffi` bindings over the `zcash-ffi` crate (`native/zcash-ffi`): key
derivation, compact-block scanning, transaction building and lightwalletd sync.
Re-exports `package:zcash`.

The build hook compiles the crate with cargo as a code asset for the host,
Android and iOS, so [rustup](https://rustup.rs) must be on `PATH`. The hook
installs the Rust release named in `native/zcash-ffi/rust-toolchain.toml` and
builds with it; rustup needs no default toolchain. It uses the fixed production-wallet feature profile exported as
`productionWalletNativeFeatureProfile`. Applications can call
`requireProductionWalletNativeCapabilities(nativeCapabilities())` during
initialization to fail clearly if an overridden library lacks that profile.
`ZCASH_FFI_LIB` overrides the library at runtime.

An application that depends on this package but has no Zcash wallets can skip
the native build. Nothing is compiled or bundled, and any call into the native
library fails to find it:

```yaml
hooks:
  user_defines:
    zcash_flutter:
      enabled: false
```

To build another copy of the crate, such as a local checkout with a change
to try in an application, name its directory in the application's pubspec.
A relative path is taken from the pubspec's directory. `cargo_profile` is
`release` (the default) or `debug`:

```yaml
hooks:
  user_defines:
    zcash_flutter:
      manifest_dir: ../zcash/packages/zcash_flutter/native/zcash-ffi
      cargo_profile: debug
```

`example/` is a Flutter app and device check. The developer CLI lives in the
repository as `packages/zcash_cli` and is not published.
