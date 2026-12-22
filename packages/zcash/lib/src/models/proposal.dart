import 'dart:typed_data';

import 'address.dart';
import 'spend.dart';

const int maxMoneyZatoshis = 21000000 * zatoshisPerZec;

/// ZIP 302's memo limit.
const int maxMemoLengthBytes = 512;

enum ProposalOutputPool { transparent, sapling, ironwood, orchard }

enum ProposalRoutingRefusal {
  wrongNetwork,
  expired,
  expiryUnchecked,
  expiryConflict,
  noSupportedReceiver,
  transparentMemo,
  texRequiresTwoTransactions,
}

class ProposalRoutingException implements Exception {
  const ProposalRoutingException(this.refusal, this.message);

  final ProposalRoutingRefusal refusal;
  final String message;

  @override
  String toString() => 'ProposalRoutingException: $message';
}

/// A recipient after address validation and ZIP 316 receiver selection.
///
/// [encodedAddress] remains the exact string supplied by the user. It must not
/// be replaced with [receiverAddress] in payment history: a Unified Address can
/// contain several receivers. [actualOutputPool] is the pool written by the
/// transaction and is deliberately independent of the receiver kind; after
/// NU6.3 an Orchard receiver is used to create an Ironwood output (ZIP 229).
class ProposalOutput {
  ProposalOutput._({
    required this.encodedAddress,
    required this.receiverAddress,
    required this.selectedReceiver,
    required this.actualOutputPool,
    required this.amountZatoshis,
    required Uint8List? memo,
  }) : memo = memo == null ? null : Uint8List.fromList(memo);

  final String encodedAddress;
  final String receiverAddress;
  final ZcashAddressReceiverType selectedReceiver;
  final ProposalOutputPool actualOutputPool;
  final int amountZatoshis;
  final Uint8List? memo;
}

ProposalOutput resolveProposalOutput({
  required ProposalRecipient recipient,
  required ZcashAddressMetadata address,
  required ZcashAddressNetwork network,
  required int targetHeight,
  required int? transactionExpiryHeight,
  required int? currentUnixTime,
  ZcashUnifiedAddressReceiverInventory? unifiedReceivers,
}) {
  Never refuse(ProposalRoutingRefusal reason, String message) =>
      throw ProposalRoutingException(reason, message);

  if (address.network != network) {
    refuse(
      ProposalRoutingRefusal.wrongNetwork,
      'the recipient belongs to ${address.network.name}, not ${network.name}',
    );
  }
  final expiryHeight = address.expiryHeight;
  if (expiryHeight != null) {
    final chainHeight = targetHeight > 0 ? targetHeight - 1 : 0;
    if (chainHeight > expiryHeight) {
      refuse(
        ProposalRoutingRefusal.expired,
        'the recipient address expired at height $expiryHeight',
      );
    }
    final txExpiry = transactionExpiryHeight;
    if (txExpiry == null || txExpiry == 0 || txExpiry > expiryHeight) {
      refuse(
        ProposalRoutingRefusal.expiryConflict,
        'the transaction expiry must be nonzero and no later than recipient '
        'height $expiryHeight',
      );
    }
  }
  final expiryTime = address.expiryTime;
  if (expiryTime != null) {
    final now = currentUnixTime;
    if (now == null) {
      refuse(
        ProposalRoutingRefusal.expiryUnchecked,
        'the recipient has a time expiry but no current Unix time was supplied',
      );
    }
    if (now > expiryTime) {
      refuse(
        ProposalRoutingRefusal.expired,
        'the recipient address expired at Unix time $expiryTime',
      );
    }
  }

  var selected = address.receiverType;
  var receiverAddress = recipient.address;
  if (selected == ZcashAddressReceiverType.unified) {
    final inventory = unifiedReceivers;
    if (inventory == null) {
      refuse(
        ProposalRoutingRefusal.noSupportedReceiver,
        'Unified Address routing requires its receiver inventory',
      );
    }
    if (inventory.network != network) {
      refuse(
        ProposalRoutingRefusal.wrongNetwork,
        'the Unified Address receiver inventory belongs to another network',
      );
    }
    // The order of ZIP 316, as in the input selector of librustzcash.
    final receiver = [
      for (final kind in const [
        ZcashAddressReceiverType.orchard,
        ZcashAddressReceiverType.sapling,
        ZcashAddressReceiverType.p2pkh,
        ZcashAddressReceiverType.p2sh,
      ])
        ...inventory.receivers.where((receiver) => receiver.kind == kind),
    ].firstOrNull;
    if (receiver == null) {
      refuse(
        ProposalRoutingRefusal.noSupportedReceiver,
        'the Unified Address has no Ironwood, Sapling, or transparent receiver',
      );
    }
    selected = receiver.kind;
    receiverAddress = receiver.address ?? recipient.address;
  }
  final actualPool = switch (selected) {
    ZcashAddressReceiverType.orchard => ProposalOutputPool.ironwood,
    ZcashAddressReceiverType.sapling => ProposalOutputPool.sapling,
    ZcashAddressReceiverType.p2pkh ||
    ZcashAddressReceiverType.p2sh => ProposalOutputPool.transparent,
    ZcashAddressReceiverType.tex => refuse(
      ProposalRoutingRefusal.texRequiresTwoTransactions,
      'TEX requires the ZIP 320 two-transaction path, which is not implemented',
    ),
    _ => refuse(
      ProposalRoutingRefusal.noSupportedReceiver,
      'the recipient type ${selected.name} is not supported for sends',
    ),
  };

  if (actualPool == ProposalOutputPool.transparent && recipient.memo != null) {
    refuse(
      ProposalRoutingRefusal.transparentMemo,
      'a memo cannot be delivered to a transparent output',
    );
  }
  return ProposalOutput._(
    encodedAddress: recipient.address,
    receiverAddress: receiverAddress,
    selectedReceiver: selected,
    actualOutputPool: actualPool,
    amountZatoshis: recipient.amountZatoshis,
    memo: recipient.memo,
  );
}

class ProposalRecipient {
  final String address;

  final int amountZatoshis;

  final Uint8List? memo;

  ProposalRecipient({
    required this.address,
    required this.amountZatoshis,
    this.memo,
  }) {
    if (address.isEmpty) {
      throw const ZcashModelException('Recipient address cannot be empty');
    }
    if (amountZatoshis <= 0) {
      throw ZcashModelException(
        'Recipient amount must be positive zatoshis: $amountZatoshis',
      );
    }
    if (amountZatoshis > maxMoneyZatoshis) {
      throw ZcashModelException(
        'Recipient amount exceeds max money: $amountZatoshis',
      );
    }
    final length = memo?.length ?? 0;
    if (length > maxMemoLengthBytes) {
      throw ZcashModelException(
        'memo exceeds $maxMemoLengthBytes bytes: $length',
      );
    }
  }
}
