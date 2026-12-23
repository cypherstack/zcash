import 'proposal.dart';

/// The pool whose funds a [ZcashWalletSend] spends.
enum ZcashSendSource { transparent, sapling, ironwood }

/// What a [ZcashWalletSend] pays to one output.
class ZcashWalletPayment {
  const ZcashWalletPayment({
    required this.address,
    required this.pool,
    required this.amountZatoshis,
    this.memoHex,
    this.own = false,
  });

  factory ZcashWalletPayment.fromJson(Map<String, Object?> json) =>
      ZcashWalletPayment(
        address: json['address'] as String?,
        pool: ProposalOutputPool.values.byName(json['pool']! as String),
        amountZatoshis: json['amount']! as int,
        memoHex: json['memo'] as String?,
        own: json['own']! as bool,
      );

  /// The address the payment was made to, or null for the wallet's own
  /// internal address, which a move of its funds pays.
  final String? address;

  /// The pool the payment arrives in.
  final ProposalOutputPool pool;
  final int amountZatoshis;

  /// The memo without the zeros that pad it, or null when there is none.
  final String? memoHex;

  /// Whether it stays in the wallet: it goes to an address of the account,
  /// which may be one that the wallet never showed. This is known of a
  /// submitted payment only.
  final bool own;
}

/// A payment, or a move of transparent or Sapling funds to Ironwood, that the
/// wallet submitted, as `sends` of the wallet database tells it. The database
/// lists it from the moment it may have left the wallet, and keeps it once a
/// block holds it. One that a node refused at once is not listed.
class ZcashWalletSend {
  const ZcashWalletSend({
    required this.txid,
    required this.accepted,
    required this.source,
    required this.nullifiers,
    this.outpoints = const {},
    required this.payments,
    required this.feeZatoshis,
    required this.createdHeight,
    required this.expiryHeight,
  });

  factory ZcashWalletSend.fromJson(
    Map<String, Object?> json,
  ) => ZcashWalletSend(
    txid: json['txid']! as String,
    accepted: json['accepted']! as bool,
    source: ZcashSendSource.values.byName(json['source']! as String),
    nullifiers: Set.unmodifiable((json['nullifiers']! as List).cast<String>()),
    outpoints: Set.unmodifiable((json['outpoints']! as List).cast<String>()),
    payments: List.unmodifiable([
      for (final payment in json['payments']! as List)
        ZcashWalletPayment.fromJson((payment as Map).cast<String, Object?>()),
    ]),
    feeZatoshis: json['fee']! as int,
    createdHeight: json['created']! as int,
    expiryHeight: json['expiry']! as int,
  );

  /// The sends in the answer of the wallet database, oldest first.
  static List<ZcashWalletSend> listFromJson(Map<String, Object?> reply) => [
    for (final send in reply['sends']! as List)
      ZcashWalletSend.fromJson((send as Map).cast<String, Object?>()),
  ];

  final String txid;

  /// Whether a node took it. When false its outcome is unknown: it may or may
  /// not have reached one.
  final bool accepted;
  final ZcashSendSource source;

  /// The nullifiers of the notes it spends.
  final Set<String> nullifiers;

  /// The transparent coins it spends, as `txid:index`.
  final Set<String> outpoints;

  /// What it pays, without the change, in the order of the transaction's
  /// outputs, which is random within a pool.
  final List<ZcashWalletPayment> payments;
  final int feeZatoshis;

  /// The height of the chain it was made at.
  final int createdHeight;

  /// The height of the last block that can hold it.
  final int expiryHeight;

  int get amountZatoshis =>
      payments.fold(0, (sum, payment) => sum + payment.amountZatoshis);

  /// Whether no block after [chainHeight] can hold it.
  bool isExpiredAt(int chainHeight) => chainHeight >= expiryHeight;

  @override
  String toString() =>
      'ZcashWalletSend(accepted: $accepted, payments: ${payments.length})';
}
