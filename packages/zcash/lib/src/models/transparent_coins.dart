/// Whether a transparent coin can be moved, as the wallet database finds it.
enum ZcashTransparentCoinStatus {
  spendable,

  /// A coinbase output with less than a hundred confirmations.
  immature,

  /// Worth no more than the fee for spending it.
  uneconomic,

  /// Spent by a transaction that is not mined, and still can be.
  held,
}

/// An output to a transparent address of the wallet that no mined transaction
/// spends.
class ZcashTransparentCoin {
  const ZcashTransparentCoin({
    required this.address,
    required this.txid,
    required this.outputIndex,
    required this.valueZatoshis,
    required this.height,
    required this.blockHash,
    required this.blockTime,
    required this.isCoinbase,
    required this.status,
  });

  /// One of the `outputs` of the wallet database's `view`.
  factory ZcashTransparentCoin.fromWallet(Map<String, Object?> row) =>
      ZcashTransparentCoin(
        address: row['address'] as String,
        txid: row['txid'] as String,
        outputIndex: row['output_index'] as int,
        valueZatoshis: row['value'] as int,
        height: row['height'] as int,
        blockHash: row['block_hash'] as String,
        blockTime: row['block_time'] as int,
        isCoinbase: row['is_coinbase'] as bool,
        status: ZcashTransparentCoinStatus.values.byName(
          row['status'] as String,
        ),
      );

  final String address;

  /// In the byte order in which nodes and explorers write it.
  final String txid;
  final int outputIndex;
  final int valueZatoshis;

  /// Of the block that holds the transaction.
  final int height;

  /// In the byte order of the protocol.
  final String blockHash;

  /// Unix seconds.
  final int blockTime;
  final bool isCoinbase;
  final ZcashTransparentCoinStatus status;

  String get outpoint => '$txid:$outputIndex';
}
