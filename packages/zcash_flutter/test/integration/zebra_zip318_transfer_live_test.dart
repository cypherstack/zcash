@TestOn('vm')
library;

import 'dart:io';
import 'dart:math';

import 'package:test/test.dart';
import 'package:zcash_flutter/zcash_flutter.dart';

import 'harness.dart';
import 'lightwalletd_harness.dart';
import 'wallet_db_harness.dart';

// ZIP 258 closes Orchard at NU6.3, so the Orchard note is made below it.
void main() {
  final consensusSchedule = ZebraConsensusSchedule.stagedNu63(
    activationHeight: 130,
  );
  final nu63Activation = consensusSchedule.nativeRegtestNu63ActivationHeight!;
  final enabled =
      Platform.environment.containsKey('ZEBRA_INTEGRATION') &&
      Platform.environment.containsKey('LIGHTWALLETD_INTEGRATION');

  test(
    'a wallet reopens its signed migration and mines two scheduled transfers',
    () async {
      final dir = await Directory.systemTemp.createTemp('zip318-');
      WalletDbHarness? wallet;
      ZebraHarness? zebra;
      LightwalletdHarness? lightwalletd;
      try {
        zebra = await ZebraHarness.start(
          schedule: consensusSchedule,
          minerAddress: kIronwoodProofMinerAddress,
        );
        await zebra.mineBlocks(101);
        final fundingTip = await zebra.client.getBlockCount();
        expect(fundingTip, lessThan(nu63Activation));
        final coin = (await zebra.client.getAddressUtxos([
          kIronwoodProofMinerAddress,
        ])).firstWhere((utxo) => utxo.height <= fundingTip - 100);
        final funded = buildNativeOrchardTransaction(
          network: ZcashNetwork.regtest,
          targetHeight: fundingTip + 1,
          regtestNu63ActivationHeight: nu63Activation,
          anchor: OrchardAnchorSource.tree(
            (await zebra.client.getTreeState(
                  '$fundingTip',
                )).orchard?.finalState ??
                '',
          ),
          seedHex: kMinerSeedHex,
          inputs: [TransparentBuildInput(utxo: coin, receiver: kMinerReceiver)],
          orchardOutput: const OrchardBuildOutput(
            address: kIronwoodProofUnifiedAddress,
          ),
          allowExperimentalOrchardBuild: true,
        );
        await zebra.mineAcceptedTransaction(
          await zebra.client.sendRawTransaction(funded.transactionHex),
        );
        final orchardHeight = await zebra.client.getBlockCount();
        final orchardValue = funded.orchardOutputZatoshis;

        lightwalletd = await LightwalletdHarness.start(
          backend: LightwalletdBackend.zebra(rpcPort: zebra.rpcPort),
        );
        await _mineTo(zebra, nu63Activation);
        wallet = WalletDbHarness(
          zebra: zebra,
          lightwalletd: lightwalletd,
          activation: nu63Activation,
          birthday: orchardHeight,
          directory: dir,
        );
        await wallet.open(create: true);
        final db = wallet.db;
        final engine = NativeZip318Engine(
          'regtest',
          database: db,
          regtestNu63ActivationHeight: nu63Activation,
        );
        var tip = await wallet.sync();
        final note = await wallet.deposit('orchard');
        expect(note.value, orchardValue);
        expect(note.witness, isNull);
        final preview = engine.preview(tip, [note]);
        expect(preview.plan.transfers.length, greaterThanOrEqualTo(2));
        final committed = await engine.apply(
          Zip318Operation.commit,
          tip: tip,
          ticket: preview.ticket,
          seedHex: kMinerSeedHex,
        );
        await wallet.close();
        await wallet.open();
        var state = (await engine.current())!.snapshot;
        expect(
          (state['state'] as Map)['instance'] ==
              (committed.snapshot['state'] as Map)['instance'],
          isTrue,
        );

        var moved = 0;
        var fees = 0;
        var transfers = 0;
        for (var i = 0; transfers < 2 && i < 1200; i++) {
          Map step(Object? id) => (state['rows'] as List)
              .cast<Map>()
              .singleWhere((row) => row['id'] == id);
          final due = step((state['upcoming'] as Map)['id'])['height'] as int;
          await _mineTo(zebra, max(tip + 1, due));
          tip = await wallet.sync();
          state = (await engine.apply(
            Zip318Operation.advance,
            tip: tip,
            snapshot: state,
          )).snapshot;
          if (state['action'] == 'wait') continue;
          expect(state['action'], 'prove');
          final proved = await engine.apply(
            Zip318Operation.prove,
            tip: tip,
            snapshot: state,
          );
          state = proved.snapshot;
          expect(state['action'], 'broadcast');
          final row = step(state['id']);
          final txid = row['txid'] as String;
          expect(row['height'] as int, lessThanOrEqualTo(tip));
          expect(row['expiry'], 2 * 34560);
          if (row['kind'] == 'transfer') {
            final anchor = row['anchor'] as int;
            expect(anchor % 144, 0);
            expect(anchor, greaterThan(nu63Activation));
            expect(anchor, lessThan(tip - tip % 144));
            expect(row['fee'], zip318TransferFeeZatoshis);
            moved += row['amount'] as int;
            transfers++;
          } else {
            expect(row['fee'], zip318PreparationFeeZatoshis);
          }
          fees += row['fee'] as int;
          state = (await engine.apply(
            Zip318Operation.broadcast,
            tip: tip,
            snapshot: state,
            txid: txid,
          )).snapshot;
          final delivery = {'op': 'delivery', 'txid': txid};
          final attempt = await db({
            ...delivery,
            'action': 'begin',
            'migration': true,
            'retry': false,
          });
          final response = await zebra.client.sendRawTransaction(
            attempt['hex'] as String,
          );
          expect(response == txid, isTrue);
          await db({
            ...delivery,
            'action': 'accepted',
            'attempt': attempt['attempt'],
          });
          await zebra.mineAcceptedTransaction(txid);
          tip = await wallet.sync();
          state = (await engine.apply(
            Zip318Operation.advance,
            tip: tip,
            snapshot: state,
          )).snapshot;
          expect(step(row['id'])['state'], 'mined');
        }
        expect(transfers, 2);
        await wallet.close();
        await wallet.open();
        final balances = await db({'op': 'balances'});
        expect((balances['ironwood'] as Map)['total'], moved);
        expect(
          (balances['orchard'] as Map)['total'],
          orchardValue - moved - fees,
        );
      } finally {
        await wallet?.close();
        await dir.delete(recursive: true);
        await lightwalletd?.shutdown();
        await zebra?.shutdown();
      }
    },
    skip: enabled
        ? false
        : 'needs ZEBRA_INTEGRATION, LIGHTWALLETD_INTEGRATION, '
              'an Ironwood-aware ZEBRA_BIN, and LIGHTWALLETD_BIN or a '
              'digest-pinned LIGHTWALLETD_DOCKER_IMAGE',
    timeout: const Timeout(Duration(minutes: 20)),
  );
}

Future<void> _mineTo(ZebraHarness zebra, int height) async {
  final current = await zebra.client.getBlockCount();
  if (current < height) await zebra.mineBlocks(height - current);
}
