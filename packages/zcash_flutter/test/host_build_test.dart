@TestOn('vm')
library;

import 'dart:io';

import 'package:path/path.dart' as path;
import 'package:test/test.dart';

import 'package:zcash_flutter/src/hook/host_build.dart';
import 'package:zcash_flutter/src/hook/rustup.dart';

void main() {
  test('macOS SQLCipher builds use the SDK-aware compiler for that target', () {
    expect(hostCargoEnvironment('aarch64-apple-darwin'), {
      'CC_aarch64_apple_darwin': '/usr/bin/clang',
    });
    expect(hostCargoEnvironment('x86_64-apple-darwin'), {
      'CC_x86_64_apple_darwin': '/usr/bin/clang',
    });
    expect(hostCargoEnvironment('x86_64-unknown-linux-gnu'), isEmpty);
    expect(hostCargoEnvironment('x86_64-pc-windows-msvc'), isEmpty);
  });

  test('builds with the release the crate pins', () {
    expect(
      pinnedRustToolchain('native/zcash-ffi'),
      matches(RegExp(r'^\d+\.\d+\.\d+$')),
    );

    final crate = Directory.systemTemp.createTempSync('zcash_ffi_pin_');
    addTearDown(() => crate.deleteSync(recursive: true));
    File(
      '${crate.path}/rust-toolchain.toml',
    ).writeAsStringSync('[toolchain]\nprofile = "minimal"\n');
    expect(() => pinnedRustToolchain(crate.path), throwsStateError);
  });

  test('maps every desktop target to its Rust triple', () {
    expect(hostRustTriple('linux', 'x64'), 'x86_64-unknown-linux-gnu');
    expect(hostRustTriple('linux', 'arm64'), 'aarch64-unknown-linux-gnu');
    expect(hostRustTriple('linux', 'riscv64'), 'riscv64gc-unknown-linux-gnu');
    expect(hostRustTriple('macos', 'x64'), 'x86_64-apple-darwin');
    expect(hostRustTriple('macos', 'arm64'), 'aarch64-apple-darwin');
    expect(hostRustTriple('windows', 'x64'), 'x86_64-pc-windows-msvc');
    expect(hostRustTriple('windows', 'arm64'), 'aarch64-pc-windows-msvc');
    expect(() => hostRustTriple('android', 'arm64'), throwsArgumentError);
    expect(() => hostRustTriple('linux', 'ia32'), throwsArgumentError);
  });

  test('looks for a host build under the profile directory', () {
    expect(
      hostLibraryPath(
        targetDir: '/out',
        rustTriple: 'x86_64-unknown-linux-gnu',
        hostTriple: 'x86_64-unknown-linux-gnu',
        libraryFileName: 'libzcash_ffi.so',
        release: true,
      ),
      path.join('/out', 'release', 'libzcash_ffi.so'),
    );
    expect(
      hostLibraryPath(
        targetDir: '/out',
        rustTriple: 'x86_64-unknown-linux-gnu',
        hostTriple: 'x86_64-unknown-linux-gnu',
        libraryFileName: 'libzcash_ffi.so',
        release: false,
      ),
      path.join('/out', 'debug', 'libzcash_ffi.so'),
    );
  });

  test('looks for a cross build under the triple directory', () {
    expect(
      hostLibraryPath(
        targetDir: '/out',
        rustTriple: 'x86_64-apple-darwin',
        hostTriple: 'aarch64-apple-darwin',
        libraryFileName: 'libzcash_ffi.dylib',
        release: true,
      ),
      path.join('/out', 'x86_64-apple-darwin', 'release', 'libzcash_ffi.dylib'),
    );
  });

  test('names a path that is too long for OpenSSL on Windows', () {
    const object =
        r'\build\openssl-sys-0123456789abcdef\out\openssl-build\build\src'
        r'\providers\implementations\ciphers'
        r'\libdefault-lib-cipher_aes_cbc_hmac_sha512_etm_hw.obj';
    final longest = r'C:\'.padRight(259 - object.length, 'a');

    expect(windowsPathHint(longest), isEmpty);
    expect(
      windowsPathHint('${longest}aa'),
      allOf(contains('${longest}aa'), contains('shorter by 2 or more')),
    );
  });

  test('host Cargo builds use the production wallet feature profile', () {
    expect(
      hostCargoBuildArguments(
        manifestDir: '/crate',
        targetDir: '/out',
        rustTriple: 'x86_64-unknown-linux-gnu',
        cross: false,
        release: true,
      ),
      containsAllInOrder([
        '--locked',
        '--no-default-features',
        '--features',
        'ironwood-tx-build',
      ]),
    );
  });
}
