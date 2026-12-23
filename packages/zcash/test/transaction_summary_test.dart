import 'package:test/test.dart';
import 'package:zcash/zcash.dart';

void main() {
  group('ZcashTransactionId', () {
    test('parses txid and v5 auth digest', () {
      final txid = 'a' * 64;
      final auth = 'b' * 64;
      final id = ZcashTransactionId.fromJson({
        'txid': txid,
        'auth_digest': auth,
      });
      expect(id.txid, txid);
      expect(id.authDigest, auth);
      expect(id.toJson()['auth_digest'], auth);
    });

    test('parses a null auth digest for pre-v5', () {
      final txid = 'c' * 64;
      final id = ZcashTransactionId.fromJson({
        'txid': txid,
        'auth_digest': null,
      });
      expect(id.txid, txid);
      expect(id.authDigest, isNull);
      expect(id.toJson()['auth_digest'], isNull);
    });

    test('rejects a malformed txid', () {
      expect(
        () => ZcashTransactionId.fromJson({'txid': 'not-hex'}),
        throwsA(isA<FormatException>()),
      );
    });

    test('rejects a malformed auth digest', () {
      expect(
        () => ZcashTransactionId.fromJson({
          'txid': 'd' * 64,
          'auth_digest': 'zz',
        }),
        throwsA(isA<FormatException>()),
      );
    });
  });
}
