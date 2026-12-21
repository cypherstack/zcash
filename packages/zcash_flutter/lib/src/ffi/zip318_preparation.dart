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
