@TestOn('vm')
library;

import 'dart:convert';
import 'dart:io';
import 'dart:math';

import 'package:test/test.dart';
import 'package:zcash_flutter/zcash_flutter.dart';

import 'harness.dart';
import 'lightwalletd_harness.dart';

const _seedHex =
    '000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f'
    '202122232425262728292a2b2c2d2e2f303132333435363738393a3b3c3d3e3f';
const _accountFingerprint = 'zip318-live-account-0';

// Needs an Ironwood-aware ZEBRA_BIN, LIGHTWALLETD_BIN or a digest-pinned
// LIGHTWALLETD_DOCKER_IMAGE, and a ZCASH_FFI_LIB with orchard-tx-build,
// orchard-note-discovery, ironwood-note-discovery and ironwood-tx-build.
// ZIP 258 closes Orchard at NU6.3, so the Orchard note is made below it.
void main() {
  final consensusSchedule = ZebraConsensusSchedule.stagedNu63(
    activationHeight: 130,
  );
  final nu63Activation = consensusSchedule.nativeRegtestNu63ActivationHeight!;
  final parameters = Zip318Parameters.forNetwork(
    ZcashConsensusNetwork.regtest,
    regtestNu63ActivationHeight: nu63Activation,
  );
  final ffiPath = Platform.environment['ZCASH_FFI_LIB'] ?? '';
  final enabled =
      Platform.environment.containsKey('ZEBRA_INTEGRATION') &&
      Platform.environment.containsKey('LIGHTWALLETD_INTEGRATION') &&
      ffiPath.isNotEmpty;

  test(
    'an Orchard note moves to Ironwood in two scheduled ZIP 318 transfers, '
    'the second funded by the change of the first',
    () async {
      final ffi = ZcashFfiBindings.open(ffiPath);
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
          bindings: ffi,
        );
        await zebra.mineAcceptedTransaction(
          await zebra.client.sendRawTransaction(funded.transactionHex),
        );
        final orchardHeight = await zebra.client.getBlockCount();
        final orchardValue = funded.orchardOutputZatoshis;

        lightwalletd = await LightwalletdHarness.start(
          backend: LightwalletdBackend.zebra(rpcPort: zebra.rpcPort),
        );
        final client = lightwalletd.client;
        final metadata = deriveNativeAccountMetadata(
          seedHex: _seedHex,
          network: ZcashNetwork.regtest,
          bindings: ffi,
        );
        Future<void> served(int height) => lightwalletd!.waitForSyncHeight(
          height,
          readBackendHeight: zebra!.client.getBlockCount,
        );
        Future<TreeState> treeAt(int height) async => treeStateFromLightwalletd(
          await client.getTreeStateAtHeight(height),
        );
        await served(orchardHeight);
        final wallet = ZcashWalletSyncState.atBirthday(
          network: ZcashAddressNetwork.regtest,
          cursor: ZcashLightwalletdSyncCursor.fromTreeState(
            await treeAt(orchardHeight - 1),
          ),
          accountFingerprint: _accountFingerprint,
        );
        final chainSync = openNativeLightwalletdSync(
          client: client,
          wallet: wallet,
          ufvk: metadata.ufvk,
          network: ZcashNetwork.regtest,
          allowExperimentalOrchardNotes: true,
          bindings: ffi,
        );
        Future<void> sync() => chainSync.syncToTip();
        final source = NativeLightwalletdSpendMaterialSource(
          client: client,
          ufvk: metadata.ufvk,
          network: ZcashNetwork.regtest,
          bindings: ffi,
        );
        await sync();
        expect(wallet.orchard.notes.single.value, orchardValue);
        expect(wallet.orchard.notes.single.witness, isNull);

        // The two largest denominations of the note, each with its fee.
        const fee = zip318TransferFeeZatoshis;
        final parts = const Zip318Denominations()
            .decompose(orchardValue - 2 * fee)
            .parts
            .take(2)
            .toList();
        final rng = Random(318);
        final session = <Zip318BroadcastSession>[];
        var unspent = wallet.orchard.notes.single;
        var startHeight = orchardHeight;
        final movedHeights = <int>[];
        for (final part in parts) {
          final transfer = Zip318Schedule.plan(
            decomposition: Zip318Decomposition(
              parts: [part],
              residualZatoshis: 0,
              parameters: parameters,
            ),
            startHeight: startHeight,
            canonicalFeeZatoshis: fee,
            fundingNoteHeight: unspent.height,
            rng: rng,
            parameters: parameters,
          ).transfers.single;
          expect(
            transfer.broadcastHeight,
            greaterThan(
              const Zip318AnchorSelection().boundaryAtOrAbove(unspent.height),
            ),
          );
          await _mineTo(zebra, transfer.broadcastHeight);
          final tip = await zebra.client.getBlockCount();
          await served(tip);
          await sync();

          final anchors = await Zip318BoundaryAnchors.draw(
            fundingNoteHeight: unspent.height,
            observedTipHeight: tip,
            broadcastHeight: transfer.broadcastHeight,
            fetch: treeAt,
            rng: rng,
            parameters: parameters,
          );
          expect(anchors.boundaryHeight % 144, 0);
          expect(anchors.boundaryHeight, lessThan(tip - tip % 144));
          final material = await acquireNativeSpendMaterial(
            wallet: wallet,
            request: ZcashSpendMaterialRequest.forPool(
              pool: 'orchard',
              accountFingerprint: _accountFingerprint,
              notes: [unspent],
              anchorHeight: anchors.boundaryHeight,
            ),
            source: source,
            chunkBlocks: 50,
          );
          final plan = planNativeZip318Transfer(
            transfer: transfer,
            funding: Zip318FundingSelection.select(
              transfer: transfer,
              notes: material.notes,
            ),
            anchors: anchors,
            observedTipHeight: tip,
            recipientAddress: kIronwoodProofUnifiedAddress,
            ufvk: metadata.ufvk,
            network: 'regtest',
            parameters: parameters,
            bindings: ffi,
          );
          expect(plan.orchardAnchorHex, material.anchor);
          expect(plan.orchardChangeZatoshis, unspent.value - part - fee);

          final built = buildNativeZip318Transfer(
            network: 'regtest',
            plan: plan,
            seedHex: _seedHex,
            regtestNu63ActivationHeight: nu63Activation,
            bindings: ffi,
          );
          expect(built.feeZatoshis, fee);
          expect(built.expiryHeight, transfer.expiryHeight);
          session.add(Zip318BroadcastSession()..claim(plan, chainHeight: tip));
          final txid = await zebra.client.sendRawTransaction(
            built.transactionHex,
          );
          expect(txid, built.txid);
          await zebra.mineAcceptedTransaction(txid);
          final minedHeight = await zebra.client.getBlockCount();
          movedHeights.add(minedHeight);
          await served(minedHeight);
          await sync();

          final made = [
            for (final note in wallet.orchard.notes)
              if (note.height == minedHeight) note,
          ];
          expect([
            for (final spend in wallet.orchard.spends) spend.nullifier,
          ], contains(unspent.nullifier));
          // The builder may pad the Orchard bundle with an output of no
          // value to the wallet itself, which the scan then reports.
          final change = made.singleWhere((note) => note.value > 0);
          expect(change.value, unspent.value - part - fee);
          expect(
            wallet.ironwood.notes.where((note) => note.height == minedHeight),
            [isA<ZcashScannedNote>().having((n) => n.value, 'value', part)],
          );
          unspent = change;
          startHeight = minedHeight;
        }

        expect(movedHeights, hasLength(2));
        expect(
          wallet.ironwood.notes.fold<int>(0, (sum, note) => sum + note.value),
          parts.fold<int>(0, (sum, part) => sum + part),
        );
        // The wallet's document survives a restart with both pools in it.
        final reopened = ZcashWalletSyncState.fromJson(
          (jsonDecode(jsonEncode(wallet.toJson())) as Map)
              .cast<String, Object?>(),
        );
        expect(reopened.ironwood.notes, hasLength(2));
      } finally {
        await lightwalletd?.shutdown();
        await zebra?.shutdown();
      }
    },
    skip: enabled
        ? false
        : 'needs ZEBRA_INTEGRATION, LIGHTWALLETD_INTEGRATION, ZCASH_FFI_LIB, '
              'an Ironwood-aware ZEBRA_BIN, and LIGHTWALLETD_BIN or a '
              'digest-pinned LIGHTWALLETD_DOCKER_IMAGE',
    timeout: const Timeout(Duration(minutes: 20)),
  );
}

Future<void> _mineTo(ZebraHarness zebra, int height) async {
  final current = await zebra.client.getBlockCount();
  if (current < height) await zebra.mineBlocks(height - current);
}
