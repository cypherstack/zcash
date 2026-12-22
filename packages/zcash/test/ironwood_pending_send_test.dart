import 'dart:convert';

import 'package:test/test.dart';
import 'package:zcash/zcash.dart';

const _txid =
    '00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff';
final _nullifier = 'a1' * 32;

IronwoodPendingPaymentOutput _output({
  String recipient = 'zregtestExactSaplingReceiver',
  IronwoodDestinationPool pool = IronwoodDestinationPool.sapling,
  int amount = 50000,
  String? memoHex,
}) => IronwoodPendingPaymentOutput(
  encodedRecipient: recipient,
  receiverAddress: recipient,
  actualDestinationPool: pool,
  amountZatoshis: amount,
  memoHex: memoHex,
);

/// One payment reserved the way the wallet reserves it: WalletDb keeps the
/// signed bytes, and the record names the notes and what is paid.
IronwoodPendingSendState _reserved({
  List<IronwoodPendingPaymentOutput>? outputs,
}) => IronwoodPendingSendState()
  ..reserveWalletPayment(
    txid: _txid,
    nullifiers: {_nullifier},
    outputs: outputs ?? [_output()],
    source: ShieldedPendingSourcePool.ironwood,
    fee: 10000,
    expiry: 340,
    created: 299,
  );

/// The same payment as a record that carries its transaction, as a store
/// written before WalletDb kept the bytes does.
IronwoodPendingSendState _withTransaction() {
  final json = (jsonDecode(jsonEncode(_reserved().toJson())) as Map)
      .cast<String, Object?>();
  final record =
      ((json['records']! as List).single as Map).cast<String, Object?>()
        ..remove('wallet_db')
        ..['transaction'] = 'ff' * 20;
  return IronwoodPendingSendState.fromJson({
    ...json,
    'records': [record],
  });
}

IronwoodPendingSendState _restart(IronwoodPendingSendState state) =>
    IronwoodPendingSendState.fromJson(
      (jsonDecode(jsonEncode(state.toJson())) as Map).cast<String, Object?>(),
    );

ZcashScanResult _minedAt305() => ZcashScanResult(
  scannedBlocks: 1,
  discoveredNotes: 0,
  totalValue: 0,
  notes: const [],
  spends: [
    ZcashObservedSpend(
      height: 305,
      tx: reverseTxidByteOrder(_txid),
      pool: 'ironwood',
      nullifier: _nullifier,
      index: 0,
    ),
  ],
);

void main() {
  test('a WalletDb payment is reserved without a second wire copy', () {
    final record = _reserved().records.single.toJson();
    expect(record.containsKey('transaction'), isFalse);
    expect(record['wallet_db'], isTrue);
    final restored = IronwoodPendingSendRecord.fromJson(record);
    expect(restored.toJson(), record);
    expect(restored.transactionHex, isNull);
    expect(restored.selectedNullifiers, {_nullifier});
    expect(
      () =>
          IronwoodPendingSendRecord.fromJson({...record, 'transaction': '01'}),
      throwsA(isA<IronwoodPendingSendException>()),
    );
    expect(
      () => IronwoodPendingSendRecord.fromJson({...record, 'wallet_db': false}),
      throwsA(isA<IronwoodPendingSendException>()),
    );
  });

  test(
    'multi-payment restart preserves ordered repeated recipients and memos',
    () {
      final restored = _restart(
        _reserved(
          outputs: [
            _output(amount: 20000, memoHex: '01'),
            _output(amount: 30000, memoHex: '0203'),
          ],
        ),
      );
      final record = restored.records.single;
      expect(record.paymentOutputs, hasLength(2));
      expect(
        record.paymentOutputs.map((output) => output.encodedRecipient),
        everyElement('zregtestExactSaplingReceiver'),
      );
      expect(record.paymentOutputs.map((output) => output.amountZatoshis), [
        20000,
        30000,
      ]);
      expect(record.paymentOutputs.map((output) => output.memoHex), [
        '01',
        '0203',
      ]);
      expect(record.amountZatoshis, 50000);
      expect(restored.reservedNullifiersAt(300), {_nullifier});
      expect(
        restored.requireBroadcastableRecord(record, chainHeight: 300),
        same(record),
      );
    },
  );

  test('v3 rejects top-level recipient or pool tampering', () {
    final pending = _reserved();
    for (final tamper in <void Function(Map<String, Object?>)>[
      (record) => record['recipient'] = 'zregtestTamperedRecipient',
      (record) => record['actual_destination_pool'] = 'transparent',
    ]) {
      final json = (jsonDecode(jsonEncode(pending.toJson())) as Map)
          .cast<String, Object?>();
      final record = (json['records']! as List).single as Map<String, dynamic>;
      tamper(record.cast<String, Object?>());
      expect(
        () => IronwoodPendingSendState.fromJson(json),
        throwsA(
          isA<IronwoodPendingSendException>().having(
            (error) => error.refusal,
            'refusal',
            IronwoodPendingSendRefusal.malformed,
          ),
        ),
      );
    }
  });

  test('v2 restoration alone synthesizes its legacy singleton output', () {
    final json = (jsonDecode(jsonEncode(_withTransaction().toJson())) as Map)
        .cast<String, Object?>();
    final record = (json['records']! as List).single as Map<String, dynamic>;
    record['pending_send_version'] = 2;
    record.remove('payment_outputs');

    final restored = IronwoodPendingSendState.fromJson(json).records.single;
    expect(restored.paymentOutputs, hasLength(1));
    expect(restored.paymentOutputs.single.encodedRecipient, restored.recipient);
    expect(restored.paymentOutputs.single.receiverAddress, restored.recipient);
    expect(restored.paymentOutputs.single.memoHex, isNull);
  });

  test('restart treats an interrupted submission as indeterminate', () {
    final pending = _reserved()..markSubmitting(_txid);
    final restored = _restart(pending)..recoverInterruptedSubmissions();

    expect(
      restored.records.single.broadcastState,
      IronwoodPendingBroadcastState.indeterminate,
    );
    expect(restored.reservedNullifiersAt(300), {_nullifier});
  });

  for (final destination in const [
    IronwoodDestinationPool.transparent,
    IronwoodDestinationPool.sapling,
    IronwoodDestinationPool.ironwood,
  ]) {
    test(
      '${destination.name} payment remains exact and reserved across restart',
      () {
        final restored = _restart(
          _reserved(
            outputs: [_output(recipient: 'exactReceiver', pool: destination)],
          ),
        );
        final record = restored.records.single;
        expect(record.actualDestinationPool, destination);
        expect(record.recipient, 'exactReceiver');
        expect(record.sourcePool, ShieldedPendingSourcePool.ironwood);
        expect(record.selectedNullifiers, {_nullifier});
        expect(record.amountZatoshis, 50000);
        expect(record.feeZatoshis, 10000);
        expect(record.expiryHeight, 340);
        expect(record.createdHeight, 299);
        expect(record.broadcastState, IronwoodPendingBroadcastState.prepared);
        expect(restored.toString(), isNot(contains('exactReceiver')));
        expect(restored.reservedNullifiersAt(300), {_nullifier});
      },
    );
  }

  test('a payment that spends a reserved note is refused', () {
    final pending = _reserved();
    for (final (txid, refusal) in [
      (_txid, IronwoodPendingSendRefusal.duplicateTransaction),
      ('11' * 32, IronwoodPendingSendRefusal.notesAlreadyReserved),
    ]) {
      expect(
        () => pending.reserveWalletPayment(
          txid: txid,
          nullifiers: {_nullifier},
          outputs: [_output()],
          source: ShieldedPendingSourcePool.ironwood,
          fee: 10000,
          expiry: 340,
          created: 300,
        ),
        throwsA(
          isA<IronwoodPendingSendException>().having(
            (error) => error.refusal,
            'refusal',
            refusal,
          ),
        ),
      );
    }
    expect(pending.records, hasLength(1));
  });

  test('a rejected payment releases its exact reservation', () {
    final pending = _reserved()
      ..markSubmitting(_txid)
      ..releaseRejected(_txid);

    expect(pending.records, isEmpty);
    expect(pending.reservedNullifiersAt(300), isEmpty);
  });

  test('an indeterminate submission remains reserved across restart', () {
    final pending = _reserved()
      ..markSubmitting(_txid)
      ..markIndeterminate(_txid);

    final restored = _restart(pending);
    expect(
      restored.records.single.broadcastState,
      IronwoodPendingBroadcastState.indeterminate,
    );
    expect(restored.reservedNullifiersAt(300), {_nullifier});
  });

  test('expiry releases the notes and refuses the old transaction', () {
    final pending = _reserved();

    expect(pending.reservedNullifiersAt(339), {_nullifier});
    expect(pending.reservedNullifiersAt(340), isEmpty);
    final recovered = IronwoodPendingSendRecord.fromJson(
      (jsonDecode(jsonEncode(pending.records.single.toJson())) as Map)
          .cast<String, Object?>(),
    );
    expect(
      () => pending.requireBroadcastableRecord(
        recovered,
        chainHeight: recovered.expiryHeight,
      ),
      throwsA(
        isA<IronwoodPendingSendException>()
            .having(
              (error) => error.refusal,
              'refusal',
              IronwoodPendingSendRefusal.expiredRequiresRebuild,
            )
            .having(
              (error) => error.message,
              'message',
              contains('build a new transaction'),
            ),
      ),
    );
  });

  test('a matching mined spend confirms the durable pending send', () {
    final pending = _reserved()
      ..markSubmitting(_txid)
      ..markAcknowledged(_txid);

    pending.reconcileWithScan(
      scan: _minedAt305(),
      canonicalBlockHashAt: (height) => height == 305 ? 'bb' * 32 : null,
      scannedBlockHashAt: (height) => height == 305 ? 'bb' * 32 : null,
    );

    final confirmed = pending.records.single;
    expect(
      confirmed.broadcastState,
      IronwoodPendingBroadcastState.acknowledged,
    );
    expect(confirmed.confirmedHeight, 305);
    expect(confirmed.confirmedBlockHash, 'bb' * 32);
    expect(_restart(pending).records.single.isConfirmed, isTrue);
  });

  test('a reorg of the confirming block returns the send to pending', () {
    final pending = _reserved()
      ..markSubmitting(_txid)
      ..markAcknowledged(_txid)
      ..reconcileWithScan(
        scan: _minedAt305(),
        canonicalBlockHashAt: (_) => 'bb' * 32,
        scannedBlockHashAt: (_) => 'bb' * 32,
      );
    expect(pending.records.single.isConfirmed, isTrue);

    pending.reconcileWithScan(
      scan: _minedAt305(),
      canonicalBlockHashAt: (height) => height == 305 ? 'cc' * 32 : null,
      scannedBlockHashAt: (height) => height == 305 ? 'bb' * 32 : null,
    );

    final reorged = pending.records.single;
    expect(reorged.isConfirmed, isFalse);
    expect(reorged.broadcastState, IronwoodPendingBroadcastState.acknowledged);
    expect(pending.reservedNullifiersAt(306), {_nullifier});
  });

  test('a send mined too deep to be reorganised drops its transaction', () {
    final pending = _withTransaction()
      ..markSubmitting(_txid)
      ..markAcknowledged(_txid);
    // Not mined: it keeps its transaction at any height.
    expect(pending.dropSettledTransactions(chainHeight: 9999), isFalse);

    pending.reconcileWithScan(
      scan: _minedAt305(),
      canonicalBlockHashAt: (_) => 'bb' * 32,
      scannedBlockHashAt: (_) => 'bb' * 32,
    );
    expect(pending.dropSettledTransactions(chainHeight: 404), isFalse);
    expect(pending.records.single.transactionHex, 'ff' * 20);
    expect(
      () => pending.dropSettledTransactions(chainHeight: 404, confirmations: 6),
      throwsArgumentError,
    );

    expect(pending.dropSettledTransactions(chainHeight: 405), isTrue);
    expect(pending.dropSettledTransactions(chainHeight: 406), isFalse);
    final settled = _restart(pending).records.single;
    expect(settled.transactionHex, isEmpty);
    expect(settled.settledHeight, 305);
    expect(settled.confirmedHeight, 305);
    expect(settled.amountZatoshis, pending.records.single.amountZatoshis);
    expect(settled.feeZatoshis, 10000);
    expect(settled.paymentOutputs, hasLength(1));

    // Its confirmation is final: a different block at its height changes
    // nothing.
    pending.reconcileWithScan(
      scan: _minedAt305(),
      canonicalBlockHashAt: (_) => 'cc' * 32,
      scannedBlockHashAt: (_) => 'bb' * 32,
    );
    expect(pending.records.single.confirmedHeight, 305);

    // A record is without its transaction exactly when it is settled.
    final record = Map<String, Object?>.of(
      (pending.toJson()['records']! as List).single as Map<String, Object?>,
    );
    expect(
      () => IronwoodPendingSendRecord.fromJson(
        Map.of(record)..remove('settled_height'),
      ),
      throwsA(isA<IronwoodPendingSendException>()),
    );
    expect(
      () => IronwoodPendingSendRecord.fromJson({
        ...record,
        'transaction': 'ff' * 20,
      }),
      throwsA(isA<IronwoodPendingSendException>()),
    );
  });

  test('a wallet that finds its sends in its history settles them by '
      'height', () {
    final pending = _withTransaction()
      ..markSubmitting(_txid)
      ..markAcknowledged(_txid);
    int? minedAt(String txid) => txid == _txid ? 305 : null;

    expect(
      pending.dropSettledTransactions(
        chainHeight: 9999,
        minedHeightOf: (_) => null,
      ),
      isFalse,
    );
    expect(
      pending.dropSettledTransactions(chainHeight: 404, minedHeightOf: minedAt),
      isFalse,
    );
    expect(
      pending.dropSettledTransactions(chainHeight: 405, minedHeightOf: minedAt),
      isTrue,
    );
    final settled = _restart(pending).records.single;
    expect(settled.transactionHex, isEmpty);
    expect(settled.settledHeight, 305);
    expect(settled.isConfirmed, isFalse);
    expect(settled.feeZatoshis, 10000);
  });
}
