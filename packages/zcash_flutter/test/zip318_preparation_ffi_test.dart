@TestOn('vm')
library;

import 'package:test/test.dart';
import 'package:zcash_flutter/zcash_flutter.dart';

void main() {
  group('NativeZip318Schedule', () {
    const grid = Zip318Parameters(nu63ActivationHeight: 40);
    test('tip 1439 excludes 1296 for target 1440', () {
      const atTip = NativeZip318Schedule(1439, grid);
      expect(atTip.anchorFor(1152), 1152);
      expect(atTip.anchorFor(1153), isNull);
      expect(const NativeZip318Schedule(1440, grid).anchorFor(1296), 1296);
      expect(
        const NativeZip318Schedule(1440, Zip318Parameters()).anchorFor(100),
        isNull,
      );
      expect(() => atTip.anchorFor(-1), throwsStateError);
    });

    test('native scheduling refuses unsupported timing overrides', () {
      const offGrid = Zip318Parameters(
        nu63ActivationHeight: 40,
        anchorBoundaryModulus: 100,
      );
      const wrongBranch = Zip318Parameters(
        network: ZcashConsensusNetwork.mainnet,
        nu63ActivationHeight: 40,
      );
      const customDelay = Zip318Parameters(meanDelayBlocks: 12);
      expect(
        () => const NativeZip318Schedule(1439, offGrid).anchorFor(1152),
        throwsArgumentError,
      );
      expect(
        () => const NativeZip318Schedule(1439, wrongBranch).expiryHeight,
        throwsArgumentError,
      );
      expect(
        () => const NativeZip318Schedule(1439, customDelay).retry({1: false}),
        throwsArgumentError,
      );
    });

    test('expiry rolls and slip counts time across NU7', () {
      expect(const NativeZip318Schedule(34559, grid).expiryHeight, 69120);
      expect(const NativeZip318Schedule(34560, grid).expiryHeight, 103680);
      const activation = Zip318Parameters(nu7ActivationHeight: 1200);
      const now = NativeZip318Schedule(1203, activation);
      expect(now.shift({3: 1206}, fromHeight: 1105, slip: 96).late, isFalse);
      final moved = now.shift({9: 1206}, fromHeight: 1104, slip: 96);
      expect(moved.late, isTrue);
      expect(moved.steps, {9: (1497, 207360)});
      expect(
        () => now.shift({2: 0}, fromHeight: 1198, slip: 96),
        throwsStateError,
      );
    });
  });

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
