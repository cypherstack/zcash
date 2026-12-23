import 'dart:io';

import 'package:path/path.dart' as path;

import '../production_native_profile.dart';
import 'rustup.dart';

/// Maps a code-assets OS and architecture to the Rust target triple for a
/// desktop build.
String hostRustTriple(String os, String architecture) =>
    switch ((os, architecture)) {
      ('linux', 'x64') => 'x86_64-unknown-linux-gnu',
      ('linux', 'arm64') => 'aarch64-unknown-linux-gnu',
      ('linux', 'riscv64') => 'riscv64gc-unknown-linux-gnu',
      ('macos', 'x64') => 'x86_64-apple-darwin',
      ('macos', 'arm64') => 'aarch64-apple-darwin',
      ('windows', 'x64') => 'x86_64-pc-windows-msvc',
      ('windows', 'arm64') => 'aarch64-pc-windows-msvc',
      _ => throw ArgumentError.value(
        '$os/$architecture',
        'target',
        'not a desktop target zcash-ffi builds for',
      ),
    };

/// The triple the rustc of [toolchain] was built for, from `rustc -vV`.
Future<String> rustcHostTriple(String toolchain) async {
  final result = await runRust(toolchain, 'rustc', ['-vV']);
  if (result.exitCode != 0) {
    throw StateError('rustc -vV failed (${result.exitCode}): ${result.stderr}');
  }
  const prefix = 'host: ';
  final line = (result.stdout as String)
      .split('\n')
      .map((line) => line.trim())
      .firstWhere(
        (line) => line.startsWith(prefix),
        orElse: () =>
            throw StateError('rustc -vV did not report a host triple'),
      );
  return line.substring(prefix.length).trim();
}

/// Where cargo leaves the library for [rustTriple], relative to the target
/// directory. A host build has no triple component.
String hostLibraryPath({
  required String targetDir,
  required String rustTriple,
  required String hostTriple,
  required String libraryFileName,
  required bool release,
}) => path.joinAll([
  targetDir,
  if (rustTriple != hostTriple) rustTriple,
  release ? 'release' : 'debug',
  libraryFileName,
]);

List<String> hostCargoBuildArguments({
  required String manifestDir,
  required String targetDir,
  required String rustTriple,
  required bool cross,
  required bool release,
}) => [
  'build',
  '--locked',
  '--lib',
  ...productionWalletNativeFeatureProfile.cargoArguments,
  if (release) '--release',
  if (cross) ...['--target', rustTriple],
  '--manifest-path',
  path.join(manifestDir, 'Cargo.toml'),
  '--target-dir',
  targetDir,
];

/// Flutter's Xcode environment puts the toolchain directory ahead of the
/// SDK-aware compiler shim. The bare compiler cannot find the system headers
/// needed by SQLCipher. Scope the shim to this Cargo target.
Map<String, String> hostCargoEnvironment(String triple) => {
  if (triple.endsWith('-apple-darwin'))
    'CC_${triple.replaceAll('-', '_')}': '/usr/bin/clang',
};

/// The end of the error of a build that failed on Windows, when cargo's
/// [profileDir] is too long for OpenSSL. Its longest object file is 150
/// characters below that directory, and the compiler, which says nothing of
/// it, writes no path of more than 259.
String windowsPathHint(String profileDir) {
  final excess = profileDir.length + 150 - 259;
  return excess <= 0
      ? ''
      : '\nOn Windows OpenSSL cannot be built in $profileDir, which is too '
            'long. Move the application to a folder whose path is shorter by '
            '$excess or more characters.';
}

Future<String> buildHostLibrary({
  required String manifestDir,
  required String targetDir,
  required String rustTriple,
  required String libraryFileName,
  required bool release,
}) async {
  final toolchain = pinnedRustToolchain(manifestDir);
  await ensureRustToolchain(toolchain);
  final hostTriple = await rustcHostTriple(toolchain);
  final cross = rustTriple != hostTriple;
  if (cross) {
    await ensureRustTarget(toolchain, rustTriple);
  }
  final library = hostLibraryPath(
    targetDir: targetDir,
    rustTriple: rustTriple,
    hostTriple: hostTriple,
    libraryFileName: libraryFileName,
    release: release,
  );

  final result = await runRust(
    toolchain,
    'cargo',
    hostCargoBuildArguments(
      manifestDir: manifestDir,
      targetDir: targetDir,
      rustTriple: rustTriple,
      cross: cross,
      release: release,
    ),
    environment: hostCargoEnvironment(rustTriple),
  );
  if (result.exitCode != 0) {
    throw StateError(
      'cargo build for $rustTriple failed (${result.exitCode}):\n'
      '${result.stderr}'
      '${Platform.isWindows ? windowsPathHint(path.dirname(library)) : ''}',
    );
  }

  if (!File(library).existsSync()) {
    throw StateError('cargo build succeeded but $library does not exist');
  }
  return library;
}
