@TestOn('vm')
library;

import 'package:test/test.dart';
import 'package:zcash_flutter/zcash_flutter.dart';

void main() {
  test('estimates count the spacing of each block after the scanned tip', () {
    expect(
      nativeZcashBlockTimes(
        parameters: Zip318Parameters.mainnet,
        tipHeight: 0,
        heights: [0, 1],
      ).values.map((v) => v.inSeconds),
      [0, 150],
    );
    for (final params in [Zip318Parameters.mainnet, Zip318Parameters.testnet]) {
      final constants = nativeNetworkConstants(network: params.network.name);
      expect(
        constants.activationByName('Nu6.3')?.activationHeight,
        params.nu63ActivationHeight,
      );
      final activation = constants.activationByName('Nu7')!.activationHeight;
      expect(activation, params.nu7ActivationHeight);
      final tip = activation - 2;
      final estimates = nativeZcashBlockTimes(
        parameters: params,
        tipHeight: tip,
        heights: [
          tip - 1,
          tip,
          tip + 1,
          activation,
          activation + 1,
          activation,
        ],
      );
      expect(estimates.values.map((v) => v.inSeconds), [0, 0, 75, 100, 125]);
      expect(
        nativeZcashBlockTimes(
          parameters: params,
          tipHeight: activation,
          heights: [activation + 2],
        ).values.single.inSeconds,
        50,
      );
    }
    expect(
      nativeZcashBlockTimes(
        parameters: const Zip318Parameters(nu63ActivationHeight: 122),
        tipHeight: 120,
        heights: [123],
      )[123],
      const Duration(seconds: 225),
    );
  });

  test('a private NU7 estimate leaves the signing branch unchanged', () {
    const params = Zip318Parameters(
      nu63ActivationHeight: 122,
      nu7ActivationHeight: 130,
    );
    expect(
      nativeZcashBlockTimes(
        parameters: params,
        tipHeight: 128,
        heights: [131],
      )[131],
      const Duration(seconds: 125),
    );
    expect(
      NativeZcashFees(
        network: 'regtest',
        targetHeight: 131,
        regtestNu63ActivationHeight: 122,
      ).expiryHeight,
      171,
    );
  });

  test(
    'ordinary expiry follows the target branch and Sapling closes at NU8',
    () {
      for (final (network, target, delta, closed) in [
        ('main', 1, 20, false),
        ('main', 419200, 20, false),
        ('test', 1, 20, false),
        ('test', 280000, 20, false),
        ('main', 653599, 20, false),
        ('main', 653600, 40, false),
        ('main', 3000000, 40, false),
        ('main', 3543404, 40, false),
        ('main', 3543405, 120, false),
        ('test', 4465025, 40, false),
        ('test', 4465026, 120, false),
        ('regtest', 4000000, 40, false),
        ('main', 3684999, 120, false),
        ('main', 3685000, 120, true),
        ('test', 4725999, 120, false),
        ('test', 4726000, 120, true),
      ]) {
        final quote = NativeZcashFees(network: network, targetHeight: target);
        expect(quote.expiryHeight, target + delta);
        expect(quote.saplingDepositsClosed, closed);
      }
    },
  );

  test('ordinary expiry saturates at the last representable height', () {
    final quote = NativeZcashFees(network: 'main', targetHeight: 0xffffffff);
    expect(quote.expiryHeight, 0xffffffff);
  });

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
