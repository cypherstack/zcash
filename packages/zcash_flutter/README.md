# zcash_flutter

`dart:ffi` bindings over the `zcash-ffi` crate (`native/zcash-ffi`): key
derivation, an encrypted wallet database, payments and ZIP 318 migration.
Re-exports `package:zcash`.

A wallet is one encrypted file, librustzcash's `zcash_client_sqlite` over
SQLCipher, which `accessWalletDatabase` creates, opens and drives. It keeps
the notes, the witnesses and the transparent coins, chooses what a payment
spends, and proves and signs it. The application reads the chain, with
`LightwalletdClient` for instance, hands the database the compact blocks, and
keeps the 32-byte key of the file in the platform's secure storage. The blocks
need their transparent data, which a server has from version 0.5.0 of the
lightwallet protocol on: lightwalletd 0.5.4 or newer, or Zaino.

```dart
import 'dart:typed_data';

import 'package:zcash_flutter/zcash_flutter.dart';

Future<void> open(String path, Uint8List key, String fingerprint) async {
  final wallet = await accessWalletDatabase({
    'op': 'open',
    'path': path,
    'wallet': 'my-wallet',
    'fingerprint': fingerprint,
    'network': 'main',
  }, key);
  final handle = wallet['handle'];
  print(await accessWalletDatabase({'op': 'info', 'handle': handle}));
  await accessWalletDatabase({'op': 'close', 'handle': handle});
}
```

`example/lib/device_check.dart` creates a store, initializes it with a viewing
key and a birthday, and scans a block.

The build hook compiles the crate with cargo as a code asset for the host,
Android and iOS, so [rustup](https://rustup.rs) must be on `PATH`. The hook
installs the Rust release named in `native/zcash-ffi/rust-toolchain.toml` and
builds with it; rustup needs no default toolchain. It uses the fixed production-wallet feature profile exported as
`productionWalletNativeFeatureProfile`. Applications can call
`requireProductionWalletNativeCapabilities(nativeCapabilities())` during
initialization to fail clearly if an overridden library lacks that profile.
`ZCASH_FFI_LIB` overrides the library at runtime.

The library carries SQLCipher, which it builds from source. What that needs
of the build host depends on the target:

- macOS and iOS: nothing more. SQLCipher uses the system's crypto.
- Linux: the development files of OpenSSL (`libssl-dev` on Debian and
  Ubuntu). The library links `libcrypto.so.3`, which has to be present where
  the application runs.
- Android and Windows: Perl, because OpenSSL is built from source and linked
  in. On Windows it has to be a full Perl such as
  [Strawberry Perl](https://strawberryperl.com), ahead of the one Git for
  Windows ships on `PATH`: OpenSSL's configuration does not run on Git's.
  And the path of the application's directory can have 45 characters at most:
  OpenSSL does not build under a longer one.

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
