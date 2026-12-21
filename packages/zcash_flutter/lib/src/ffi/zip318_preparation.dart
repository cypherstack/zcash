import 'dart:convert';

import 'package:zcash/zcash.dart';

import 'ironwood_build_request.dart';
import 'native_result.dart';
import 'zcash_ffi_bindings.dart';

/// Plans the migration of the Orchard notes worth [noteValues] to Ironwood,
/// as of [tipHeight], with the reference engine of ZIP 318. Throws a
/// [StateError] naming `nothing_to_migrate` when the notes hold too little
/// for a transfer and its fee.
///
/// [regtestNu63ActivationHeight] is for regtest only. [rngSeedHex] makes the
/// draw reproducible and is refused unless the library was built for tests.
Zip318MigrationPlan planNativeZip318Migration({
  required String network,
  required List<int> noteValues,
  required int tipHeight,
  int? regtestNu63ActivationHeight,
  String? rngSeedHex,
  ZcashFfiBindings? bindings,
}) {
  final ffi = bindings ?? ZcashFfiBindings.instance;
  final raw = ffi.planZip318Migration(
    jsonEncode({
      'network': network,
      'tip_height': tipHeight,
      'note_values': noteValues,
      'regtest_nu63_activation_height': ?regtestNu63ActivationHeight,
      'rng_seed': ?rngSeedHex,
    }),
  );
  return Zip318MigrationPlan.fromJson(
    parseNativeJsonObject(raw, context: 'plan_zip318_migration'),
  );
}

/// A built note-preparation transaction.
class Zip318PreparationBuildResult {
  const Zip318PreparationBuildResult({
    required this.transactionHex,
    required this.txid,
    required this.expiryHeight,
    required this.feeZatoshis,
    required this.orchardActions,
  });

  factory Zip318PreparationBuildResult.fromJson(Map<String, Object?> json) =>
      Zip318PreparationBuildResult(
        transactionHex: json['transaction']! as String,
        txid: json['txid']! as String,
        expiryHeight: json['expiry_height']! as int,
        feeZatoshis: json['fee_zatoshis']! as int,
        orchardActions: json['orchard_actions']! as int,
      );

  final String transactionHex;
  final String txid;
  final int expiryHeight;
  final int feeZatoshis;
  final int orchardActions;
}

/// Builds and proves a note-preparation transaction of ZIP 318: it spends
/// [notes], each witnessed at [anchorHex], and pays each of [outputZatoshis]
/// to the account's internal Orchard address, in 16 Orchard actions, with
/// the expiry the schedule gave it. The notes must hold the outputs and the
/// preparation fee for the target height exactly.
Zip318PreparationBuildResult buildNativeZip318Preparation({
  required String network,
  required int targetHeight,
  required int expiryHeight,
  required List<ZcashScannedNote> notes,
  required String anchorHex,
  required List<int> outputZatoshis,
  required String seedHex,
  int account = 0,
  int? regtestNu63ActivationHeight,
  String? rngSeedHex,
  ZcashFfiBindings? bindings,
}) {
  final ffi = bindings ?? ZcashFfiBindings.instance;
  final raw = ffi.buildZip318Preparation(
    jsonEncode({
      'network': network,
      'target_height': targetHeight,
      'expiry_height': expiryHeight,
      'regtest_nu63_activation_height': ?regtestNu63ActivationHeight,
      'seed': seedHex,
      'account': account,
      'orchard_spends': [
        for (final note in notes)
          IronwoodBuildOrchardSpendNote.fromScannedNote(
            note,
            anchorHex: anchorHex,
          ).toRequestJson(),
      ],
      'output_zatoshis': outputZatoshis,
      'rng_seed': ?rngSeedHex,
    }),
  );
  return Zip318PreparationBuildResult.fromJson(
    parseNativeJsonObject(
      raw,
      context: 'build_zip318_preparation',
      redactSensitive: [seedHex],
    ),
  );
}
