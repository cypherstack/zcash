class TransactionInfo {
  final String txid;
  final String hex;
  final int? height;
  final String? blockHash;
  final int? confirmations;
  final int? time;

  const TransactionInfo({
    required this.txid,
    required this.hex,
    this.height,
    this.blockHash,
    this.confirmations,
    this.time,
  });

  factory TransactionInfo.fromJson(Map<String, dynamic> json) =>
      TransactionInfo(
        txid: json['txid'] as String,
        hex: json['hex'] as String,
        height: json['height'] != null ? (json['height'] as num).toInt() : null,
        blockHash: json['blockhash'] as String?,
        confirmations: json['confirmations'] != null
            ? (json['confirmations'] as num).toInt()
            : null,
        time: json['time'] != null ? (json['time'] as num).toInt() : null,
      );

  bool get isMined => blockHash != null;

  @override
  String toString() =>
      'TransactionInfo(txid: $txid, height: $height, '
      'confirmations: $confirmations)';
}

/// [authDigest] is the ZIP 244 auth commitment (internal byte order), v5+.
class ZcashTransactionId {
  final String txid;
  final String? authDigest;

  const ZcashTransactionId({required this.txid, this.authDigest});

  factory ZcashTransactionId.fromJson(Map<String, dynamic> json) {
    final auth = json['auth_digest'];
    return ZcashTransactionId(
      txid: _require32ByteHex(json['txid'], 'txid'),
      authDigest: auth == null ? null : _require32ByteHex(auth, 'auth_digest'),
    );
  }

  Map<String, Object?> toJson() => {'txid': txid, 'auth_digest': authDigest};

  @override
  String toString() => 'ZcashTransactionId(txid: $txid)';
}

/// Swaps between display (RPC) and protocol (scan) txid byte order. Both are
/// 64 hex chars, so a missed swap never matches and never fails.
String reverseTxidByteOrder(String txid) {
  _require32ByteHex(txid, 'txid');
  final buffer = StringBuffer();
  for (var i = txid.length - 2; i >= 0; i -= 2) {
    buffer.write(txid.substring(i, i + 2));
  }
  return buffer.toString();
}

String _require32ByteHex(Object? value, String field) {
  if (value is! String || value.length != 64) {
    throw FormatException('Invalid 32-byte hex for "$field"');
  }
  for (final unit in value.codeUnits) {
    final isDigit = unit >= 0x30 && unit <= 0x39;
    final isLower = unit >= 0x61 && unit <= 0x66;
    final isUpper = unit >= 0x41 && unit <= 0x46;
    if (!isDigit && !isLower && !isUpper) {
      throw FormatException('Invalid 32-byte hex for "$field"');
    }
  }
  return value;
}
