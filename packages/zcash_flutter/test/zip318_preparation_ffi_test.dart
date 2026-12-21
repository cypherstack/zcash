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
      for (final transfer in plan.transfers) {
        expect(
          transfer.denominationZatoshis,
          inInclusiveRange(1000000, 1000000000000),
        );
        var units = transfer.denominationZatoshis;
        while (units % 10 == 0) {
          units ~/= 10;
        }
        expect(units, anyOf(1, 2, 5));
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

    test('the signed-plan preview uses ZIP 318 denominations and expiry', () {
      const engine = NativeZip318Engine(
        'regtest',
        regtestNu63ActivationHeight: 100,
      );
      const denominations = [
        10000000000,
        2000000000,
        200000000,
        100000000,
        20000000,
        20000000,
        5000000,
      ];
      const total =
          12345000000 +
          7 * zip318TransferFeeZatoshis +
          zip318PreparationFeeZatoshis;
      final note = ZcashScannedNote(
        pool: 'orchard',
        tx: '00' * 32,
        nullifier: '01' * 32,
        output: 0,
        value: total,
        height: 99,
      );
      final plan = engine.preview(1000, [note]).plan;
      expect(plan.preparations, hasLength(1));
      expect(
        plan.transfers.map((t) => t.denominationZatoshis),
        unorderedEquals(denominations),
      );
      expect(plan.migratedZatoshis + plan.totalFeeZatoshis, total);
      expect(plan.residualZatoshis, 0);
      final prepared = plan.preparations.single.broadcastHeight;
      for (final transfer in plan.transfers) {
        expect(transfer.broadcastHeight, greaterThanOrEqualTo(prepared));
        expect(transfer.expiryHeight, 2 * 34560);
      }
      expect(() => engine.preview(1000, [note, note]), throwsStateError);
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
}
