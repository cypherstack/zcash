@TestOn('vm')
library;

import 'package:test/test.dart';

import 'package:zcash_flutter/src/hook/android_build.dart';

void main() {
  test('maps every Android ABI to its Rust triple and clang target', () {
    expect(androidTarget('arm64'), (
      rustTriple: 'aarch64-linux-android',
      clangTarget: 'aarch64-linux-android',
    ));
    expect(androidTarget('arm'), (
      rustTriple: 'armv7-linux-androideabi',
      clangTarget: 'armv7a-linux-androideabi',
    ));
    expect(androidTarget('x64').rustTriple, 'x86_64-linux-android');
    expect(androidTarget('ia32').rustTriple, 'i686-linux-android');
    expect(() => androidTarget('riscv64'), throwsArgumentError);
  });

  test('builds with the clang of the NDK for the target and API level', () {
    final env = androidCargoEnvironment(
      clang: '/ndk/bin/clang',
      rustTriple: 'armv7-linux-androideabi',
      clangTarget: 'armv7a-linux-androideabi',
      ndkApi: 24,
    );
    const target = '--target=armv7a-linux-androideabi24';
    expect(
      env['CARGO_TARGET_ARMV7_LINUX_ANDROIDEABI_LINKER'],
      '/ndk/bin/clang',
    );
    expect(env['CC_armv7_linux_androideabi'], '/ndk/bin/clang');
    expect(env['CFLAGS_armv7_linux_androideabi'], target);
    expect(env['AR_armv7_linux_androideabi'], '/ndk/bin/llvm-ar');
    expect(
      env['CARGO_TARGET_ARMV7_LINUX_ANDROIDEABI_RUSTFLAGS'],
      allOf(contains('link-arg=$target '), contains('max-page-size=16384')),
    );
  });

  test('Android Cargo builds use the production wallet feature profile', () {
    expect(
      androidCargoBuildArguments(
        manifestDir: '/crate',
        targetDir: '/out',
        rustTriple: 'aarch64-linux-android',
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
