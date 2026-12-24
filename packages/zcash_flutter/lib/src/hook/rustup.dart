import 'dart:io';

import 'package:path/path.dart' as path;

/// The Rust release the crate in [manifestDir] is built with: the `channel`
/// of its `rust-toolchain.toml`.
String pinnedRustToolchain(String manifestDir) {
  final file = File(path.join(manifestDir, 'rust-toolchain.toml'));
  final channel = RegExp(
    r'^channel\s*=\s*"([^"]+)"\s*$',
    multiLine: true,
  ).firstMatch(file.readAsStringSync())?.group(1);
  if (channel == null) {
    throw StateError('${file.path} does not name a channel');
  }
  return channel;
}

/// Runs cargo or rustc from [toolchain]. rustup's default toolchain is not
/// used, and need not exist. A build has to run in the directory of the crate,
/// where cargo finds its `.cargo/config.toml`.
Future<ProcessResult> runRust(
  String toolchain,
  String executable,
  List<String> arguments, {
  String? workingDirectory,
  Map<String, String>? environment,
}) => Process.run(
  'rustup',
  ['run', toolchain, executable, ...arguments],
  workingDirectory: workingDirectory,
  environment: environment,
);

/// Installs [toolchain] unless rustup already has it.
Future<void> ensureRustToolchain(String toolchain) async {
  final present = await runRust(toolchain, 'rustc', ['--version']);
  if (present.exitCode == 0) return;
  final installed = await Process.run('rustup', [
    'toolchain',
    'install',
    toolchain,
    '--profile',
    'minimal',
    '--no-self-update',
  ]);
  if (installed.exitCode != 0) {
    throw StateError(
      'rustup toolchain install $toolchain failed (${installed.exitCode}): '
      '${installed.stderr}',
    );
  }
}

/// Adds the standard library for [triple] to [toolchain] unless it is there.
Future<void> ensureRustTarget(String toolchain, String triple) async {
  final installed = await Process.run('rustup', [
    'target',
    'list',
    '--installed',
    '--toolchain',
    toolchain,
  ]);
  if (installed.exitCode == 0 &&
      (installed.stdout as String).split('\n').contains(triple)) {
    return;
  }
  final added = await Process.run('rustup', [
    'target',
    'add',
    '--toolchain',
    toolchain,
    triple,
  ]);
  if (added.exitCode != 0) {
    throw StateError(
      'rustup target add $triple failed (${added.exitCode}): ${added.stderr}',
    );
  }
}
