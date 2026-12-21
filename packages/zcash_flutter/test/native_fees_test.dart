@TestOn('vm')
library;

import 'package:test/test.dart';
import 'package:zcash_flutter/zcash_flutter.dart';

import 'integration/harness.dart'
    show kIronwoodProofMinerAddress, kIronwoodProofMinerSecretKeyHex;

void main() {
  for (final (network, height, marginal) in [
    ('main', 3589999, 5000),
    ('main', 3590000, 1000),
    ('test', 4465025, 5000),
    ('test', 4465026, 1000),
    ('regtest', 99, 5000),
    ('regtest', 4465026, 5000),
  ]) {
    test('$network ZIP 317 and 318 fees at target $height', () {
      final fees = NativeZcashFees(
        network: network,
        targetHeight: height,
        regtestNu63ActivationHeight: network == 'regtest' ? 100 : null,
      );
      expect(fees.network, network);
      expect(fees.targetHeight, height);
      expect(fees.marginal, marginal);
      expect(fees.minimum, 2 * marginal);
      expect(fees.fee, fees.minimum);
      expect(fees.transfer, 3 * marginal);
      expect(fees.preparation, 16 * marginal);
      for (final count in [1, 2, 50]) {
        int sweep({int sapling = 0, int transparent = 0}) => NativeZcashFees(
          network: network,
          targetHeight: height,
          saplingInputs: sapling,
          transparentInputs: transparent,
          ironwoodOutputs: 1,
        ).fee;
        expect(sweep(sapling: count), (count == 1 ? 4 : count + 2) * marginal);
        expect(sweep(transparent: count), (count + 2) * marginal);
      }
    });
  }

  test('moves and sends pay for padded bundles and P2PKH actions', () {
    for (final (tIn, sIn, iIn, tOut, sOut, iOut, actions) in [
      (1, 0, 0, 0, 0, 1, 3),
      (50, 0, 0, 0, 0, 1, 52),
      (0, 1, 0, 0, 0, 1, 4),
      (0, 3, 0, 0, 0, 1, 5),
      (0, 0, 1, 1, 0, 0, 3),
      (0, 0, 1, 0, 1, 0, 4),
      (0, 0, 3, 0, 0, 2, 3),
    ]) {
      final fees = NativeZcashFees(
        network: 'main',
        targetHeight: 3590000,
        transparentInputs: tIn,
        saplingInputs: sIn,
        ironwoodInputs: iIn,
        transparentOutputs: tOut,
        saplingOutputs: sOut,
        ironwoodOutputs: iOut,
      );
      expect(fees.fee, actions * 1000);
      expect(fees.ironwoodActions, iIn == 3 ? 3 : 2);
    }
  });

  test('a transparent sweep shields the last zatoshi after the fee', () {
    final txid = '22' * 32;
    ShieldingPreparedSend sweep(int value) => prepareNativeShieldingSend(
      network: ZcashNetwork.regtest,
      destination: ShieldingDestination.ironwood,
      toInternalAddress: true,
      seedHex: '00' * 64,
      targetHeight: 101,
      regtestNu63ActivationHeight: 100,
      ironwoodAnchor: const IronwoodAnchorSource.anchor(
        orchardFamilyEmptyTreeRootHex,
      ),
      coins: TransparentCoinSet.fromUtxos(
        chainHeight: 100,
        coinbaseOutpoints: {'$txid:1'},
        utxos: [
          for (final index in [0, 1])
            AddressUtxo(
              address: kIronwoodProofMinerAddress,
              txid: txid,
              outputIndex: index,
              script: '76a914fc7250a211deddc70ee5a2738de5f07817351cef88ac',
              satoshis: value,
              height: 99,
            ),
        ],
      ),
      signingKeyForCoin: (_) => kIronwoodProofMinerSecretKeyHex,
      allowExperimentalBuild: true,
    );
    expect(() => sweep(15000), throwsA(isA<TransparentSelectionException>()));
    final built = sweep(15001);
    expect(built.feeZatoshis, 15000);
    expect(built.shieldedZatoshis, 1);
    final tx = decodeNativeTransaction(
      txHex: built.transactionHex,
      network: ZcashNetwork.regtest,
    );
    expect(tx.transparent.inputs.single.prevoutIndex, 0);
    expect(tx.transparent.outputs, isEmpty);
    expect(tx.ironwood.present, isTrue);
  });

  test('invalid heights, overrides and counts fail closed', () {
    for (final request in [
      () => NativeZcashFees(network: 'test', targetHeight: 0),
      () => NativeZcashFees(
        network: 'main',
        targetHeight: 3590000,
        regtestNu63ActivationHeight: 1,
      ),
      () => NativeZcashFees(
        network: 'regtest',
        targetHeight: 100,
        saplingInputs: -1,
      ),
      () => NativeZcashFees(
        network: 'regtest',
        targetHeight: 100,
        transparentInputs: 1 << 40,
      ),
    ]) {
      expect(request, throwsStateError);
    }
  });
}
