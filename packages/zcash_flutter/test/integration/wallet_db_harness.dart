import 'dart:convert';
import 'dart:io';
import 'dart:typed_data';

import 'package:zcash_flutter/zcash_flutter.dart';

import 'harness.dart';
import 'lightwalletd_harness.dart';

/// A regtest account with a single, contiguous stream of blocks across
/// process restarts. The next range always starts at WalletDb's checkpoint.
final class WalletDbHarness {
  WalletDbHarness({
    required this.zebra,
    required this.lightwalletd,
    required this.activation,
    required this.birthday,
    required this.directory,
  });

  final ZebraHarness zebra;
  final LightwalletdHarness lightwalletd;
  final int activation;
  final int birthday;
  final Directory directory;
  late final String ufvk = deriveNativeAccountMetadata(
    seedHex: kMinerSeedHex,
    network: ZcashNetwork.regtest,
  ).ufvk;
  String? _handle;

  Future<void> open({bool create = false}) async {
    final result = await accessWalletDatabase({
      'op': create ? 'create' : 'open',
      'path': '${directory.path}/wallet.db',
      'wallet': 'test',
      'fingerprint': zcashAccountFingerprint(
        accountIndex: 0,
        network: ZcashAddressNetwork.regtest,
        ufvk: ufvk,
      ),
      'network': 'regtest',
      'regtest_nu63_activation_height': activation,
    }, Uint8List(32)..fillRange(0, 32, 7));
    _handle = result['handle'] as String;
  }

  Future<Map<String, Object?>> db(Map<String, Object?> request) =>
      accessWalletDatabase({...request, 'handle': _handle});

  Future<void> close() async {
    if (_handle != null) {
      await db({'op': 'close'});
      _handle = null;
    }
  }

  Future<int> sync() async {
    final tip = (await db({'op': 'info'}))['scanned'] as int? ?? birthday - 1;
    final end = await zebra.client.getBlockCount();
    await lightwalletd.waitForSyncHeight(
      end,
      readBackendHeight: zebra.client.getBlockCount,
    );
    final client = lightwalletd.client;
    final prior = await client.getTreeStateAtHeight(tip);
    final chainState = {
      'height': tip,
      'hash': prior.hash,
      'orchard_tree': prior.orchardTree,
      'ironwood_tree': prior.ironwoodTree,
      'sapling_tree': prior.saplingTree,
    };
    if (tip == birthday - 1) {
      await db({'op': 'initialize', 'ufvk': ufvk, 'birthday': chainState});
    }
    if (end > tip) {
      final result = await db({
        'op': 'scan',
        'prior': chainState,
        'blocks': [
          await for (final b in client.getBlockRangeByHeight(tip + 1, end))
            base64Encode(b.writeToBuffer()),
        ],
      });
      if (result['scanned'] != end) throw StateError('scan stopped: $result');
    }
    return end;
  }

  Future<ZcashScannedNote> deposit(String pool) async {
    final view = await db({'op': 'view'});
    final notes = (view['inputs'] as Map)[pool] as Map;
    final json = {
      'note_store_version': 2,
      'pool': pool,
      'account_fingerprint': 'test',
      'covered_from': birthday,
      'covered_through': view['scanned'],
      ...notes.cast<String, Object?>(),
    };
    return switch (pool) {
      'orchard' => OrchardNoteStore.fromJson(json).notes.single,
      'ironwood' => IronwoodNoteStore.fromJson(json).notes.single,
      _ => throw ArgumentError.value(pool),
    };
  }
}
