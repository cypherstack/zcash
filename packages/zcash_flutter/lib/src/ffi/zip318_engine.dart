import 'dart:convert';
import 'dart:isolate';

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

/// Native migration operations return a replacement snapshot. Persist it
/// atomically with delivery metadata before submitting the extracted bytes.
/// Treat the snapshot like spending material. Never log or transmit it.
final class NativeZip318Engine {
  const NativeZip318Engine(this.network, {this.regtestNu63ActivationHeight});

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
  }) {
    final request = {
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
      if (witnesses != null) ...{
        'orchard_spends': witnesses['orchard_spends'],
        'orchard_anchor': witnesses['orchard_anchor'],
        'ironwood_anchor': ?witnesses['ironwood_anchor'],
        'anchor_height': witnesses['anchor_height'],
      },
    };
    return _apply(request);
  }

  // Keep only request data in the isolate closure. Scan clients, storage
  // handles and application callbacks must never cross this boundary.
  static Future<Zip318Update> _apply(Map<String, Object?> request) =>
      Isolate.run(() {
        final output = _run(request);
        return Zip318Update(
          snapshot: output['snapshot']! as Map<String, Object?>,
          built: output['built'] as Map<String, Object?>?,
        );
      });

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

  /// Present only on the call that extracts the proof. Preserve these exact
  /// bytes on retry, including the randomized binding signatures.
  final Map<String, Object?>? built;
}
