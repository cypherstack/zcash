@TestOn('vm')
library;

import 'dart:io';

import 'package:code_assets/code_assets.dart';
import 'package:hooks/hooks.dart';
import 'package:path/path.dart' as path;
import 'package:test/test.dart';

import 'package:zcash_flutter/src/hook/user_defines.dart';

import '../hook/build.dart' as build_hook;

void main() {
  test('an absent user-define takes its default', () {
    expect(boolUserDefine('enabled', null, absent: true), isTrue);
    expect(boolUserDefine('enabled', null, absent: false), isFalse);
  });

  test('accepts YAML bools and their string forms', () {
    expect(boolUserDefine('enabled', true, absent: false), isTrue);
    expect(boolUserDefine('enabled', 'true', absent: false), isTrue);
    expect(boolUserDefine('enabled', false, absent: true), isFalse);
    expect(boolUserDefine('enabled', 'false', absent: true), isFalse);
  });

  test('rejects anything else instead of guessing', () {
    expect(
      () => boolUserDefine('enabled', 'no', absent: true),
      throwsArgumentError,
    );
    expect(
      () => boolUserDefine('enabled', 0, absent: true),
      throwsArgumentError,
    );
  });

  group('the build hook', () {
    // Each of these stops the hook before it runs cargo.
    Future<void> runHook(Map<String, Object?> defines, Uri basePath) =>
        testCodeBuildHook(
          mainMethod: build_hook.main,
          check: (_, _) {},
          userDefines: PackageUserDefines(
            workspacePubspec: PackageUserDefinesSource(
              defines: defines,
              basePath: basePath,
            ),
          ),
        );

    // The base the hook runner gives the defines: the pubspec file, not its
    // directory.
    Uri pubspecIn(Directory directory) =>
        Uri.file(path.join(directory.path, 'pubspec.yaml'));

    test('builds the crate manifest_dir names, from its pubspec', () async {
      final pubspecDirectory = Directory.systemTemp.createTempSync(
        'zcash_ffi_user_defines_test_',
      );
      addTearDown(() => pubspecDirectory.deleteSync(recursive: true));

      await expectLater(
        runHook({'manifest_dir': 'crate'}, pubspecIn(pubspecDirectory)),
        throwsA(
          isA<StateError>().having(
            (e) => e.message,
            'message',
            allOf(
              contains('manifest_dir'),
              contains(path.join(pubspecDirectory.path, 'crate', 'Cargo.toml')),
            ),
          ),
        ),
      );
    });

    test('builds with the cargo_profile it is given', () async {
      await expectLater(
        runHook({'cargo_profile': 'fast'}, pubspecIn(Directory.current)),
        throwsA(
          isA<StateError>().having(
            (e) => e.message,
            'message',
            contains('Invalid cargo_profile "fast"'),
          ),
        ),
      );
    });
  });
}
