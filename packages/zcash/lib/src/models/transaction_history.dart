import 'note_store.dart';
import 'scan.dart';
import 'spend.dart';
import 'transaction.dart';

class ZcashHistoryEntry {
  const ZcashHistoryEntry({
    required this.protocolTxid,
    required this.height,
    required this.receivedZatoshis,
    required this.spentZatoshis,
    required this.pools,
    required this.unvaluedSpends,
    this.blockHash,
    this.timestamp,
    this.feeZatoshis,
    this.zip318Kind,
    this.poolCrossingValue,
    this.ironwoodReceived,
  });

  final String protocolTxid;

  String get txid => reverseTxidByteOrder(protocolTxid);

  final int height;
  final int receivedZatoshis;
  final int spentZatoshis;

  final Set<String> pools;

  final int unvaluedSpends;

  final String? blockHash;

  final int? timestamp;

  final int? feeZatoshis;

  /// The upstream classification code. Zero means insufficient evidence.
  final int? zip318Kind;
  final int? poolCrossingValue;
  final int? ironwoodReceived;

  int get netZatoshis => receivedZatoshis - spentZatoshis;

  bool get isOutgoing => spentZatoshis > 0 || unvaluedSpends > 0;
}

/// The wallet's transaction history, newest first.
class ZcashTransactionHistory {
  ZcashTransactionHistory._(this.entries);

  /// Mined, account-scoped rows in WalletDb page order.
  factory ZcashTransactionHistory.fromWallet(
    Iterable<Map<String, Object?>> rows,
  ) => ZcashTransactionHistory._(
    List.unmodifiable([
      for (final row in rows)
        ZcashHistoryEntry(
          protocolTxid: row['tx'] as String,
          height: row['height'] as int,
          receivedZatoshis: row['received'] as int,
          spentZatoshis: row['spent'] as int,
          pools: Set.unmodifiable((row['pools'] as List).cast<String>()),
          unvaluedSpends: 0,
          blockHash: row['block_hash'] as String,
          timestamp: row['time'] as int,
          feeZatoshis: row['fee'] as int?,
          zip318Kind: row['zip318_kind'] as int,
          poolCrossingValue: row['pool_crossing_value'] as int?,
          ironwoodReceived: row['ironwood_received'] as int,
        ),
    ]),
  );

  factory ZcashTransactionHistory.fromStores({
    SaplingNoteStore? sapling,
    OrchardNoteStore? orchard,
    IronwoodNoteStore? ironwood,
  }) {
    final notes = <ZcashScannedNote>[
      ...?sapling?.notes,
      ...?orchard?.notes,
      ...?ironwood?.notes,
    ];
    final spends = <ZcashObservedSpend>[
      ...?sapling?.spends,
      ...?orchard?.spends,
      ...?ironwood?.spends,
    ];

    // Pools' nullifiers are indistinguishable bytes, so join on the pool too.
    final byNullifier = <(String, String), ZcashScannedNote>{
      for (final note in notes)
        if (note.nullifier != null) (note.pool, note.nullifier!): note,
    };

    final builders = <String, _EntryBuilder>{};
    _EntryBuilder entry(String tx, int height) =>
        builders.putIfAbsent(tx, () => _EntryBuilder(tx, height));

    for (final note in notes) {
      entry(note.tx, note.height)
        ..received += note.value
        ..pools.add(note.pool)
        ..recordCanonicalBlock(height: note.height, blockHash: note.blockHash);
    }
    for (final spend in spends) {
      final consumed = byNullifier[(spend.pool, spend.nullifier)];
      final builder = entry(spend.tx, spend.height)..pools.add(spend.pool);
      builder.recordCanonicalBlock(
        height: spend.height,
        blockHash: spend.blockHash,
      );
      if (consumed == null) {
        builder.unvalued += 1;
      } else {
        builder.spent += consumed.value;
      }
    }
    final entries = [for (final b in builders.values) b.build()]
      ..sort((a, b) {
        final byHeight = b.height.compareTo(a.height);
        return byHeight != 0
            ? byHeight
            : a.protocolTxid.compareTo(b.protocolTxid);
      });
    return ZcashTransactionHistory._(List.unmodifiable(entries));
  }

  final List<ZcashHistoryEntry> entries;
}

class _EntryBuilder {
  _EntryBuilder(this.tx, this.height);

  final String tx;
  final int height;
  var received = 0;
  var spent = 0;
  var unvalued = 0;
  final pools = <String>{};
  String? blockHash;

  void recordCanonicalBlock({required int height, required String? blockHash}) {
    if (height != this.height) {
      throw ZcashModelException(
        'one transaction was recorded at two different block heights',
      );
    }
    final existing = this.blockHash;
    if (blockHash != null && existing != null && blockHash != existing) {
      throw ZcashModelException(
        'one transaction was recorded under two different canonical blocks',
      );
    }
    this.blockHash ??= blockHash;
  }

  ZcashHistoryEntry build() => ZcashHistoryEntry(
    protocolTxid: tx,
    height: height,
    receivedZatoshis: received,
    spentZatoshis: spent,
    pools: Set.unmodifiable(pools),
    unvaluedSpends: unvalued,
    blockHash: blockHash,
  );
}
