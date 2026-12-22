class CompactBlockScanRange {
  const CompactBlockScanRange({required this.start, required this.end})
    : assert(start <= end, 'start must be <= end');

  final int start;
  final int end;

  Map<String, Object?> toJson() => {'start': start, 'end': end};
}

class ZcashScanResult {
  const ZcashScanResult({
    required this.scannedBlocks,
    required this.discoveredNotes,
    required this.totalValue,
    required this.notes,
    this.spends = const [],
    this.scannedHeightRange,
    this.orderedBlocks,
    this.diagnostics = const [],
    this.orchardActions,
    this.saplingAnchor,
    this.orchardAnchor,
    this.ironwoodAnchor,
  });

  final int scannedBlocks;
  final int discoveredNotes;
  final int totalValue;
  final List<ZcashScannedNote> notes;

  final List<ZcashObservedSpend> spends;

  final CompactBlockScanRange? scannedHeightRange;

  final int? orderedBlocks;

  final List<ZcashScanBlockDiagnostic> diagnostics;

  final int? orchardActions;

  final String? saplingAnchor;

  final String? orchardAnchor;

  final String? ironwoodAnchor;
}

class ZcashObservedSpend {
  const ZcashObservedSpend({
    required this.height,
    required this.tx,
    required this.pool,
    required this.nullifier,
    required this.index,
    this.noteIndex,
    this.blockHash,
  });

  final int height;

  final String tx;

  final String pool;

  final String nullifier;

  final int index;

  final int? noteIndex;

  final String? blockHash;
}

class ZcashScanBlockDiagnostic {
  const ZcashScanBlockDiagnostic({
    required this.blockIndex,
    required this.height,
    required this.category,
    required this.notes,
    this.orchardActions,
    this.orchardCommitmentTreeSize,
  });

  final int blockIndex;
  final int height;
  final String category;
  final int notes;

  final int? orchardActions;

  final int? orchardCommitmentTreeSize;
}

class ZcashScannedNote {
  const ZcashScannedNote({
    required this.height,
    required this.tx,
    required this.output,
    required this.value,
    required this.pool,
    this.nullifier,
    this.commitmentPosition,
    this.isChange,
    this.witness,
    this.recipient,
    this.rseed,
    this.rcm,
    this.rho,
    this.noteVersion,
    this.blockHash,
  });

  final int height;
  final String tx;
  final int output;
  final int value;
  final String pool;

  final String? nullifier;

  final int? commitmentPosition;

  final bool? isChange;

  final String? witness;

  /// For Orchard-family notes, a UA with only the Orchard receiver
  /// (ZIP 229 adds no Ironwood address form).
  final String? recipient;

  /// `null` unless witness export was requested, or for pre-ZIP-212 notes.
  final String? rseed;

  /// The commitment randomness of a Sapling note from before ZIP 212, which
  /// rebuilds the note in place of an rseed.
  final String? rcm;

  final String? rho;

  /// `v2` for an Orchard note (ZIP 212), `v3` for Ironwood (ZIP 2005).
  final String? noteVersion;

  final String? blockHash;
}
