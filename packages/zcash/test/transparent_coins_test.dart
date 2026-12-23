import 'package:test/test.dart';
import 'package:zcash/zcash.dart';

void main() {
  Map<String, Object?> row(String status) => {
    'address': 't1Kwe5YWr1iKvgrYFpfMGmhUh6mKivWMjPb',
    'txid': 'ab' * 32,
    'output_index': 3,
    'value': 5001,
    'height': 3428143,
    'block_hash': 'cd' * 32,
    'block_time': 1800000000,
    'is_coinbase': true,
    'status': status,
  };

  test('a coin of the wallet database keeps each of its fields', () {
    final coin = ZcashTransparentCoin.fromWallet(row('immature'));
    expect(coin.address, 't1Kwe5YWr1iKvgrYFpfMGmhUh6mKivWMjPb');
    expect(coin.outpoint, '${'ab' * 32}:3');
    expect(coin.valueZatoshis, 5001);
    expect(coin.height, 3428143);
    expect(coin.blockHash, 'cd' * 32);
    expect(coin.blockTime, 1800000000);
    expect(coin.isCoinbase, isTrue);
    expect(coin.status, ZcashTransparentCoinStatus.immature);
  });

  test('every status of the wallet database is known, and no other', () {
    for (final status in ZcashTransparentCoinStatus.values) {
      expect(ZcashTransparentCoin.fromWallet(row(status.name)).status, status);
    }
    expect(
      () => ZcashTransparentCoin.fromWallet(row('unheard-of')),
      throwsArgumentError,
    );
  });
}
