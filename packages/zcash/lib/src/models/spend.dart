class ZcashModelException implements Exception {
  final String message;

  const ZcashModelException(this.message);

  @override
  String toString() => 'ZcashModelException: $message';
}

enum PrivacyPolicy {
  fullPrivacy('FullPrivacy'),
  allowRevealedAmounts('AllowRevealedAmounts'),
  allowRevealedRecipients('AllowRevealedRecipients'),
  allowRevealedSenders('AllowRevealedSenders'),
  allowRevealedAmountsAndRecipients('AllowRevealedAmountsAndRecipients'),
  allowRevealedAmountsAndSenders('AllowRevealedAmountsAndSenders'),
  allowRevealedSendersAndRecipients('AllowRevealedSendersAndRecipients'),
  allowFullyTransparent('AllowFullyTransparent'),
  allowLinkingAccountAddresses('AllowLinkingAccountAddresses');

  final String rpcValue;

  const PrivacyPolicy(this.rpcValue);

  static PrivacyPolicy fromRpcValue(String value) {
    for (final policy in PrivacyPolicy.values) {
      if (policy.rpcValue == value) return policy;
    }
    throw ZcashModelException('Unknown privacy policy: $value');
  }
}

String zatoshisToZecString(int zatoshis) {
  if (zatoshis < 0) {
    throw ZcashModelException('ZEC amount cannot be negative: $zatoshis');
  }
  final whole = zatoshis ~/ zatoshisPerZec;
  final fractional = zatoshis
      .remainder(zatoshisPerZec)
      .toString()
      .padLeft(8, '0');
  return '$whole.$fractional';
}

String zatoshisToZecJsonValue(int zatoshis) => zatoshisToZecString(zatoshis);

int zecJsonValueToZatoshis(Object? value, {String field = 'amount'}) {
  if (value is int) return value * zatoshisPerZec;
  if (value is num) return _parseZecDecimal(value.toString(), field: field);
  if (value is String) return _parseZecDecimal(value, field: field);
  throw ZcashModelException(
    'Expected $field to be a ZEC number/string, got ${value.runtimeType}',
  );
}

const int zatoshisPerZec = 100000000;

int _parseZecDecimal(String value, {required String field}) {
  final match = RegExp(r'^(\d+)(?:\.(\d{1,8}))?$').firstMatch(value);
  if (match == null) {
    throw ZcashModelException('Invalid $field ZEC decimal: $value');
  }
  final whole = int.parse(match.group(1)!);
  final fractional = (match.group(2) ?? '').padRight(8, '0');
  return whole * zatoshisPerZec + int.parse(fractional);
}
