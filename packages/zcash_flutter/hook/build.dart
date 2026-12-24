import 'dart:io';

import 'package:code_assets/code_assets.dart';
import 'package:hooks/hooks.dart';
import 'package:path/path.dart' as path;

import 'package:zcash_flutter/src/hook/android_build.dart';
import 'package:zcash_flutter/src/hook/host_build.dart';
import 'package:zcash_flutter/src/hook/ios_build.dart';
import 'package:zcash_flutter/src/hook/user_defines.dart';

const _assetName = 'src/ffi/zcash_native_assets.dart';
const _libraryName = 'zcash_ffi';

const manifestDirUserDefine = 'manifest_dir';

/// `release` (the default) or `debug`.
const cargoProfileUserDefine = 'cargo_profile';

/// The crate to build: the bundled `native/zcash-ffi`, or [value], the
/// [manifestDirUserDefine] user-define, taken when it is relative from the
/// directory of [basePath], the pubspec that sets it.
String resolveZcashFfiManifestDir({
  required String packageRoot,
  required Object? value,
  required Uri? basePath,
}) {
  if (value == null) {
    return validateZcashFfiManifestDir(
      path.join(packageRoot, 'native', 'zcash-ffi'),
    );
  }

  final override = value is String ? value.trim() : '';
  if (override.isEmpty) {
    throw StateError(
      'Invalid zcash-ffi manifest directory: $manifestDirUserDefine is '
      '"$value", not a path, so Cargo.toml cannot be found. '
      '$_manifestDirAdvice',
    );
  }

  // The hook runner gives the pubspec file as the base, not its directory.
  return validateZcashFfiManifestDir(
    path.join(basePath?.resolve('.').toFilePath() ?? packageRoot, override),
  );
}

const _manifestDirAdvice =
    'Set hooks.user_defines.zcash_flutter.$manifestDirUserDefine in the '
    'application pubspec to the zcash-ffi crate directory, or remove it to '
    'build the bundled native/zcash-ffi crate.';

String validateZcashFfiManifestDir(String manifestDir) {
  final selectedPath = path.normalize(manifestDir);
  final cargoToml = path.join(selectedPath, 'Cargo.toml');
  if (!File(cargoToml).existsSync()) {
    throw StateError(
      'Invalid zcash-ffi manifest directory: $manifestDirUserDefine '
      'selected "$selectedPath", but missing Cargo.toml at "$cargoToml". '
      '$_manifestDirAdvice',
    );
  }
  return selectedPath;
}

/// Whether to pass `--release` to cargo, from [value], the
/// [cargoProfileUserDefine] user-define.
bool releaseProfile(Object? value) {
  final profile = value is String ? value.trim().toLowerCase() : value;
  return switch (profile) {
    null || '' || 'release' => true,
    'debug' => false,
    _ => throw StateError(
      'Invalid $cargoProfileUserDefine "$value": expected release or debug.',
    ),
  };
}

/// The crate files a rebuild depends on: everything under the manifest
/// directory except cargo's `target` output and dot files, but for `.cargo`.
List<File> crateFiles(String manifestDir) {
  final files = <File>[];
  void walk(Directory directory) {
    for (final entity in directory.listSync(followLinks: false)) {
      final name = path.basename(entity.path);
      if (name.startsWith('.') && name != '.cargo') continue;
      if (entity is File) {
        files.add(entity);
      } else if (entity is Directory && name != 'target') {
        walk(entity);
      }
    }
  }

  walk(Directory(manifestDir));
  files.sort((a, b) => a.path.compareTo(b.path));
  return files;
}

/// User-defines, under `hooks.user_defines.zcash_flutter`:
///
/// - `enabled` (default true): false builds and bundles nothing. It is for an
///   application that depends on this package but has no Zcash wallets; any
///   call into the native library then fails to find it.
/// - [manifestDirUserDefine]: the zcash-ffi crate to build instead of the
///   bundled one, such as a local checkout. A relative path is taken from the
///   directory of the pubspec that sets it.
/// - [cargoProfileUserDefine]: `release` (the default) or `debug`.
void main(List<String> args) async {
  await build(args, (input, output) async {
    if (!boolUserDefine(
      'enabled',
      input.userDefines['enabled'],
      absent: true,
    )) {
      return;
    }

    final targetOS = input.config.code.targetOS;
    final arch = input.config.code.targetArchitecture.toString();

    final manifestDir = resolveZcashFfiManifestDir(
      packageRoot: input.packageRoot.toFilePath(),
      value: input.userDefines[manifestDirUserDefine],
      basePath: input.userDefines.baseUri([manifestDirUserDefine]),
    );
    final fileName = targetOS.dylibFileName(_libraryName);

    for (final file in crateFiles(manifestDir)) {
      output.dependencies.add(Uri.file(file.path));
    }

    if (!input.config.buildCodeAssets) {
      output.assets.code.add(
        CodeAsset(
          package: input.packageName,
          name: _assetName,
          linkMode: DynamicLoadingBundled(),
        ),
      );
      return;
    }

    final release = releaseProfile(input.userDefines[cargoProfileUserDefine]);
    // A short name, because Windows limits the length of a path.
    final targetTempDir = path.join(
      input.outputDirectoryShared.toFilePath(),
      'rust',
    );
    Directory(targetTempDir).createSync(recursive: true);

    final String library;
    try {
      if (targetOS == OS.android) {
        library = await buildAndroidLibrary(
          manifestDir: manifestDir,
          targetDir: targetTempDir,
          architecture: arch,
          ndkApi: input.config.code.android.targetNdkApi,
          cCompiler: input.config.code.cCompiler?.compiler,
          release: release,
        );
      } else if (targetOS == OS.iOS) {
        library = await buildIOSLibrary(
          manifestDir: manifestDir,
          targetDir: targetTempDir,
          architecture: arch,
          simulator: input.config.code.iOS.targetSdk == IOSSdk.iPhoneSimulator,
          // code_assets 2.2.0 deprecates targetVersion for
          // deploymentVersion.major, which 1.x does not have; the package
          // takes code_assets from 1.2.1, which apps such as Stack Wallet
          // resolve.
          // ignore: deprecated_member_use
          deploymentTarget: input.config.code.iOS.targetVersion,
          release: release,
        );
      } else {
        library = await buildHostLibrary(
          manifestDir: manifestDir,
          targetDir: targetTempDir,
          rustTriple: hostRustTriple(targetOS.toString(), arch),
          libraryFileName: fileName,
          release: release,
        );
      }
    } on ProcessException catch (e) {
      throw StateError(
        'Could not run ${e.executable}: ${e.message}. Install rustup from '
        'https://rustup.rs and make sure rustup is on PATH.',
      );
    }

    output.assets.code.add(
      CodeAsset(
        package: input.packageName,
        name: _assetName,
        linkMode: DynamicLoadingBundled(),
        file: Uri.file(library),
      ),
    );
  });
}
