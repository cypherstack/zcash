import 'dart:io';

import 'package:path/path.dart' as path;

import '../production_native_profile.dart';
import 'rustup.dart';

({String rustTriple, String clangTarget}) androidTarget(String architecture) =>
    switch (architecture) {
      'arm64' => (
        rustTriple: 'aarch64-linux-android',
        clangTarget: 'aarch64-linux-android',
      ),
      'arm' => (
        rustTriple: 'armv7-linux-androideabi',
        clangTarget: 'armv7a-linux-androideabi',
      ),
      'x64' => (
        rustTriple: 'x86_64-linux-android',
        clangTarget: 'x86_64-linux-android',
      ),
      'ia32' => (
        rustTriple: 'i686-linux-android',
        clangTarget: 'i686-linux-android',
      ),
      _ => throw ArgumentError.value(
        architecture,
        'architecture',
        'not an Android architecture zcash-ffi builds for',
      ),
    };

/// Makes cargo build with [clang], the one of the NDK. The NDK's wrapper for
/// each target and API level is a shell script, which does not run on Windows.
Map<String, String> androidCargoEnvironment({
  required String clang,
  required String rustTriple,
  required String clangTarget,
  required int ndkApi,
}) {
  final target = '--target=$clangTarget$ndkApi';
  final triple = rustTriple.replaceAll('-', '_');
  final tripleUpper = triple.toUpperCase();
  return {
    'CARGO_TARGET_${tripleUpper}_LINKER': clang,
    'CARGO_TARGET_${tripleUpper}_RUSTFLAGS':
        '-C link-arg=$target -C link-arg=-Wl,-z,max-page-size=16384',
    'CC_$triple': clang,
    'CFLAGS_$triple': target,
    'AR_$triple': path.join(path.dirname(clang), 'llvm-ar'),
  };
}

List<String> androidCargoBuildArguments({
  required String manifestDir,
  required String targetDir,
  required String rustTriple,
  required bool release,
}) => [
  'build',
  '--locked',
  '--lib',
  ...productionWalletNativeFeatureProfile.cargoArguments,
  if (release) '--release',
  '--target',
  rustTriple,
  '--manifest-path',
  path.join(manifestDir, 'Cargo.toml'),
  '--target-dir',
  targetDir,
];

Future<String> buildAndroidLibrary({
  required String manifestDir,
  required String targetDir,
  required String architecture,
  required int ndkApi,
  required Uri? cCompiler,
  required bool release,
}) async {
  final target = androidTarget(architecture);
  if (cCompiler == null) {
    throw StateError(
      'building zcash-ffi for Android needs the NDK toolchain, and the build '
      'hook was not given one (code config has no cCompiler)',
    );
  }

  final toolchain = pinnedRustToolchain(manifestDir);
  await ensureRustToolchain(toolchain);
  await ensureRustTarget(toolchain, target.rustTriple);

  final result = await runRust(
    toolchain,
    'cargo',
    androidCargoBuildArguments(
      manifestDir: manifestDir,
      targetDir: targetDir,
      rustTriple: target.rustTriple,
      release: release,
    ),
    workingDirectory: manifestDir,
    environment: androidCargoEnvironment(
      clang: cCompiler.toFilePath(),
      rustTriple: target.rustTriple,
      clangTarget: target.clangTarget,
      ndkApi: ndkApi,
    ),
  );
  if (result.exitCode != 0) {
    throw StateError(
      'cargo build for ${target.rustTriple} failed (${result.exitCode}):\n'
      '${result.stderr}',
    );
  }

  final library = path.join(
    targetDir,
    target.rustTriple,
    release ? 'release' : 'debug',
    'libzcash_ffi.so',
  );
  if (!File(library).existsSync()) {
    throw StateError('cargo build succeeded but $library does not exist');
  }
  return library;
}
