@TestOn('vm')
library;

import 'dart:io';

import 'package:path/path.dart' as path;
import 'package:test/test.dart';

import '../hook/build.dart' as build_hook;

void main() {
  group('pub.dev publishability', () {
    test('does not opt out of publishing', () {
      final pubspec = _readPackageFile('pubspec.yaml');

      expect(
        pubspec,
        isNot(contains(RegExp(r'^publish_to:', multiLine: true))),
      );
    });

    test('depends only on hosted packages', () {
      final pubspec = _readPackageFile('pubspec.yaml');

      expect(pubspec, isNot(contains(RegExp(r'^\s+git:', multiLine: true))));
      expect(
        pubspec,
        isNot(contains(RegExp(r'^\s+path:\s*(\.{0,2}/|$)', multiLine: true))),
      );
      expect(
        pubspec,
        isNot(contains(RegExp(r'^dependency_overrides:', multiLine: true))),
      );
    });

    test('does not ignore the crate the hook builds', () {
      final gitignoreRules = _readPackageFile('.gitignore')
          .split('\n')
          .map((line) => line.trim())
          .where((line) => line.isNotEmpty && !line.startsWith('#'));

      expect(gitignoreRules, isNot(contains(startsWith('native'))));
    });
  });

  group('zcash-ffi manifest path contract', () {
    test(
      'uses the default embedded zcash-ffi crate when no override is set',
      () {
        final packageRoot = _packageDirectory().path;

        final selected = build_hook.resolveZcashFfiManifestDir(
          packageRoot: packageRoot,
          value: null,
          basePath: null,
        );

        expect(
          selected,
          path.normalize(path.join(packageRoot, 'native', 'zcash-ffi')),
        );
        expect(File(path.join(selected, 'Cargo.toml')).existsSync(), isTrue);
      },
    );

    test('accepts an absolute path, and one relative to its pubspec', () {
      final temp = Directory.systemTemp.createTempSync(
        'zcash_ffi_manifest_test_',
      );
      addTearDown(() => temp.deleteSync(recursive: true));
      final crate = Directory(path.join(temp.path, 'crate'))..createSync();
      File(
        path.join(crate.path, 'Cargo.toml'),
      ).writeAsStringSync('[package]\nname = "fixture"\n');
      final packageRoot = _packageDirectory().path;
      String resolve(String value, String pubspecDirectory) =>
          build_hook.resolveZcashFfiManifestDir(
            packageRoot: packageRoot,
            value: value,
            basePath: _pubspecIn(pubspecDirectory),
          );

      expect(resolve(crate.path, packageRoot), path.normalize(crate.path));
      expect(resolve('crate', temp.path), path.normalize(crate.path));
      expect(
        resolve('../crate', path.join(temp.path, 'app')),
        path.normalize(crate.path),
      );
    });

    test('rejects an override that is not a path before cargo runs', () {
      for (final value in ['   ', 3]) {
        expect(
          () => build_hook.resolveZcashFfiManifestDir(
            packageRoot: _packageDirectory().path,
            value: value,
            basePath: _pubspecIn(_packageDirectory().path),
          ),
          throwsA(_actionableManifestError(contains('not a path'))),
        );
      }
    });

    test('rejects nonexistent override paths before cargo runs', () {
      final packageRoot = _packageDirectory().path;
      final missingPath = path.join(packageRoot, 'does-not-exist');

      expect(
        () => build_hook.resolveZcashFfiManifestDir(
          packageRoot: packageRoot,
          value: 'does-not-exist',
          basePath: _pubspecIn(packageRoot),
        ),
        throwsA(
          _actionableManifestError(
            allOf(contains(missingPath), contains('Cargo.toml')),
          ),
        ),
      );
    });

    test('rejects directories missing Cargo.toml before cargo runs', () {
      final temp = Directory.systemTemp.createTempSync(
        'zcash_ffi_manifest_test_',
      );
      addTearDown(() => temp.deleteSync(recursive: true));

      expect(
        () => build_hook.validateZcashFfiManifestDir(temp.path),
        throwsA(
          _actionableManifestError(
            allOf(contains(temp.path), contains('Cargo.toml')),
          ),
        ),
      );
    });
  });

  group('cargo profile', () {
    test('builds release unless debug is asked for', () {
      expect(build_hook.releaseProfile(null), isTrue);
      expect(build_hook.releaseProfile(''), isTrue);
      expect(build_hook.releaseProfile('release'), isTrue);
      expect(build_hook.releaseProfile(' Debug '), isFalse);
    });

    test('rejects any other profile', () {
      expect(
        () => build_hook.releaseProfile('fast'),
        throwsA(
          isA<StateError>().having(
            (e) => e.message,
            'message',
            contains(build_hook.cargoProfileUserDefine),
          ),
        ),
      );
    });
  });
}

Matcher _actionableManifestError(Matcher messageMatcher) {
  return isA<StateError>()
      .having(
        (e) => e.message,
        'message',
        contains(build_hook.manifestDirUserDefine),
      )
      .having((e) => e.message, 'message', messageMatcher);
}

/// The base the hook runner gives a user-define: the pubspec file that sets
/// it, not its directory.
Uri _pubspecIn(String directory) =>
    Uri.file(path.join(directory, 'pubspec.yaml'));

String _readPackageFile(String relativePath) {
  return File(
    path.join(_packageDirectory().path, relativePath),
  ).readAsStringSync();
}

Directory _packageDirectory() {
  final current = Directory.current;
  if (_isZcashFfiPackage(current)) {
    return current;
  }
  final monorepoNested = Directory(
    path.join(current.path, 'packages', 'zcash_flutter'),
  );
  if (_isZcashFfiPackage(monorepoNested)) {
    return monorepoNested;
  }
  fail('Unable to locate zcash_flutter package directory from ${current.path}');
}

bool _isZcashFfiPackage(Directory directory) {
  final pubspec = File(path.join(directory.path, 'pubspec.yaml'));
  if (!pubspec.existsSync()) {
    return false;
  }
  return pubspec.readAsStringSync().contains(
    RegExp(r'^name:\s*zcash_flutter\s*$', multiLine: true),
  );
}
