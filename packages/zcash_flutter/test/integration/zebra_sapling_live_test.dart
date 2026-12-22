@TestOn('vm')
library;

import 'dart:convert';
import 'dart:io';

import 'package:test/test.dart';
import 'package:zcash_flutter/zcash_flutter.dart';

import 'harness.dart';

// Needs an Ironwood-aware ZEBRA_BIN, the Sapling MPC parameters in
// ZCASH_SAPLING_SPEND_PARAMS/OUTPUT_PARAMS, and a ZCASH_FFI_LIB with
// sapling-spend-build, orchard-tx-build and ironwood-tx-build.
void main() {
  // The height-1 coinbase matures at 101; NU6.3 is staged at 130.
  final consensusSchedule = ZebraConsensusSchedule.stagedNu63(
    activationHeight: 130,
  );
  final nu63Activation = consensusSchedule.nativeRegtestNu63ActivationHeight!;
  const maturityHeight = 101;

  final ffiLib = Platform.environment['ZCASH_FFI_LIB'] ?? '';
  final spendParams = Platform.environment['ZCASH_SAPLING_SPEND_PARAMS'] ?? '';
  final outputParams =
      Platform.environment['ZCASH_SAPLING_OUTPUT_PARAMS'] ?? '';
  final enabled =
      Platform.environment.containsKey('ZEBRA_INTEGRATION') &&
      ffiLib.isNotEmpty &&
      spendParams.isNotEmpty &&
      outputParams.isNotEmpty;

  ZebraHarness? harness;
  ZcashFfiBindings? ffi;
  String? saplingAddress;

  setUpAll(() async {
    if (!enabled) return;
    ffi = ZcashFfiBindings.open(ffiLib);
    harness = await ZebraHarness.start(
      schedule: consensusSchedule,
      minerAddress: kIronwoodProofMinerAddress,
    );
    await harness!.mineBlocks(maturityHeight);
    await _mineTo(harness!, nu63Activation + 2);
  });

  tearDownAll(() async {
    if (harness == null) return;
    await harness!.shutdown();
    harness = null;
  });

  group(
    'Live Sapling send',
    () {
      test('the chain is past NU6.3 and holds a spendable coinbase', () async {
        if (harness == null) {
          fail('the live Zebra harness did not start');
        }
        final info = await harness!.client.getBlockchainInfo();
        expect(
          info.upgrades['37a5165b']!.status,
          'active',
          reason: 'the whole proof runs on the branch mainnet is on',
        );

        final decoded = _nativeOk(
          ffi!.ufvkToAddress(_regtestScanUfvk(ffiLib), 'regtest', 0),
        );
        final receivers = (decoded['addresses'] as Map).cast<String, Object?>();
        saplingAddress = receivers['sapling'] as String?;
        expect(
          saplingAddress,
          startsWith('zregtestsapling'),
          reason:
              'the note has to be paid to a regtest-encoded Sapling receiver, or '
              'the regtest builder will not decode it — the failure 13h closed',
        );
      });

      test('a transparent coinbase is shielded into the Sapling pool', () async {
        if (harness == null || saplingAddress == null) {
          fail('the live Zebra/Sapling address prerequisite did not complete');
        }

        final tip = await harness!.client.getBlockCount();
        final utxos = await harness!.client.getAddressUtxos([
          kIronwoodProofMinerAddress,
        ]);
        final matured = utxos.where((u) => u.height <= tip - 100).toList();
        expect(
          matured,
          isNotEmpty,
          reason: 'need a matured coinbase to shield',
        );
        final coinbase = matured.first;
        final inputs = [
          TransparentBuildInput(utxo: coinbase, receiver: kMinerReceiver),
        ];
        final quote = quoteNativeSaplingFee(
          network: ZcashNetwork.regtest,
          targetHeight: tip + 1,
          regtestNu63ActivationHeight: nu63Activation,
          seedHex: _testSeedHex,
          inputs: inputs,
          outputs: [SaplingBuildOutput(address: saplingAddress!)],
          allowExperimentalSaplingBuild: true,
          bindings: ffi,
        );
        expect(quote.feeRule, 'zip317');
        expect(quote.consensusBranchId, 'nu6.3');
        expect(quote.isFunded, isTrue);
        expect(quote.totalInputZatoshis, coinbase.satoshis);

        final built = buildNativeSaplingTransaction(
          network: ZcashNetwork.regtest,
          targetHeight: tip + 1,
          regtestNu63ActivationHeight: nu63Activation,
          seedHex: _testSeedHex,
          inputs: inputs,
          outputs: [SaplingBuildOutput(address: saplingAddress!)],
          spendParamsPath: spendParams,
          outputParamsPath: outputParams,
          allowExperimentalSaplingBuild: true,
          bindings: ffi,
        );

        expect(
          built.feeZatoshis,
          quote.feeZatoshis,
          reason:
              'the quote must be the fee the build charges — this transaction is '
              'about to be accepted and mined at exactly this fee',
        );
        expect(
          built.totalOutputZatoshis,
          quote.maxOutputZatoshis,
          reason:
              'the remainder output took exactly what the quote said it could',
        );

        expect(
          built.hasRealProofs,
          isTrue,
          reason:
              'the mock prover produces all-zero proofs; a node rejects those, '
              'and this suite would then be proving nothing',
        );
        expect(built.consensusBranchId, 'nu6.3');
        expect(built.version, 'v6');
        expect(built.transparentVin, 1);
        expect(built.transparentVout, 0);
        expect(built.transparentInputZatoshis, coinbase.satoshis);
        expect(built.saplingSpends, 0);
        expect(built.totalSpentZatoshis, 0);

        final txid = await harness!.client.sendRawTransaction(
          built.transactionHex,
        );
        expect(txid, built.txid);
        expect(await harness!.client.getRawMempool(), contains(built.txid));

        final hash = await harness!.mineAcceptedTransaction(txid);
        final block = await harness!.client.getBlock(hash);
        expect(
          block.transactions,
          contains(built.txid),
          reason:
              'value entering the Sapling pool, mined by a real node — the note '
              'the rest of this file spends',
        );
      });
    },
    skip: enabled
        ? false
        : 'needs ZEBRA_INTEGRATION, ZCASH_FFI_LIB, and the Sapling MPC parameters',
  );
}

Map<String, Object?> _nativeOk(String raw) {
  final json = (jsonDecode(raw) as Map).cast<String, Object?>();
  if (json['status'] != 'ok') {
    throw StateError(
      'native call failed [${json['category']}]: ${json['error']}',
    );
  }
  return json;
}

const _testSeedHex =
    '000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f'
    '202122232425262728292a2b2c2d2e2f303132333435363738393a3b3c3d3e3f';

String _regtestScanUfvk(String ffiLib) {
  final metadata = deriveNativeAccountMetadata(
    seedHex: _testSeedHex,
    network: ZcashNetwork.regtest,
    bindings: ZcashFfiBindings.open(ffiLib),
  );
  return metadata.ufvk;
}

Future<void> _mineTo(ZebraHarness harness, int height) async {
  final current = await harness.client.getBlockCount();
  if (current >= height) return;
  await harness.mineBlocks(height - current);
}
