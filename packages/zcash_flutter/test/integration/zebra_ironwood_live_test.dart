@TestOn('vm')
library;

import 'dart:convert';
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
  int? shieldBlockHeight;
  int? ironwoodHeight;
  int? ironwoodValue;
  ZcashScannedNote? shieldedIronwoodNote;
  String? shieldedIronwoodAnchor;
  int? ironwoodSpendBlockHeight;
  String? ironwoodSpendTxid;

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
        shieldBlockHeight = await harness!.client.getBlockCount();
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

        ironwoodValue = built.ironwoodOutputZatoshis;
        expect(built.version, 'v6');
        expect(built.consensusBranchId, 'nu6.3');
        expect(built.ironwoodActions, 2);
        expect(built.isConsensusValid, isTrue);

        final txid = await harness!.client.sendRawTransaction(
          built.transactionHex,
        );
        expect(txid, built.txid);

        final hash = await harness!.mineAcceptedTransaction(txid);
        ironwoodHeight = await harness!.client.getBlockCount();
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

    test('the two pools are discovered independently', () async {
      if (harness == null || ironwoodHeight == null) {
        fail('the Ironwood shielding prerequisite did not complete');
      }

      final rawBlocks = <String>[
        for (var h = shieldBlockHeight!; h <= ironwoodHeight!; h++)
          await harness!.client.getRawBlock('$h'),
      ];
      final converted = ZcashCompactBlockConversion.fromJson(
        _nativeOk(
          ffi!.compactBlocksFromRawBlocks(
            encodeCompactBlockRequest(
              network: 'regtest',
              rawBlockHex: rawBlocks,
              regtestNu63ActivationHeight: nu63Activation,
            ),
          ),
        ),
      );
      expect(converted.orchardCommitmentTreeSize, 2);
      expect(converted.ironwoodCommitmentTreeSize, 2);

      final scanned = ZcashScanResult.fromJson(
        _nativeOk(
          ffi!.scanCompactBlocksRaw(
            _regtestScanUfvk(),
            'regtest',
            jsonEncode({
              'include_orchard_witnesses': true,
              'blocks': converted.toScanEntries(),
            }),
          ),
        ),
        allowExperimentalOrchardNotes: true,
      );

      final ironwood = scanned.notes
          .where((n) => n.pool == 'ironwood' && n.height == ironwoodHeight)
          .toList();
      expect(
        ironwood,
        hasLength(1),
        reason:
            'shielding created exactly one Ironwood note, and it must be '
            'discoverable by the same account key that received the Orchard '
            'one — ZIP 229 adds no Ironwood address, so no new key is involved',
      );
      expect(ironwood.single.value, ironwoodValue);
      expect(
        ironwood.single.noteVersion,
        'v3',
        reason:
            'an Ironwood note carries the ZIP 2005 V3 plaintext; a v2 here '
            'would mean it had been read out of the wrong pool',
      );

      final orchard = scanned.notes.singleWhere((n) => n.pool == 'orchard');
      expect(orchard.height, shieldBlockHeight);
      expect(orchard.noteVersion, 'v2');

      expect(scanned.orchardAnchor, isNotNull);
      expect(scanned.ironwoodAnchor, isNotNull);
      expect(scanned.ironwoodAnchor, isNot(scanned.orchardAnchor));

      final treeState = await harness!.client.getTreeState('$ironwoodHeight');
      expect(treeState.ironwood?.finalState, isNotNull);
      expect(
        ironwood.single.commitmentPosition,
        isNotNull,
        reason:
            'an Ironwood note is positioned in the Ironwood tree, which is '
            'not the Orchard one',
      );

      shieldedIronwoodNote = ironwood.single;
      shieldedIronwoodAnchor = scanned.ironwoodAnchor;
    });

    test('the shielded Ironwood note can be spent', () async {
      if (harness == null || shieldedIronwoodNote == null) {
        fail(
          'the discovered shielded Ironwood note prerequisite did not complete',
        );
      }

      final note = shieldedIronwoodNote!;
      const change = 400000;
      final tip = await harness!.client.getBlockCount();

      final quoted = quoteNativeIronwoodFee(
        network: ZcashNetwork.regtest,
        targetHeight: tip + 1,
        regtestNu63ActivationHeight: nu63Activation,
        anchor: IronwoodAnchorSource.anchor(shieldedIronwoodAnchor!),
        inputs: const [],
        ironwoodSpends: [
          IronwoodBuildIronwoodSpendNote.fromScannedNote(
            note,
            anchorHex: shieldedIronwoodAnchor!,
          ),
        ],
        seedHex: _testSeedHex,
        ironwoodOutput: const IronwoodBuildOutput(
          address: kIronwoodProofUnifiedAddress,
        ),
        ironwoodChangeZatoshis: change,
        allowExperimentalIronwoodBuild: true,
        bindings: ffi,
      );
      expect(quoted.consensusBranchId, 'nu6.3');
      expect(quoted.ironwoodSpends, 1);
      expect(quoted.totalInputZatoshis, note.value);
      expect(quoted.isFunded, isTrue);

      final built = buildNativeIronwoodTransaction(
        network: ZcashNetwork.regtest,
        targetHeight: tip + 1,
        regtestNu63ActivationHeight: nu63Activation,
        anchor: IronwoodAnchorSource.anchor(shieldedIronwoodAnchor!),
        inputs: const [],
        ironwoodSpends: [
          IronwoodBuildIronwoodSpendNote.fromScannedNote(
            note,
            anchorHex: shieldedIronwoodAnchor!,
          ),
        ],
        seedHex: _testSeedHex,
        ironwoodOutput: const IronwoodBuildOutput(
          address: kIronwoodProofUnifiedAddress,
        ),
        ironwoodChangeZatoshis: change,
        allowExperimentalIronwoodBuild: true,
        bindings: ffi,
      );

      expect(
        quoted.feeZatoshis,
        built.feeZatoshis,
        reason:
            'the quote must be the fee the build charges — this transaction is '
            'about to be accepted and mined at exactly this fee',
      );
      expect(
        quoted.maxIronwoodOutputZatoshis,
        built.ironwoodOutputZatoshis,
        reason:
            'the change was quoted as an output too, so the maximum payable is '
            'exactly what the build paid when it took the remainder',
      );

      expect(built.spendsIronwood, isTrue);
      expect(built.version, 'v6');
      expect(built.consensusBranchId, 'nu6.3');
      expect(built.ironwoodInputZatoshis, note.value);
      expect(built.ironwoodChangeZatoshis, change);
      expect(
        built.ironwoodOutputZatoshis,
        note.value - change - built.feeZatoshis,
      );
      expect(built.vin, 0);

      final txid = await harness!.client.sendRawTransaction(
        built.transactionHex,
      );
      expect(txid, built.txid);

      final hash = await harness!.mineAcceptedTransaction(txid);
      final block = await harness!.client.getBlock(hash);
      expect(
        block.transactions,
        contains(built.txid),
        reason: 'the node mined the spend of the shielded Ironwood note',
      );
      ironwoodSpendBlockHeight = await harness!.client.getBlockCount();
      ironwoodSpendTxid = built.txid;

      final again = buildNativeIronwoodTransaction(
        network: ZcashNetwork.regtest,
        targetHeight: tip + 2,
        regtestNu63ActivationHeight: nu63Activation,
        anchor: IronwoodAnchorSource.anchor(shieldedIronwoodAnchor!),
        inputs: const [],
        ironwoodSpends: [
          IronwoodBuildIronwoodSpendNote.fromScannedNote(
            note,
            anchorHex: shieldedIronwoodAnchor!,
          ),
        ],
        seedHex: _testSeedHex,
        ironwoodOutput: const IronwoodBuildOutput(
          address: kIronwoodProofUnifiedAddress,
        ),
        ironwoodChangeZatoshis: change,
        allowExperimentalIronwoodBuild: true,
        bindings: ffi,
      );
      await expectLater(
        harness!.client.sendRawTransaction(again.transactionHex),
        throwsA(isA<ZebraRpcException>()),
        reason:
            'the note is spent; only the network knows that, which is exactly '
            'what a wallet has to track',
      );
    });

    test('the spent Ironwood note is observed spent by a scan', () async {
      if (harness == null || ironwoodSpendBlockHeight == null) {
        fail('the mined Ironwood spend prerequisite did not complete');
      }

      final note = shieldedIronwoodNote!;
      final nullifier = note.nullifier;
      expect(
        nullifier,
        isNotNull,
        reason: 'the account key derives its own notes\' nullifiers',
      );

      final rawBlocks = <String>[
        for (var h = shieldBlockHeight!; h <= ironwoodSpendBlockHeight!; h++)
          await harness!.client.getRawBlock('$h'),
      ];
      final converted = ZcashCompactBlockConversion.fromJson(
        _nativeOk(
          ffi!.compactBlocksFromRawBlocks(
            encodeCompactBlockRequest(
              network: 'regtest',
              rawBlockHex: rawBlocks,
              regtestNu63ActivationHeight: nu63Activation,
            ),
          ),
        ),
      );

      final scanned = ZcashScanResult.fromJson(
        _nativeOk(
          ffi!.scanCompactBlocksRaw(
            _regtestScanUfvk(),
            'regtest',
            jsonEncode({'blocks': converted.toScanEntries()}),
          ),
        ),
        allowExperimentalOrchardNotes: true,
      );

      final spends = scanned.spends
          .where((s) => s.nullifier == nullifier)
          .toList();
      expect(
        spends,
        hasLength(1),
        reason:
            'the shielded Ironwood note was spent on this chain, and the '
            'nullifier the scanner exported for it is the one the spending '
            'transaction revealed',
      );
      expect(spends.single.pool, 'ironwood');
      expect(spends.single.height, ironwoodSpendBlockHeight);
      expect(spends.single.tx, _reverseTxidHex(ironwoodSpendTxid!));

      final spentNote = scanned.notes[spends.single.noteIndex!];
      expect(spentNote.pool, 'ironwood');
      expect(spentNote.value, note.value);
      expect(
        spentNote.nullifier,
        nullifier,
        reason: 'the spend must point at the note it spent',
      );
      expect(
        spends.single.tx,
        isNot(spentNote.tx),
        reason:
            'the note arrived in the shielding transaction and left in the spend; two '
            'transactions, and both are named the same way',
      );

      final tail = ZcashCompactBlockConversion.fromJson(
        _nativeOk(
          ffi!.compactBlocksFromRawBlocks(
            encodeCompactBlockRequest(
              network: 'regtest',
              rawBlockHex: [
                await harness!.client.getRawBlock('$ironwoodSpendBlockHeight'),
              ],
              regtestNu63ActivationHeight: nu63Activation,
            ),
          ),
        ),
      );
      final incremental = ZcashScanResult.fromJson(
        _nativeOk(
          ffi!.scanCompactBlocksRaw(
            _regtestScanUfvk(),
            'regtest',
            jsonEncode({
              'blocks': tail.toScanEntries(),
              'watched_nullifiers': ZcashWatchedNullifiers(
                ironwood: [nullifier!],
              ).toJson(),
            }),
          ),
        ),
        allowExperimentalOrchardNotes: true,
      );
      expect(incremental.spends, hasLength(1));
      expect(incremental.spends.single.nullifier, nullifier);
      expect(incremental.spends.single.noteIndex, isNull);

      // Spends match on (pool, nullifier), so Orchard finds nothing.
      final crossed = ZcashScanResult.fromJson(
        _nativeOk(
          ffi!.scanCompactBlocksRaw(
            _regtestScanUfvk(),
            'regtest',
            jsonEncode({
              'blocks': tail.toScanEntries(),
              'watched_nullifiers': ZcashWatchedNullifiers(
                orchard: [nullifier],
              ).toJson(),
            }),
          ),
        ),
        allowExperimentalOrchardNotes: true,
      );
      expect(crossed.spends, isEmpty);
    });

    test('the wallet\'s Ironwood balance reflects the spend', () async {
      if (harness == null || ironwoodSpendBlockHeight == null) {
        fail('the mined Ironwood spend prerequisite did not complete');
      }

      final rawBlocks = <String>[
        for (var h = shieldBlockHeight!; h <= ironwoodSpendBlockHeight!; h++)
          await harness!.client.getRawBlock('$h'),
      ];
      final converted = ZcashCompactBlockConversion.fromJson(
        _nativeOk(
          ffi!.compactBlocksFromRawBlocks(
            encodeCompactBlockRequest(
              network: 'regtest',
              rawBlockHex: rawBlocks,
              regtestNu63ActivationHeight: nu63Activation,
            ),
          ),
        ),
      );
      final scanned = ZcashScanResult.fromJson(
        _nativeOk(
          ffi!.scanCompactBlocksRaw(
            _regtestScanUfvk(),
            'regtest',
            jsonEncode({
              'include_orchard_witnesses': true,
              'blocks': converted.toScanEntries(),
            }),
          ),
        ),
        allowExperimentalOrchardNotes: true,
      );

      final notes = IronwoodNoteSet.fromScan(
        notes: scanned.notes,
        spends: scanned.spends,
      );

      final shielded = notes.tracked
          .where((t) => t.note.nullifier == shieldedIronwoodNote!.nullifier)
          .toList();
      expect(shielded, hasLength(1));
      expect(
        shielded.single.status,
        IronwoodNoteStatus.spent,
        reason:
            'this note was spent on this chain; a wallet still offering it '
            'would build a transaction the network rejects',
      );
      expect(shielded.single.spend!.height, ironwoodSpendBlockHeight);

      for (final note in notes.spendable) {
        expect(
          note.nullifier,
          isNot(shieldedIronwoodNote!.nullifier),
          reason: 'the spent note must not appear in the spendable set',
        );
      }
      expect(
        notes.spendableZatoshis,
        lessThan(notes.spendableZatoshis + shieldedIronwoodNote!.value),
      );
      expect(
        notes.spendable,
        isNotEmpty,
        reason:
            'the spend paid Ironwood back to this account, so there is still '
            'spendable value after it',
      );
      expect(notes.hasCompleteSpendComponents, isTrue);
      expect(
        notes.tracked.every((t) => t.note.pool == 'ironwood'),
        isTrue,
        reason: 'the pre-activation Orchard note is not this set\'s',
      );
    });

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

Map<String, Object?> _nativeOk(String raw) {
  final json = (jsonDecode(raw) as Map).cast<String, Object?>();
  if (json['status'] != 'ok') {
    throw StateError(
      'native build failed [${json['category']}]: ${json['error']}',
    );
  }
  return json;
}

const _testSeedHex =
    '000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f'
    '202122232425262728292a2b2c2d2e2f303132333435363738393a3b3c3d3e3f';

String _reverseTxidHex(String txid) {
  final bytes = [
    for (var i = 0; i < txid.length; i += 2) txid.substring(i, i + 2),
  ];
  return bytes.reversed.join();
}

String _regtestScanUfvk() {
  final metadata = deriveNativeAccountMetadata(
    seedHex: _testSeedHex,
    network: ZcashNetwork.regtest,
    bindings: ZcashFfiBindings.open(Platform.environment['ZCASH_FFI_LIB']!),
  );
  return metadata.ufvk;
}

Future<void> _mineTo(ZebraHarness harness, int height) async {
  final current = await harness.client.getBlockCount();
  if (current >= height) return;
  await harness.mineBlocks(height - current);
}
