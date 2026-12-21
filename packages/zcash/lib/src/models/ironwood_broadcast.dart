import 'ironwood_send.dart';
import 'ironwood_pending_send.dart';
import 'scan.dart';
import 'transaction.dart';

enum IronwoodBroadcastRefusal { expired, rejected, undetermined, txidMismatch }

class IronwoodBroadcastException implements Exception {
  IronwoodBroadcastException(this.refusal, this.message, {this.cause});

  final IronwoodBroadcastRefusal refusal;
  final String message;

  final Object? cause;

  bool get notesRemainCommitted =>
      refusal != IronwoodBroadcastRefusal.rejected &&
      refusal != IronwoodBroadcastRefusal.expired;

  @override
  String toString() => 'IronwoodBroadcastException: $message';
}

class IronwoodBroadcastReceipt {
  const IronwoodBroadcastReceipt({
    required this.plan,
    required this.txid,
    required this.expiryHeight,
    this.broadcastAtHeight,
  });

  final IronwoodSendPlan plan;

  final String txid;

  String get scanTxId => reverseTxidByteOrder(txid);

  final int expiryHeight;

  final int? broadcastAtHeight;

  Set<String> get committedNullifiers => plan.spentNullifiers;

  bool hasExpiredAt(int chainHeight) => chainHeight >= expiryHeight;

  ZcashObservedSpend? confirmationIn(ZcashScanResult scan) {
    for (final spend in scan.spends) {
      if (spend.pool == 'ironwood' &&
          spend.tx.toLowerCase() == scanTxId.toLowerCase() &&
          committedNullifiers.contains(spend.nullifier)) {
        return spend;
      }
    }
    return null;
  }

  bool isConfirmedBy(ZcashScanResult scan) => confirmationIn(scan) != null;
}

class IronwoodPaymentBroadcastReceipt {
  const IronwoodPaymentBroadcastReceipt({
    required this.plan,
    required this.txid,
    required this.expiryHeight,
    this.broadcastAtHeight,
  });

  final IronwoodPaymentPlan plan;
  final String txid;
  final int expiryHeight;
  final int? broadcastAtHeight;

  String get scanTxId => reverseTxidByteOrder(txid);
  Set<String> get committedNullifiers => plan.spentNullifiers;
  bool hasExpiredAt(int chainHeight) => chainHeight >= expiryHeight;

  ZcashObservedSpend? confirmationIn(ZcashScanResult scan) {
    for (final spend in scan.spends) {
      if (spend.pool == 'ironwood' &&
          spend.tx.toLowerCase() == scanTxId.toLowerCase() &&
          committedNullifiers.contains(spend.nullifier)) {
        return spend;
      }
    }
    return null;
  }

  bool isConfirmedBy(ZcashScanResult scan) => confirmationIn(scan) != null;
}

Future<IronwoodBroadcastReceipt> broadcastIronwoodSend({
  required IronwoodPreparedSend send,
  required Future<String> Function(String transactionHex) submit,
  int? chainHeight,
  IronwoodPendingSendState? pendingSends,
  bool Function(Object error)? isRejection,
}) async {
  pendingSends?.requireBroadcastable(send, chainHeight: chainHeight);
  await _submitIronwoodArtifact(
    txid: send.txid,
    transactionHex: send.transactionHex,
    expiryHeight: send.expiryHeight,
    submit: submit,
    chainHeight: chainHeight,
    pendingSends: pendingSends,
    isRejection: isRejection,
  );

  return IronwoodBroadcastReceipt(
    plan: send.plan,
    txid: send.txid,
    expiryHeight: send.expiryHeight,
    broadcastAtHeight: chainHeight,
  );
}

Future<IronwoodPaymentBroadcastReceipt> broadcastIronwoodPayment({
  required IronwoodPreparedPayment payment,
  required Future<String> Function(String transactionHex) submit,
  int? chainHeight,
  IronwoodPendingSendState? pendingSends,
  bool Function(Object error)? isRejection,
}) async {
  pendingSends?.requireBroadcastablePayment(payment, chainHeight: chainHeight);
  await _submitIronwoodArtifact(
    txid: payment.txid,
    transactionHex: payment.transactionHex,
    expiryHeight: payment.expiryHeight,
    submit: submit,
    chainHeight: chainHeight,
    pendingSends: pendingSends,
    isRejection: isRejection,
  );

  return IronwoodPaymentBroadcastReceipt(
    plan: payment.plan,
    txid: payment.txid,
    expiryHeight: payment.expiryHeight,
    broadcastAtHeight: chainHeight,
  );
}

Future<void> _submitIronwoodArtifact({
  required String txid,
  required String transactionHex,
  required int expiryHeight,
  required Future<String> Function(String transactionHex) submit,
  required int? chainHeight,
  required IronwoodPendingSendState? pendingSends,
  required bool Function(Object error)? isRejection,
}) async {
  if (chainHeight != null && chainHeight >= expiryHeight) {
    throw IronwoodBroadcastException(
      IronwoodBroadcastRefusal.expired,
      'this payment can last be mined in a block at height '
      '$expiryHeight and the chain is already at $chainHeight, so the '
      'next block is past it and no block that could contain it will ever be '
      'produced. '
      'Plan it again against the current tip; its notes are free',
    );
  }
  pendingSends?.markSubmitting(txid);

  final String acknowledged;
  try {
    acknowledged = await submit(transactionHex);
  } catch (error) {
    if (isRejection != null && isRejection(error)) {
      pendingSends?.releaseRejected(txid);
      throw IronwoodBroadcastException(
        IronwoodBroadcastRefusal.rejected,
        'the node rejected this payment. It reached no mempool, so its '
        'notes may be selected again',
        cause: error,
      );
    }
    pendingSends?.markIndeterminate(txid);
    throw IronwoodBroadcastException(
      IronwoodBroadcastRefusal.undetermined,
      'the payment may or may not have been broadcast. Keep its notes '
      'committed until a scan sees them spent or the chain passes height '
      '$expiryHeight — re-selecting them now risks publishing a second '
      'transaction over the same nullifiers',
      cause: error,
    );
  }

  if (acknowledged.isNotEmpty &&
      acknowledged.toLowerCase() != txid.toLowerCase()) {
    pendingSends?.markIndeterminate(txid);
    throw IronwoodBroadcastException(
      IronwoodBroadcastRefusal.txidMismatch,
      'the node acknowledged a different transaction id. A transaction id is '
      'a hash of its bytes, so the node parsed something other than what was '
      'built here, and this receipt would name the wrong transaction. Treat '
      'the notes as committed',
      cause: acknowledged,
    );
  }
  pendingSends?.markAcknowledged(txid);
}
