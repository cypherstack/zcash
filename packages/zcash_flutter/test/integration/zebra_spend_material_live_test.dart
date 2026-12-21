@TestOn('vm')
library;

import 'dart:io';

import 'package:test/test.dart';
import 'package:zcash_flutter/zcash_flutter.dart';

import 'harness.dart';
import 'lightwalletd_harness.dart';
import 'wallet_db_harness.dart';

void main() {
  final consensusSchedule = ZebraConsensusSchedule.stagedNu63(
    activationHeight: 130,
  );
  final nu63Activation = consensusSchedule.nativeRegtestNu63ActivationHeight!;
  final enabled =
      Platform.environment.containsKey('ZEBRA_INTEGRATION') &&
      Platform.environment.containsKey('LIGHTWALLETD_INTEGRATION');

  test(
    'reopened WalletDb proposes, signs and mines a payment from local trees',
    () async {
      final dir = await Directory.systemTemp.createTemp('ironwood-wallet-');
      WalletDbHarness? wallet;
      ZebraHarness? zebra;
      LightwalletdHarness? lightwalletd;
      try {
        zebra = await ZebraHarness.start(
          schedule: consensusSchedule,
          minerAddress: kIronwoodProofMinerAddress,
        );
        await zebra.mineBlocks(101);
        await _mineTo(zebra, nu63Activation + 2);
        lightwalletd = await LightwalletdHarness.start(
          backend: LightwalletdBackend.zebra(rpcPort: zebra.rpcPort),
        );

        final tipBeforeShield = await zebra.client.getBlockCount();
        final shielding = prepareNativeShieldingSend(
          network: ZcashNetwork.regtest,
          destination: ShieldingDestination.ironwood,
          coins: await _oneMatureCoin(zebra, tipBeforeShield),
          toAddress: kIronwoodProofUnifiedAddress,
          targetHeight: tipBeforeShield + 1,
          receivers: const [kMinerReceiver],
          seedHex: kMinerSeedHex,
          ironwoodAnchor: IronwoodAnchorSource.tree(
            (await zebra.client.getTreeState(
                  '$tipBeforeShield',
                )).ironwood?.finalState ??
                '',
          ),
          regtestNu63ActivationHeight: nu63Activation,
          allowExperimentalBuild: true,
        );
        await zebra.mineAcceptedTransaction(
          await zebra.client.sendRawTransaction(shielding.transactionHex),
        );
        final shieldHeight = await zebra.client.getBlockCount();
        wallet = WalletDbHarness(
          zebra: zebra,
          lightwalletd: lightwalletd,
          activation: nu63Activation,
          birthday: shieldHeight,
          directory: dir,
        );
        await wallet.open(create: true);
        expect(await wallet.sync(), shieldHeight);
        await wallet.close();
        await zebra.mineBlocks(3);
        await wallet.open();
        final tip = await wallet.sync();
        final note = await wallet.deposit('ironwood');
        expect(note.witness, isNull);
        expect(note.height, shieldHeight);
        final db = wallet.db;
        final request = {
          'op': 'delivery',
          'source': 'ironwood',
          'tip': tip,
          'expiry': tip + 41,
          'payments': [
            {
              'address': kIronwoodProofUnifiedAddress,
              'amount': note.value ~/ 2,
              'pool': 'ironwood',
              'memo': '616263',
            },
          ],
          'nullifiers': [note.nullifier!],
          'send_all': false,
        };
        final preview = await db({...request, 'action': 'preview'});
        final signed = await db({
          ...request,
          'action': 'prepare',
          'seed': kMinerSeedHex,
        });
        expect(signed['fee'], preview['fee']);
        expect(signed['change'], preview['change']);
        final txid = signed['txid'] as String;
        final delivery = {'op': 'delivery', 'txid': txid};
        final attempt = await db({
          ...delivery,
          'action': 'begin',
          'token': signed['token'],
          'migration': false,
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
        final height = await wallet.sync();
        final view = await db({'op': 'view'});
        final page = await db({
          'op': 'history',
          'offset': 0,
          'revision': view['revision'],
        });
        final payment = (page['entries'] as List).cast<Map>().first;
        expect(payment['height'], height);
        expect(payment['fee'], signed['fee']);
        expect(payment['spent'], note.value);
        final memos = await db({'op': 'memos', 'txid': txid, 'height': height});
        expect(memos['known'], isTrue);
        expect((memos['memos'] as List).contains('616263'), isTrue);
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
    timeout: const Timeout(Duration(minutes: 10)),
  );
}

Future<void> _mineTo(ZebraHarness zebra, int height) async {
  final current = await zebra.client.getBlockCount();
  if (current < height) await zebra.mineBlocks(height - current);
}

Future<TransparentCoinSet> _oneMatureCoin(
  ZebraHarness zebra,
  int chainHeight,
) async {
  final utxos = await zebra.client.getAddressUtxos([
    kIronwoodProofMinerAddress,
  ]);
  final all = TransparentCoinSet.fromUtxos(
    utxos: utxos,
    chainHeight: chainHeight,
    coinbaseOutpoints: {
      for (final utxo in utxos) '${utxo.txid}:${utxo.outputIndex}',
    },
  );
  final chosen = all.spendable.first.utxo;
  return TransparentCoinSet.fromUtxos(
    utxos: [chosen],
    chainHeight: chainHeight,
    coinbaseOutpoints: {'${chosen.txid}:${chosen.outputIndex}'},
  );
}
