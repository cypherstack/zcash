@TestOn('vm')
library;

import 'package:test/test.dart';
import 'package:zcash_flutter/zcash_flutter.dart';

void main() {
  group('native capability snapshot', () {
    test('documents native capability statuses without native imports', () {
      final documented = NativeCapabilitySnapshot.documented;

      expect(
        documented.statusFor(NativeCapability.unifiedAddressDerivation),
        CapabilityStatus.supported,
      );
      expect(
        documented.statusFor(NativeCapability.transparentAddressDerivation),
        CapabilityStatus.supported,
      );
      expect(
        documented.statusFor(NativeCapability.equihashSolver),
        CapabilityStatus.supported,
      );
      expect(
        documented.statusFor(NativeCapability.orchardReceiverExposure),
        CapabilityStatus.exposed,
      );
    });

    test('parses native capability snapshots fail-closed', () {
      final parsed = NativeCapabilitySnapshot.fromJson({
        'capabilities': {
          'zip318_engine': 'supported',
          'ironwood_transaction_build': 'unsupported',
        },
      });

      expect(
        parsed.statusFor(NativeCapability.zip318Engine),
        CapabilityStatus.supported,
      );
      expect(
        parsed.statusFor(NativeCapability.ironwoodTransactionBuild),
        CapabilityStatus.unsupported,
      );
      expect(
        parsed.statusFor(NativeCapability.equihashSolver),
        CapabilityStatus.unsupported,
      );
      expect(
        () => NativeCapabilitySnapshot.fromJson({
          'capabilities': {'future_feature': 'supported'},
        }),
        throwsA(
          isA<StateError>().having(
            (error) => error.message,
            'message',
            contains('unsupported key "future_feature"'),
          ),
        ),
      );
      expect(
        () => NativeCapabilitySnapshot.fromJson({
          'capabilities': {'zip318_engine': 'maybe'},
        }),
        throwsA(
          isA<StateError>().having(
            (error) => error.message,
            'message',
            contains('unsupported native capability status "maybe"'),
          ),
        ),
      );
    });
  });
}
