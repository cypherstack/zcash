import 'package:test/test.dart';
import 'package:zcash/zcash.dart';

void main() {
  group('v6 transaction summary', () {
    Map<String, dynamic> summaryJson({Map<String, Object?>? ironwood}) => {
      'network': 'regtest',
      'txid': 'ab' * 32,
      'version': 'v6',
      'header': 0,
      'version_group_id': 0,
      'consensus_branch_id': 'nu6.3',
      'consensus_branch_id_hex': '37a5165b',
      'lock_time': 0,
      'expiry_height': 30,
      'transparent': {'present': true, 'vin': 1, 'vout': 0},
      'sapling': {'present': false, 'spends': 0, 'outputs': 0},
      'orchard': {'present': false, 'actions': 0},
      'ironwood': ?ironwood,
      'sprout': {'present': false, 'joinsplits': 0},
    };

    test('parses the v6 transaction version', () {
      expect(
        ZcashTransactionVersion.fromJson('v6'),
        ZcashTransactionVersion.v6,
      );
      expect(ZcashTransactionVersion.v6.label, 'v6');
    });

    test('reports the Ironwood bundle separately from Orchard', () {
      final summary = ZcashTransactionSummary.fromJson(
        summaryJson(ironwood: {'present': true, 'actions': 2}),
      );
      expect(summary.version, ZcashTransactionVersion.v6);
      expect(summary.ironwood.present, isTrue);
      expect(summary.ironwood.actions, 2);
      expect(summary.orchard.present, isFalse);
      expect(summary.toJson()['ironwood'], {'present': true, 'actions': 2});
    });

    test('treats a summary without an Ironwood field as having no bundle', () {
      final summary = ZcashTransactionSummary.fromJson(summaryJson());
      expect(summary.ironwood.present, isFalse);
      expect(summary.ironwood.actions, 0);
    });
  });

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
