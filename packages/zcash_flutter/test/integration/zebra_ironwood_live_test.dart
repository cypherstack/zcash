@TestOn('vm')
library;

import 'dart:io';

import 'package:test/test.dart';
import 'package:zcash_flutter/zcash_flutter.dart';

import 'harness.dart';

// Needs an Ironwood-aware ZEBRA_BIN and a ZCASH_FFI_LIB with orchard-tx-build
// and ironwood-tx-build.
void main() {
  // The height-1 coinbase matures at 101; NU6.3 is staged at 130.
  final consensusSchedule = ZebraConsensusSchedule.stagedNu63(
    activationHeight: 130,
  );
  final nu63Activation = consensusSchedule.nativeRegtestNu63ActivationHeight!;
  const maturityHeight = 101;

  final ffiLib = Platform.environment['ZCASH_FFI_LIB'] ?? '';
  final enabled =
      Platform.environment.containsKey('ZEBRA_INTEGRATION') &&
      ffiLib.isNotEmpty;

  ZebraHarness? harness;
  ZcashFfiBindings? ffi;
  AddressUtxo? coinbase;
  String? preActivationTxHex;
  String? preActivationTxid;

  setUpAll(() async {
    if (!enabled) return;
    ffi = ZcashFfiBindings.open(ffiLib);
    harness = await ZebraHarness.start(
      schedule: consensusSchedule,
      minerAddress: kIronwoodProofMinerAddress,
    );
    await harness!.mineBlocks(maturityHeight);
  });

  tearDownAll(() async {
    if (harness == null) return;
    await harness!.shutdown();
    harness = null;
  });

  group('Live NU6.3 staged-chain builds', () {
    test('a matured coinbase is spendable by the suite key', () async {
      if (harness == null) {
        fail('the live Zebra harness did not start');
      }
      final utxos = await harness!.client.getAddressUtxos([
        kIronwoodProofMinerAddress,
      ]);
      final matured = utxos.where((u) => u.height <= 1).toList();
      expect(
        matured,
        isNotEmpty,
        reason:
            'the chain must pay coinbases to an address this suite holds the '
            'key for; without one there is no transparent value to shield',
      );
      coinbase = matured.first;
      expect(coinbase!.satoshis, greaterThan(20000));
    });

    test(
      'a v5 Orchard shielding transaction is accepted below NU6.3',
      () async {
        if (harness == null || coinbase == null) {
          fail('the matured coinbase prerequisite did not complete');
        }
        final tip = await harness!.client.getBlockCount();
        expect(
          tip,
          lessThan(nu63Activation),
          reason: 'this transaction can only exist on the pre-activation side',
        );

        final treeState = await harness!.client.getTreeState('$tip');
        final built = buildNativeOrchardTransaction(
          network: ZcashNetwork.regtest,
          targetHeight: tip + 1,
          regtestNu63ActivationHeight: nu63Activation,
          anchor: OrchardAnchorSource.tree(treeState.orchard?.finalState ?? ''),
          seedHex: kMinerSeedHex,
          inputs: [
            TransparentBuildInput(utxo: coinbase!, receiver: kMinerReceiver),
          ],
          orchardOutput: const OrchardBuildOutput(
            address: kIronwoodProofUnifiedAddress,
          ),
          allowExperimentalOrchardBuild: true,
          bindings: ffi,
        );

        expect(built.isConsensusValid, isTrue);
        expect(built.version, 'v5');
        expect(
          built.consensusBranchId,
          'nu6.2',
          reason: 'below activation the chain is on NU6.2, and so must this be',
        );
        expect(built.orchardActions, 2);
        expect(
          built.orchardOutputZatoshis,
          coinbase!.satoshis - built.feeZatoshis,
        );
        preActivationTxHex = built.transactionHex;
        preActivationTxid = built.txid;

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
          reason: 'the transaction must be mined, not merely accepted',
        );
      },
    );

    test('the mined Orchard output is in the chain tree state', () async {
      if (harness == null || preActivationTxid == null) {
        fail(
          'the pre-activation Orchard transaction prerequisite did not complete',
        );
      }
      final tip = await harness!.client.getBlockCount();
      final treeState = await harness!.client.getTreeState('$tip');
      expect(
        treeState.orchard?.finalState,
        isNot(anyOf(isNull, isEmpty, '000000')),
        reason:
            'the Orchard commitment tree must have grown; an empty tree here '
            'would mean the transaction carried no Orchard output after all',
      );
    });

    test('the same transaction is rejected once NU6.3 activates', () async {
      if (harness == null || preActivationTxHex == null) {
        fail(
          'the pre-activation Orchard transaction prerequisite did not complete',
        );
      }
      await _mineTo(harness!, nu63Activation);
      final info = await harness!.client.getBlockchainInfo();
      expect(info.upgrades['37a5165b']!.status, 'active');

      await expectLater(
        harness!.client.sendRawTransaction(preActivationTxHex!),
        throwsA(isA<ZebraRpcException>()),
      );
    });

    test(
      'a v6 Ironwood shielding transaction is accepted above NU6.3',
      () async {
        if (harness == null) {
          fail('the live Zebra harness did not start');
        }
        final tip = await harness!.client.getBlockCount();
        expect(tip, greaterThanOrEqualTo(nu63Activation));

        final utxos = await harness!.client.getAddressUtxos([
          kIronwoodProofMinerAddress,
        ]);
        final spendable = utxos
            .where((u) => u.height <= tip - 100 && u.txid != coinbase?.txid)
            .toList();
        expect(spendable, isNotEmpty, reason: 'need a second matured coinbase');

        final treeState = await harness!.client.getTreeState('$tip');
        final built = buildNativeIronwoodTransaction(
          network: ZcashNetwork.regtest,
          targetHeight: tip + 1,
          regtestNu63ActivationHeight: nu63Activation,
          anchor: IronwoodAnchorSource.tree(
            treeState.ironwood?.finalState ?? '',
          ),
          seedHex: kMinerSeedHex,
          inputs: [
            TransparentBuildInput(
              utxo: spendable.first,
              receiver: kMinerReceiver,
            ),
          ],
          ironwoodOutput: const IronwoodBuildOutput(
            address: kIronwoodProofUnifiedAddress,
          ),
          allowExperimentalIronwoodBuild: true,
          bindings: ffi,
        );

        expect(built.version, 'v6');
        expect(built.consensusBranchId, 'nu6.3');
        expect(built.ironwoodActions, 2);
        expect(built.isConsensusValid, isTrue);

        final txid = await harness!.client.sendRawTransaction(
          built.transactionHex,
        );
        expect(txid, built.txid);

        final hash = await harness!.mineAcceptedTransaction(txid);
        final block = await harness!.client.getBlock(hash);
        expect(
          block.transactions,
          contains(built.txid),
          reason:
              'a v6 transaction carrying an Ironwood bundle, mined by a real '
              'node: the first end of the Ironwood path this repo can prove '
              'without an offline stand-in',
        );
      },
    );

    test('no Orchard output can be created after activation', () async {
      if (harness == null) {
        fail('the live Zebra harness did not start');
      }
      final tip = await harness!.client.getBlockCount();
      expect(
        () => buildNativeOrchardTransaction(
          network: ZcashNetwork.regtest,
          targetHeight: tip + 1,
          regtestNu63ActivationHeight: nu63Activation,
          anchor: const OrchardAnchorSource.tree(''),
          seedHex: kMinerSeedHex,
          inputs: [
            TransparentBuildInput(
              utxo: AddressUtxo(
                address: kIronwoodProofMinerAddress,
                txid: '22' * 32,
                outputIndex: 0,
                script: kMinerScript,
                satoshis: 100000,
                height: 1,
              ),
              receiver: kMinerReceiver,
            ),
          ],
          orchardOutput: const OrchardBuildOutput(
            address: kIronwoodProofUnifiedAddress,
          ),
          allowExperimentalOrchardBuild: true,
          bindings: ffi,
        ),
        throwsA(
          isA<StateError>().having(
            (e) => e.message,
            'message',
            contains('orchard_pool_closed'),
          ),
        ),
      );
    });
  }, skip: enabled ? false : 'needs ZEBRA_INTEGRATION and ZCASH_FFI_LIB');
}

Future<void> _mineTo(ZebraHarness harness, int height) async {
  final current = await harness.client.getBlockCount();
  if (current >= height) return;
  await harness.mineBlocks(height - current);
}
