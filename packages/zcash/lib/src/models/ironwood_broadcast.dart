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
