@TestOn('vm')
library;

import 'dart:convert';
import 'dart:io';

import 'package:test/test.dart';

const _seed =
    '000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f'
    '202122232425262728292a2b2c2d2e2f303132333435363738393a3b3c3d3e3f';

// Hard-coded so the parent isolate never loads the FFI while `dart run`
// relinks it.
const _regtestTransparentAddress = 'tmNuoMzZxTiBkEbHVNwUsr3a1iELSeNZkRA';

void main() {
  group('zcash_cli', () {
    test(
      'dart run zcash_cli derive prints stable native-assets labels without ZCASH_FFI_LIB',
      () async {
        final environment = Map<String, String>.of(Platform.environment)
          ..remove('ZCASH_FFI_LIB');
        final packageDir = _packageDirectory();
        final result = await Process.run(
          Platform.resolvedExecutable,
          ['run', 'zcash_cli', 'derive'],
          environment: environment,
          includeParentEnvironment: false,
          workingDirectory: packageDir.path,
        );

        expect(
          result.exitCode,
          0,
          reason: 'stdout:\n${result.stdout}\nstderr:\n${result.stderr}',
        );
        final stdout = result.stdout as String;
        expect(stdout, contains(RegExp(r'zcash_ffi_version: \d+\.\d+\.\d+')));
        expect(stdout, contains('ufvk: uviewtest'));
        expect(stdout, contains('unified_address: uregtest'));
        expect(stdout, contains('sapling: zregtestsapling'));
        expect(stdout, contains('orchard: uregtest'));
        expect(stdout, contains('transparent: tm'));
      },
    );

    test('dart run zcash_cli capabilities prints native version and capability '
        'statuses without secrets', () async {
      final environment = Map<String, String>.of(Platform.environment)
        ..remove('ZCASH_FFI_LIB');
      final packageDir = _packageDirectory();
      final result = await Process.run(
        Platform.resolvedExecutable,
        ['run', 'zcash_cli', 'capabilities'],
        environment: environment,
        includeParentEnvironment: false,
        workingDirectory: packageDir.path,
      );

      expect(
        result.exitCode,
        0,
        reason: 'stdout:\n${result.stdout}\nstderr:\n${result.stderr}',
      );
      final stdout = result.stdout as String;
      expect(stdout, contains(RegExp(r'zcash_ffi_version: \d+\.\d+\.\d+')));
      expect(stdout, contains('capability encrypted_wallet_db: supported'));
      expect(
        stdout,
        contains('capability transparent_input_derivation: supported'),
      );
      expect(
        stdout,
        contains('capability transparent_transaction_build: experimental'),
      );
      expect(
        stdout,
        contains('capability sapling_transaction_build: experimental'),
      );
      expect(stdout, isNot(contains(_seed)));
      expect(stdout, isNot(contains('uview')));
      expect(stdout, isNot(contains('secret-extended-key')));
    });

    test(
      'dart run zcash_cli capabilities --json is parseable and seed-free',
      () async {
        final environment = Map<String, String>.of(Platform.environment)
          ..remove('ZCASH_FFI_LIB');
        final packageDir = _packageDirectory();
        final result = await Process.run(
          Platform.resolvedExecutable,
          ['run', 'zcash_cli', 'capabilities', '--json'],
          environment: environment,
          includeParentEnvironment: false,
          workingDirectory: packageDir.path,
        );

        expect(
          result.exitCode,
          0,
          reason: 'stdout:\n${result.stdout}\nstderr:\n${result.stderr}',
        );
        final out = result.stdout as String;
        final decoded =
            jsonDecode(out.substring(out.indexOf('{'))) as Map<String, Object?>;
        expect(decoded['zcash_ffi_version'], isA<String>());
        final capabilities = decoded['capabilities'] as Map<String, Object?>;
        expect(capabilities['encrypted_wallet_db'], 'supported');
        expect(capabilities['transparent_input_derivation'], 'supported');
        expect(result.stdout as String, isNot(contains(_seed)));
      },
    );

    test(
      'dart run zcash_cli rejects unknown commands with exit code 2',
      () async {
        final environment = Map<String, String>.of(Platform.environment)
          ..remove('ZCASH_FFI_LIB');
        final packageDir = _packageDirectory();
        final result = await Process.run(
          Platform.resolvedExecutable,
          ['run', 'zcash_cli', 'not-a-command'],
          environment: environment,
          includeParentEnvironment: false,
          workingDirectory: packageDir.path,
        );

        expect(result.exitCode, 2);
        expect(result.stderr as String, contains('unknown command'));
      },
    );

    test('dart run zcash_cli address decodes a valid address', () async {
      final address = _regtestTransparentAddress;
      final result = await _runTool([
        'address',
        address,
        '--network',
        'regtest',
      ]);

      expect(
        result.exitCode,
        0,
        reason: 'stdout:\n${result.stdout}\nstderr:\n${result.stderr}',
      );
      final stdout = result.stdout as String;
      expect(stdout, contains('network: regtest'));
      expect(stdout, contains('pool: transparent'));
      expect(stdout, contains('receiver_type: p2pkh'));
      expect(stdout, contains('receiver_transparent: true'));
      expect(stdout, contains('receiver_sapling: false'));
    });

    test(
      'dart run zcash_cli address --json emits parseable metadata',
      () async {
        final address = _regtestTransparentAddress;
        final result = await _runTool([
          'address',
          address,
          '--network',
          'regtest',
          '--json',
        ]);

        expect(
          result.exitCode,
          0,
          reason: 'stdout:\n${result.stdout}\nstderr:\n${result.stderr}',
        );
        final out = result.stdout as String;
        final decoded =
            jsonDecode(out.substring(out.indexOf('{'))) as Map<String, Object?>;
        expect(decoded['network'], 'regtest');
        expect(decoded['pool'], 'transparent');
        expect(decoded['receivers'], isA<Map<String, Object?>>());
      },
    );

    test('dart run zcash_cli address rejects a wrong-network address '
        'without echoing it', () async {
      final address = _regtestTransparentAddress;
      final result = await _runTool(['address', address, '--network', 'main']);

      expect(result.exitCode, 1);
      final stderr = result.stderr as String;
      expect(stderr, contains('address'));
      expect(stderr, isNot(contains(address)));
    });

    test('dart run zcash_cli address rejects malformed input without '
        'echoing it', () async {
      const garbage = 'not-an-address-leak-canary';
      final result = await _runTool([
        'address',
        garbage,
        '--network',
        'regtest',
      ]);

      expect(result.exitCode, 1);
      expect(result.stderr as String, isNot(contains(garbage)));
    });

    test(
      'dart run zcash_cli derive accepts a supplied seed without echoing it',
      () async {
        final suppliedSeed = 'ab' * 64;
        final result = await _runTool([
          'derive',
          '--seed',
          suppliedSeed,
          '--network',
          'regtest',
        ]);

        expect(
          result.exitCode,
          0,
          reason: 'stdout:\n${result.stdout}\nstderr:\n${result.stderr}',
        );
        final stdout = result.stdout as String;
        expect(stdout, contains('network: regtest'));
        expect(stdout, contains('ufvk: uviewtest'));
        expect(stdout, isNot(contains(suppliedSeed)));
      },
    );

    test(
      'dart run zcash_cli derive supplied seed differs from the default',
      () async {
        final suppliedSeed = 'ab' * 64;
        final customResult = await _runTool([
          'derive',
          '--seed',
          suppliedSeed,
          '--network',
          'regtest',
        ]);
        final defaultResult = await _runTool([
          'derive',
          '--network',
          'regtest',
        ]);

        expect(customResult.exitCode, 0);
        expect(defaultResult.exitCode, 0);
        final customUfvk = _ufvkLine(customResult.stdout as String);
        final defaultUfvk = _ufvkLine(defaultResult.stdout as String);
        expect(customUfvk, isNotNull);
        expect(customUfvk, isNot(equals(defaultUfvk)));
      },
    );

    test(
      'dart run zcash_cli derive rejects a malformed seed without echoing it',
      () async {
        const malformedSeed = 'nothexcanaryleak';
        final result = await _runTool([
          'derive',
          '--seed',
          malformedSeed,
          '--network',
          'regtest',
        ]);

        expect(result.exitCode, 1);
        final combined = '${result.stdout}${result.stderr}';
        expect(combined, isNot(contains(malformedSeed)));
      },
    );
  });
}

String? _ufvkLine(String stdout) {
  for (final line in const LineSplitter().convert(stdout)) {
    if (line.startsWith('ufvk: ')) {
      return line;
    }
  }
  return null;
}

Future<ProcessResult> _runTool(List<String> commandArgs) {
  final environment = Map<String, String>.of(Platform.environment)
    ..remove('ZCASH_FFI_LIB');
  return Process.run(
    Platform.resolvedExecutable,
    ['run', 'zcash_cli', ...commandArgs],
    environment: environment,
    includeParentEnvironment: false,
    workingDirectory: _packageDirectory().path,
  );
}

Directory _packageDirectory() {
  final current = Directory.current;
  if (_isZcashCliPackage(current)) {
    return current;
  }
  final monorepoNested = Directory('${current.path}/packages/zcash_cli');
  if (_isZcashCliPackage(monorepoNested)) {
    return monorepoNested;
  }
  return current;
}

bool _isZcashCliPackage(Directory directory) {
  final pubspec = File('${directory.path}/pubspec.yaml');
  if (!pubspec.existsSync()) {
    return false;
  }
  return pubspec.readAsStringSync().contains(
    RegExp(r'^name:\s*zcash_cli\s*$', multiLine: true),
  );
}
