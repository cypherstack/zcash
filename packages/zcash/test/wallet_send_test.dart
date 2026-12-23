import 'package:test/test.dart';
import 'package:zcash/zcash.dart';

void main() {
  final reply = <String, Object?>{
    'sends': [
      {
        'txid': '11' * 32,
        'accepted': false,
        'fee': 10000,
        'expiry': 141,
        'created': 100,
        'source': 'ironwood',
        'nullifiers': ['22' * 32],
        'outpoints': <Object?>[],
        'payments': [
          {
            'address': 'ua',
            'pool': 'ironwood',
            'amount': 7,
            'memo': '616263',
            'own': false,
          },
          {
            'address': 't',
            'pool': 'transparent',
            'amount': 5,
            'memo': null,
            'own': true,
          },
        ],
      },
      {
        'txid': '33' * 32,
        'accepted': true,
        'fee': 15000,
        'expiry': 150,
        'created': 109,
        'source': 'sapling',
        'nullifiers': ['44' * 32, '55' * 32],
        'outpoints': <Object?>[],
        'payments': [
          {
            'address': null,
            'pool': 'ironwood',
            'amount': 9,
            'memo': null,
            'own': true,
          },
        ],
      },
      {
        'txid': '66' * 32,
        'accepted': true,
        'fee': 15000,
        'expiry': 151,
        'created': 110,
        'source': 'transparent',
        'nullifiers': <Object?>[],
        'outpoints': ['${'77' * 32}:1'],
        'payments': [
          {
            'address': null,
            'pool': 'ironwood',
            'amount': 11,
            'memo': null,
            'own': true,
          },
        ],
      },
    ],
  };

  test('the sends of the wallet database are read as they are', () {
    final [payment, move, coins] = ZcashWalletSend.listFromJson(reply);
    expect(payment.txid, '11' * 32);
    expect(payment.accepted, isFalse);
    expect(payment.source, ZcashSendSource.ironwood);
    expect(payment.nullifiers, {'22' * 32});
    expect(payment.outpoints, isEmpty);
    expect([for (final paid in payment.payments) paid.own], [false, true]);
    expect(payment.amountZatoshis, 12);
    expect(payment.feeZatoshis, 10000);
    expect(payment.createdHeight, 100);
    expect(payment.payments.first.address, 'ua');
    expect(payment.payments.first.memoHex, '616263');
    expect(payment.payments.last.pool, ProposalOutputPool.transparent);
    expect(payment.payments.last.memoHex, isNull);
    expect(move.accepted, isTrue);
    expect(move.source, ZcashSendSource.sapling);
    expect(move.nullifiers, hasLength(2));
    expect(move.payments.single.address, isNull);
    expect(coins.source, ZcashSendSource.transparent);
    expect(coins.nullifiers, isEmpty);
    expect(coins.outpoints, {'${'77' * 32}:1'});
  });

  test('the block at the expiry height is the last that can hold a send', () {
    final send = ZcashWalletSend.listFromJson(reply).first;
    // The next block after a chain of 140 is 141.
    expect(send.isExpiredAt(140), isFalse);
    expect(send.isExpiredAt(141), isTrue);
  });

  test('a pool or a source this version does not know is refused', () {
    for (final change in [
      {'source': 'sprout'},
      {
        'payments': [
          {
            'address': null,
            'pool': 'sprout',
            'amount': 1,
            'memo': null,
            'own': true,
          },
        ],
      },
    ]) {
      final json = {...(reply['sends']! as List).first as Map, ...change};
      expect(
        () => ZcashWalletSend.fromJson(json.cast<String, Object?>()),
        throwsArgumentError,
      );
    }
  });

  test('its text shows no address, amount or transaction', () {
    final text = '${ZcashWalletSend.listFromJson(reply).first}';
    for (final secret in ['ua', '11' * 32, '22' * 32, '12']) {
      expect(text, isNot(contains(secret)));
    }
  });
}
