import 'dart:convert';

import 'package:zcash/zcash.dart';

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

/// Target durations from the scanned [tipHeight], including any changes to
/// consensus block spacing. One native call covers all rows of a preview.
Map<int, Duration> nativeZcashBlockTimes({
  required Zip318Parameters parameters,
  required int tipHeight,
  required Iterable<int> heights,
  ZcashFfiBindings? bindings,
}) {
  final targets = heights.toSet().toList();
  final response = (bindings ?? ZcashFfiBindings.instance).planZip318Migration(
    jsonEncode({
      'network': parameters.network.name,
      'tip_height': tipHeight,
      'estimate_heights': targets,
      if (parameters.network == ZcashConsensusNetwork.regtest)
        'regtest_nu63_activation_height': ?parameters.nu63ActivationHeight,
      if (parameters.network == ZcashConsensusNetwork.regtest)
        'estimate_regtest_nu7': ?parameters.nu7ActivationHeight,
    }),
  );
  final result = parseNativeJsonObject(response, context: 'block times');
  final seconds = (result['seconds']! as List).cast<int>();
  if (seconds.length != targets.length) {
    throw StateError('Incomplete block time estimates');
  }
  return {
    for (final (i, target) in targets.indexed)
      target: Duration(seconds: seconds[i]),
  };
}
