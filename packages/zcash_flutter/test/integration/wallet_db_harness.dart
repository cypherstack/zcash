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
    this.seedHex = kMinerSeedHex,
  });

  final ZebraHarness zebra;
  final LightwalletdHarness lightwalletd;
  final int activation;
  final int birthday;
  final Directory directory;
  final String seedHex;
  late final String ufvk = deriveNativeAccountMetadata(
    seedHex: seedHex,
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
    final prior = await _treeState(tip);
    if (tip == birthday - 1) {
      await db({'op': 'initialize', 'ufvk': ufvk, 'birthday': prior});
    }
    if (end > tip) {
      final result = await db({
        'op': 'scan',
        'prior': prior,
        'blocks': [
          for (final b in await _blocks(tip + 1, end))
            base64Encode(b.writeToBuffer()),
        ],
      });
      if (result['scanned'] != end) throw StateError('scan stopped: $result');
    }
    return end;
  }

  /// Forgets the blocks above [height], or all of them.
  Future<void> rewind([int? height]) async => db({
    'op': 'rewind',
    'height': height,
    if (height != null) 'prior': await _treeState(height),
  });

  Future<Map<String, Object?>> _treeState(int height) async {
    final state = await lightwalletd.client.getTreeStateAtHeight(height);
    return {
      'height': height,
      'hash': state.hash,
      'orchard_tree': state.orchardTree,
      'ironwood_tree': state.ironwoodTree,
      'sapling_tree': state.saplingTree,
    };
  }

  /// The blocks of zebrad's chain. For a few seconds after a reorganization
  /// lightwalletd still has the replaced ones, and gives an error where the
  /// next block does not follow the last of them.
  Future<List<CompactBlock>> _blocks(int start, int end) async {
    final hash = await zebra.client.getBlockHash(end);
    for (var attempt = 0; attempt < 120; attempt++) {
      try {
        final blocks = await lightwalletd.client
            .getBlockRangeByHeight(start, end)
            .toList();
        final last = [
          for (final byte in blocks.last.hash.reversed)
            byte.toRadixString(16).padLeft(2, '0'),
        ].join();
        if (last == hash) return blocks;
      } on LightwalletdClientException catch (error) {
        if (!'$error'.contains('during reorg repair')) rethrow;
      }
      await Future<void>.delayed(const Duration(milliseconds: 500));
    }
    throw StateError('lightwalletd did not follow zebrad to $hash');
  }

  Future<List<ZcashTransparentCoin>> coins() async => [
    for (final row in (await db({'op': 'view'}))['outputs']! as List)
      ZcashTransparentCoin.fromWallet((row as Map).cast()),
  ];

  /// Signs a payment or a move, hands it to zebrad and gives its id.
  Future<String> send(Map<String, Object?> request) async {
    final signed = await prepare(request);
    final txid = signed['txid']! as String;
    await submit(txid, token: signed['token']);
    return txid;
  }

  Future<Map<String, Object?>> prepare(Map<String, Object?> request) async {
    final tip = (await db({'op': 'info'}))['scanned']! as int;
    return db({
      'op': 'delivery',
      'action': 'prepare',
      'tip': tip,
      'expiry': tip + 10,
      'payments': <Object?>[],
      'nullifiers': <Object?>[],
      'send_all': false,
      'seed': seedHex,
      ...request,
    });
  }

  /// Hands over the transaction of [token], or one handed over before.
  Future<void> submit(String txid, {Object? token}) async {
    final delivery = {'op': 'delivery', 'txid': txid};
    final attempt = await db({
      ...delivery,
      'action': 'begin',
      'token': ?token,
      'migration': false,
      'retry': token == null,
    });
    try {
      final sent = await zebra.client.sendRawTransaction(
        attempt['hex']! as String,
      );
      if (sent != txid) throw StateError('zebrad named it $sent, not $txid');
    } on ZebraRpcException catch (error) {
      // The node may have kept it through a reorganization, which is as good.
      if (token != null || !'$error'.contains('already exists in mempool')) {
        rethrow;
      }
    }
    await db({
      ...delivery,
      'action': 'accepted',
      'attempt': attempt['attempt'],
    });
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
