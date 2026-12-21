@TestOn('vm')
library;

import 'package:test/test.dart';
import 'package:zcash_flutter/zcash_flutter.dart';

void main() {
  group('planNativeZip318Migration', () {
    test('funds every transfer from a prepared note of its amount and fee', () {
      const notes = [370060000, 50000000, 1234567];
      final plan = planNativeZip318Migration(
        network: 'regtest',
        noteValues: notes,
        tipHeight: 1000,
        regtestNu63ActivationHeight: 100,
      );
      expect(plan.transfers, isNotEmpty);
      final denominations = const Zip318Denominations();
      for (final transfer in plan.transfers) {
        expect(
          denominations.isCanonical(transfer.denominationZatoshis),
          isTrue,
        );
        expect(transfer.feeZatoshis, plan.transferFeeZatoshis);
        expect(transfer.broadcastHeight, greaterThanOrEqualTo(1000));
        expect(transfer.expiryHeight % 34560, 0);
      }
      expect(plan.transferFeeZatoshis, 15000);
      expect(
        plan.preparationFeeZatoshis,
        plan.preparations.length * zip318PreparationFeeZatoshis,
      );
      final funding = plan.transfers.fold<int>(
        0,
        (sum, t) => sum + t.fundingZatoshis,
      );
      expect(
        notes.reduce((a, b) => a + b),
        funding + plan.preparationFeeZatoshis + plan.residualZatoshis,
      );
      for (final preparation in plan.preparations) {
        expect(
          preparation.inputs.length + preparation.outputs.length,
          lessThanOrEqualTo(zip318PreparationActions),
        );
        expect(preparation.broadcastHeight, greaterThanOrEqualTo(1000));
      }
    });

    test('funds the exact crossing at the first mineable height', () {
      for (final (network, activation) in [
        ('main', 3590000),
        ('test', 4465026),
      ]) {
        for (final (tip, fee) in [
          (activation - 2, 15000),
          (activation - 1, 3000),
        ]) {
          final plan = planNativeZip318Migration(
            network: network,
            noteValues: [100000000 + fee],
            tipHeight: tip,
          );
          expect(plan.directFunding, [0]);
          expect(plan.totalFeeZatoshis, fee);
          expect(plan.migratedZatoshis, 100000000);
          expect(plan.residualZatoshis, 0);
        }
      }
    });

    test('says when the notes hold too little for a transfer', () {
      expect(
        () => planNativeZip318Migration(
          network: 'regtest',
          noteValues: const [500000],
          tipHeight: 1000,
          regtestNu63ActivationHeight: 100,
        ),
        throwsA(
          isA<StateError>().having(
            (e) => e.message,
            'message',
            contains('nothing_to_migrate'),
          ),
        ),
      );
    });

    test('refuses a seeded draw from a library built for wallets', () {
      expect(
        () => planNativeZip318Migration(
          network: 'regtest',
          noteValues: const [100000000],
          tipHeight: 1000,
          rngSeedHex: '07' * 32,
        ),
        throwsA(isA<StateError>()),
      );
    });
  });

  test('a preparation that holds no notes is refused', () {
    expect(
      () => buildNativeZip318Preparation(
        network: 'regtest',
        targetHeight: 1001,
        expiryHeight: 69120,
        notes: const [],
        anchorHex: '00' * 32,
        outputZatoshis: const [100000],
        seedHex: '00' * 32,
        regtestNu63ActivationHeight: 100,
      ),
      throwsA(
        isA<StateError>().having(
          (e) => e.message,
          'message',
          isNot(contains('00' * 32)),
        ),
      ),
    );
  });
}
