@TestOn('vm')
library;

import 'package:test/test.dart';
import 'package:zcash_flutter/zcash_flutter.dart';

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
