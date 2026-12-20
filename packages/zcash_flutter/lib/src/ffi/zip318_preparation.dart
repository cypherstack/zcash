import 'dart:convert';

import 'package:zcash/zcash.dart';

import 'consensus_utils.dart';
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

/// ZIP 318 scheduling against a scanned chain tip. Step IDs are local to one
/// batch. Only their heights or preparation flags cross the native boundary.
final class NativeZip318Schedule {
  /// The native engine supports the ZIP 318 presets. Regtest may customize
  /// upgrade heights for timing, independently of the signing network.
  const NativeZip318Schedule(this.tipHeight, this._parameters);

  final int tipHeight;
  final Zip318Parameters _parameters;

  Zip318Parameters get parameters {
    final p = _parameters;
    final standard = Zip318Parameters.forNetwork(
      p.network,
      regtestNu63ActivationHeight: p.nu63ActivationHeight,
      regtestNu7ActivationHeight: p.nu7ActivationHeight,
    );
    if (p.nu63ActivationHeight != standard.nu63ActivationHeight ||
        p.nu7ActivationHeight != standard.nu7ActivationHeight ||
        p.anchorBoundaryModulus != standard.anchorBoundaryModulus ||
        p.anchorAgeCapBoundaries != standard.anchorAgeCapBoundaries ||
        p.expiryModulusBlocks != standard.expiryModulusBlocks ||
        p.meanDelayBlocks != standard.meanDelayBlocks ||
        p.maxDelayBlocks != standard.maxDelayBlocks ||
        p.prepMeanDelayBlocks != standard.prepMeanDelayBlocks ||
        p.prepMaxDelayBlocks != standard.prepMaxDelayBlocks) {
      throw ArgumentError(
        'Native scheduling requires the ZIP 318 timing preset',
      );
    }
    return p;
  }

  static final _branches = <ZcashConsensusNetwork, List<int>>{};

  /// The last tip before a transaction signed for the block after
  /// [tipHeight] becomes invalid, including upgrades with unchanged spacing.
  int? get branchEnd {
    final parameters = this.parameters;
    final network = parameters.network;
    final upgrades = network == ZcashConsensusNetwork.regtest
        ? <int>[
            ?parameters.nu63ActivationHeight,
            ?parameters.nu7ActivationHeight,
          ]
        : _branches.putIfAbsent(
            network,
            () => [
              for (final upgrade in nativeNetworkConstants(
                network: network.name,
              ).activationHeights)
                upgrade.activationHeight,
            ],
          );
    for (final height in upgrades) {
      if (height > tipHeight + 1) return height - 1;
    }
    return null;
  }

  Map<String, Object?> _plan(
    String timing, [
    Map<String, Object?> fields = const {},
  ]) => parseNativeJsonObject(
    ZcashFfiBindings.instance.planZip318Migration(
      jsonEncode({
        'timing': timing,
        'tip_height': tipHeight,
        'nu7_height': ?parameters.nu7ActivationHeight,
        ...fields,
      }),
    ),
    context: 'plan_zip318_migration',
  );

  /// Null until a shared boundary can witness this note.
  int? anchorFor(int fundingHeight) => parameters.nu63ActivationHeight == null
      ? null
      : _plan('anchor', {
              'nu63_height': parameters.nu63ActivationHeight,
              'funding_height': fundingHeight,
            })['boundary']
            as int?;

  int get expiryHeight => _plan('expiry')['expiry']! as int;

  /// Shift by the elapsed time since [fromHeight], preserving spacing at NU7.
  ({bool late, Map<int, (int, int)> steps}) shift(
    Map<int, int> heights, {
    required int fromHeight,
    required int slip,
  }) => _batch('shift', heights, {'from_height': fromHeight, 'slip': slip});

  /// New (broadcast, expiry) pairs for retried steps, by ID.
  Map<int, (int, int)> retry(Map<int, bool> isPreparation) =>
      _batch('retry', isPreparation, const {}).steps;

  ({bool late, Map<int, (int, int)> steps}) _batch(
    String operation,
    Map<int, Object> steps,
    Map<String, int> policy,
  ) {
    final result = _plan(operation, {
      ...policy,
      'steps': steps.map((id, step) => MapEntry('$id', step)),
    });
    final pairs = result['steps']! as Map<String, Object?>;
    return (
      late: result['late']! as bool,
      steps: {
        for (final id in steps.keys)
          id: switch (pairs['$id']) {
            [int height, int expiry] when height > 0 && expiry > height => (
              height,
              expiry,
            ),
            _ => throw StateError('Invalid ZIP 318 schedule'),
          },
      },
    );
  }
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
