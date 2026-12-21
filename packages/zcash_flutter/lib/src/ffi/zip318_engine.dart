import 'dart:convert';

import 'package:zcash/zcash.dart';

import 'native_result.dart';
import 'zcash_ffi_bindings.dart';

/// The signing ticket selects the exact randomized plan reviewed by the user.
/// It is single-use and lives only for the current process.
typedef Zip318Preview = ({Zip318MigrationPlan plan, String ticket});

enum Zip318Operation {
  commit,
  advance,
  prove,
  rebuild,
  broadcast,
  refused,
  cancel,
}

/// A preview carries no spending authority. Applying a step requires a live
/// wallet. The returned snapshot contains only its reference and display data.
base class NativeZip318Engine {
  const NativeZip318Engine(
    this.network, {
    this.regtestNu63ActivationHeight,
    this.database,
  });

  final Future<Map<String, Object?>> Function(Map<String, Object?>)? database;
  final String network;
  final int? regtestNu63ActivationHeight;

  Map<String, Object?> _request(String op, int tip) => {
    'engine': op,
    'network': network,
    'tip_height': tip,
    'regtest_nu63_activation_height': ?regtestNu63ActivationHeight,
  };

  Zip318Preview preview(int tip, List<ZcashScannedNote> notes) {
    final reply = _run({
      ..._request('preview', tip),
      'note_values': [for (final note in notes) note.value],
      'nullifiers': [for (final note in notes) note.nullifier!],
    });
    return (
      plan: Zip318MigrationPlan.fromJson(reply),
      ticket: reply['ticket']! as String,
    );
  }

  /// Recovers the active plan after a commit that outlived the caller.
  /// The database supplies its own fully scanned tip.
  Future<Zip318Update?> current() async {
    final invoke = database;
    if (invoke == null) return null;
    final output = await invoke({'op': 'migration', ..._request('current', 0)});
    final snapshot = output['snapshot'] as Map<String, Object?>?;
    return snapshot == null ? null : Zip318Update(snapshot: snapshot);
  }

  Future<Zip318Update> apply(
    Zip318Operation operation, {
    required int tip,
    Map<String, Object?>? snapshot,
    ZcashWalletSyncState? scan,
    Map<String, Object?>? witnesses,
    String? ticket,
    String? seedHex,
    String? txid,
    int? rewind,
    int? respaceFrom,
  }) async {
    final invoke = database;
    if (invoke == null) throw StateError('A live Zcash wallet is required');
    final request = {
      'op': 'migration',
      ..._request(operation.name, tip),
      'snapshot': ?snapshot,
      'id': ?snapshot?['id'],
      'ticket': ?ticket,
      'seed': ?seedHex,
      'txid': ?txid,
      'rewind': ?rewind,
      'respace_from': ?respaceFrom,
      if (scan != null) ...{
        'notes': [
          for (final n in scan.orchard.notes)
            if (n.nullifier != null) [n.nullifier, n.height],
        ],
        'spent': [
          for (final s in scan.orchard.spends) [s.nullifier, s.tx, s.height],
        ],
      },
    };
    final output = await invoke(request);
    return Zip318Update(
      snapshot: output['snapshot']! as Map<String, Object?>,
      built: output['built'] as Map<String, Object?>?,
    );
  }

  static Map<String, Object?> _run(Map<String, Object?> request) {
    final raw = ZcashFfiBindings.instance.planZip318Migration(
      jsonEncode(request),
    );
    return parseNativeJsonObject(
      raw,
      context: 'ZIP 318 migration',
      redactSensitive: [if (request['seed'] case final String seed) seed],
    );
  }
}

final class Zip318Update {
  const Zip318Update({required this.snapshot, this.built});
  final Map<String, Object?> snapshot;

  /// Public checkpoint for a newly proved step. Signed bytes stay in the
  /// database until the delivery attempt is durably authorized.
  final Map<String, Object?>? built;
}
