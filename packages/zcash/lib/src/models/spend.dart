class ZcashModelException implements Exception {
  final String message;

  const ZcashModelException(this.message);

  @override
  String toString() => 'ZcashModelException: $message';
}

const int zatoshisPerZec = 100000000;
