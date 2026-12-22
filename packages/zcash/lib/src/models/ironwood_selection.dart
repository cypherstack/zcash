enum IronwoodSelectionRefusal {
  insufficientFunds,

  insufficientSpendableNotes,

  invalidAmount,

  invalidFee,

  tooManyNotes,
}

class IronwoodSelectionException implements Exception {
  IronwoodSelectionException(this.refusal, this.message);

  final IronwoodSelectionRefusal refusal;
  final String message;

  @override
  String toString() => 'IronwoodSelectionException: $message';
}

