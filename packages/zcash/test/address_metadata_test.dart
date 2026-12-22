import 'package:test/test.dart';
import 'package:zcash/zcash.dart';

void main() {
  group('ZcashAddressMetadata', () {
    test('parses structured unified receiver metadata', () {
      final metadata = ZcashAddressMetadata.fromJson({
        'network': 'mainnet',
        'receiver_type': 'unified',
        'pool': 'mixed',
        'receivers': {'orchard': true, 'sapling': true, 'transparent': true},
      });

      expect(metadata.network, ZcashAddressNetwork.mainnet);
      expect(metadata.receiverType, ZcashAddressReceiverType.unified);
      expect(metadata.pool, ZcashAddressPool.mixed);
      expect(metadata.receivers.orchard, isTrue);
      expect(metadata.receivers.sapling, isTrue);
      expect(metadata.receivers.transparent, isTrue);
      expect(metadata.expiryHeight, isNull);
    });

    test('parses Revision 2 expiry metadata', () {
      final metadata = ZcashAddressMetadata.fromJson({
        'network': 'mainnet',
        'receiver_type': 'unified',
        'pool': 'mixed',
        'receivers': {'orchard': true, 'sapling': true, 'transparent': false},
        'expiry_height': 3600000,
        'expiry_time': 1900000000,
      });

      expect(metadata.expiryHeight, 3600000);
      expect(metadata.expiryTime, 1900000000);
      expect(metadata.toJson()['expiry_height'], 3600000);
    });

    test('rejects metadata without receiver object', () {
      expect(
        () => ZcashAddressMetadata.fromJson({
          'network': 'mainnet',
          'receiver_type': 'p2pkh',
          'pool': 'transparent',
        }),
        throwsFormatException,
      );
    });
  });
}
