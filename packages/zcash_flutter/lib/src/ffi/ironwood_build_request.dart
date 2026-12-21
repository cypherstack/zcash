import 'dart:convert';

import 'package:zcash/zcash.dart';

import 'transparent_build_request.dart';

const int ironwoodBuildRequestVersion = 1;

class IronwoodBuildOutput {
  /// `null` for an output to the internal address: see
  /// [IronwoodBuildOutput.internal].
  final String? address;

  /// `null` shields the remainder after the ZIP 317 fee.
  final int? valueZatoshis;

  final String? memoHex;

  /// For external outputs, `null` uses the account's external outgoing
  /// viewing key when spending shielded notes. A payment funded only by
  /// transparent coins defaults to no outgoing recovery.
  final String? outgoingViewingKeyHex;

  const IronwoodBuildOutput({
    required String this.address,
    this.valueZatoshis,
    this.memoHex,
    this.outgoingViewingKeyHex,
  });

  /// An output to the internal Ironwood address of the account the request's
  /// seed derives, encrypted to its internal outgoing viewing key: where a
  /// wallet moves its own funds. The request must carry the seed.
  const IronwoodBuildOutput.internal({this.valueZatoshis, this.memoHex})
    : address = null,
      outgoingViewingKeyHex = null;

  bool get isInternal => address == null;

  Map<String, Object?> toRequestJson() => {
    if (address == null) 'to_internal': true else 'address': address,
    if (valueZatoshis != null) 'value_zatoshis': valueZatoshis,
    if (memoHex != null) 'memo': memoHex,
    if (outgoingViewingKeyHex != null)
      'outgoing_viewing_key': outgoingViewingKeyHex,
  };
}

class IronwoodAnchorSource {
  final String? treeHex;

  final String? anchorHex;

  const IronwoodAnchorSource.tree(String this.treeHex) : anchorHex = null;

  const IronwoodAnchorSource.anchor(String this.anchorHex) : treeHex = null;

  Map<String, Object?> toRequestJson() => {
    if (treeHex != null) 'ironwood_tree': treeHex,
    if (anchorHex != null) 'ironwood_anchor': anchorHex,
  };
}

class IronwoodBuildSpendNote {
  final int valueZatoshis;

  final String recipientAddress;

  /// Null for a note from before ZIP 212, which has [rcmHex].
  final String? rseedHex;

  /// The commitment randomness of a note from before ZIP 212.
  final String? rcmHex;

  final String witnessHex;

  final String anchorHex;

  const IronwoodBuildSpendNote({
    required this.valueZatoshis,
    required this.recipientAddress,
    required String this.rseedHex,
    required this.witnessHex,
    required this.anchorHex,
  }) : rcmHex = null;

  const IronwoodBuildSpendNote.beforeZip212({
    required this.valueZatoshis,
    required this.recipientAddress,
    required String this.rcmHex,
    required this.witnessHex,
    required this.anchorHex,
  }) : rseedHex = null;

  factory IronwoodBuildSpendNote.fromScannedNote(
    ZcashScannedNote note, {
    required String anchorHex,
  }) {
    if (note.pool != 'sapling') {
      throw ArgumentError.value(
        note.pool,
        'note.pool',
        'this spend input must be a Sapling note',
      );
    }
    final recipient = note.recipient;
    final rseed = note.rseed;
    final rcm = note.rcm;
    final witness = note.witness;
    if (recipient == null ||
        (rseed == null && rcm == null) ||
        witness == null) {
      throw ArgumentError(
        'the scanned Sapling note is missing recipient, rseed, or witness; '
        'rescan with includeSaplingWitnesses enabled',
      );
    }
    if (rseed == null) {
      return IronwoodBuildSpendNote.beforeZip212(
        valueZatoshis: note.value,
        recipientAddress: recipient,
        rcmHex: rcm!,
        witnessHex: witness,
        anchorHex: anchorHex,
      );
    }
    return IronwoodBuildSpendNote(
      valueZatoshis: note.value,
      recipientAddress: recipient,
      rseedHex: rseed,
      witnessHex: witness,
      anchorHex: anchorHex,
    );
  }

  Map<String, Object?> toRequestJson() => {
    'value_zatoshis': valueZatoshis,
    'recipient': recipientAddress,
    if (rseedHex != null) 'rseed': rseedHex else 'rcm': rcmHex,
    'witness': witnessHex,
    'anchor': anchorHex,
  };
}

/// [noteVersion] is `'v3'`, the ZIP 2005 note plaintext.
class IronwoodBuildIronwoodSpendNote {
  final int valueZatoshis;

  final String recipientAddress;

  final String rseedHex;

  final String rhoHex;

  final String noteVersion;

  final String witnessHex;

  final String anchorHex;

  const IronwoodBuildIronwoodSpendNote({
    required this.valueZatoshis,
    required this.recipientAddress,
    required this.rseedHex,
    required this.rhoHex,
    required this.witnessHex,
    required this.anchorHex,
    this.noteVersion = 'v3',
  });

  factory IronwoodBuildIronwoodSpendNote.fromScannedNote(
    ZcashScannedNote note, {
    required String anchorHex,
  }) {
    if (note.pool != 'ironwood') {
      throw ArgumentError.value(
        note.pool,
        'note.pool',
        'this spend input must be an Ironwood note',
      );
    }
    final recipient = note.recipient;
    final rseed = note.rseed;
    final rho = note.rho;
    final witness = note.witness;
    if (recipient == null ||
        rseed == null ||
        rho == null ||
        witness == null ||
        note.noteVersion == null) {
      throw ArgumentError(
        'the scanned note is missing spend components (recipient, rseed, rho, '
        'note version, witness); rescan with includeOrchardWitnesses enabled. '
        'rho in particular is not recoverable from anything else the scanner '
        'exports',
      );
    }
    return IronwoodBuildIronwoodSpendNote(
      valueZatoshis: note.value,
      recipientAddress: recipient,
      rseedHex: rseed,
      rhoHex: rho,
      noteVersion: note.noteVersion!,
      witnessHex: witness,
      anchorHex: anchorHex,
    );
  }

  Map<String, Object?> toRequestJson() => {
    'value_zatoshis': valueZatoshis,
    'recipient': recipientAddress,
    'rseed': rseedHex,
    'rho': rhoHex,
    'note_version': noteVersion,
    'witness': witnessHex,
    'anchor': anchorHex,
  };
}

String encodeIronwoodBuildRequest({
  required String network,
  required int targetHeight,
  required IronwoodAnchorSource anchor,
  required Iterable<TransparentBuildInput> inputs,
  required IronwoodBuildOutput ironwoodOutput,
  Iterable<IronwoodBuildOutput> additionalIronwoodOutputs = const [],
  Iterable<TransparentBuildOutput> outputs = const [],
  Iterable<IronwoodBuildSpendNote> saplingSpends = const [],
  Iterable<IronwoodBuildIronwoodSpendNote> ironwoodSpends = const [],
  int? ironwoodChangeZatoshis,
  int? expiryHeight,
  int? regtestNu63ActivationHeight,
  int? currentUnixTime,
  String? seedHex,
  int account = 0,
  String? spendParamsPath,
  String? outputParamsPath,
  int? feeZatoshis,
  String? rngSeedHex,
  bool quoteOnly = false,
}) {
  final spends = [for (final note in saplingSpends) note.toRequestJson()];
  final ironwood = [for (final note in ironwoodSpends) note.toRequestJson()];
  final ironwoodOutputs = [ironwoodOutput, ...additionalIronwoodOutputs];
  return jsonEncode({
    'ironwood_build_version': ironwoodBuildRequestVersion,
    'network': network,
    'target_height': targetHeight,
    'expiry_height': ?expiryHeight,
    'regtest_nu63_activation_height': ?regtestNu63ActivationHeight,
    'current_unix_time': ?currentUnixTime,
    ...anchor.toRequestJson(),
    'fee_zatoshis': ?feeZatoshis,
    'rng_seed': ?rngSeedHex,
    'inputs': [for (final input in inputs) input.toRequestJson()],
    'outputs': [for (final output in outputs) output.toRequestJson()],
    if (spends.isNotEmpty) 'sapling_spends': spends,
    if (ironwood.isNotEmpty) 'ironwood_spends': ironwood,
    'ironwood_change_zatoshis': ?ironwoodChangeZatoshis,
    'seed': ?seedHex,
    if (seedHex != null) 'account': account,
    'spend_params_path': ?spendParamsPath,
    'output_params_path': ?outputParamsPath,
    if (quoteOnly) 'quote_only': true,
    if (ironwoodOutputs.length == 1)
      'ironwood_output': ironwoodOutput.toRequestJson()
    else
      'ironwood_outputs': [
        for (final output in ironwoodOutputs) output.toRequestJson(),
      ],
  });
}
