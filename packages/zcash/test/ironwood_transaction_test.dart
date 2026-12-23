import 'package:test/test.dart';
import 'package:zcash/zcash.dart';

void main() {
  group('tree state anchor source', () {
    test('parses the Ironwood tree alongside Sapling and Orchard', () {
      final state = TreeState.fromJson({
        'hash': 'ab' * 32,
        'height': 3428143,
        'time': 0,
        'sapling': {
          'commitments': {'finalState': '01'},
        },
        'orchard': {
          'commitments': {'finalState': '02'},
        },
        'ironwood': {
          'commitments': {'finalState': '03'},
        },
      });
      expect(state.sapling?.finalState, '01');
      expect(state.orchard?.finalState, '02');
      expect(state.ironwood?.finalState, '03');
    });

    test('leaves the Ironwood tree null before activation', () {
      final state = TreeState.fromJson({
        'hash': 'ab' * 32,
        'height': 3000000,
        'time': 0,
        'orchard': {
          'commitments': {'finalState': '02'},
        },
      });
      expect(state.ironwood, isNull);
    });
  });

  group('capability matrix', () {
    test('documents Ironwood transaction build as supported by default', () {
      expect(
        NativeCapabilitySnapshot.documented.statusFor(
          NativeCapability.ironwoodTransactionBuild,
        ),
        CapabilityStatus.supported,
      );
    });

    test('round-trips the experimental Ironwood build status through JSON', () {
      final snapshot = NativeCapabilitySnapshot.fromJson({
        'capabilities': {
          'unified_address_derivation': 'supported',
          'transparent_address_derivation': 'supported',
          'equihash_solver': 'supported',
          'orchard_receiver_exposure': 'exposed',
          'ironwood_transaction_build': 'experimental',
        },
      });
      expect(
        snapshot.statusFor(NativeCapability.ironwoodTransactionBuild),
        CapabilityStatus.experimental,
      );
    });
  });
}
