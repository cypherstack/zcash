import 'dart:convert';
import 'dart:io';
import 'dart:math';
import 'dart:typed_data';

import 'package:zcash_flutter/zcash_flutter.dart';

class DeviceCheck {
  DeviceCheck({this.lightwalletd, this.syncBlocks = 200});

  final String? lightwalletd;
  final int syncBlocks;

  String nativeVersion() => ZcashFfiBindings.instance.version();

  NativeCapabilitySnapshot capabilities() =>
      nativeCapabilities(bindings: ZcashFfiBindings.instance);

  String freshMainnetUfvk() {
    final seedHex = _randomBytes(32)
        .map((b) => b.toRadixString(16).padLeft(2, '0'))
        .join();
    return deriveNativeAccountMetadata(
      seedHex: seedHex,
      network: ZcashNetwork.mainnet,
    ).ufvk;
  }

  /// Scans the last [syncBlocks] mainnet blocks into a new encrypted wallet
  /// database for a fresh view-only account, then removes the database.
  Future<SyncMeasurement> mainnetSync() async {
    final server = lightwalletd!;
    final separator = server.lastIndexOf(':');
    final client = LightwalletdClient(
      host: server.substring(0, separator),
      port: int.parse(server.substring(separator + 1)),
    );
    final directory = await Directory.systemTemp.createTemp(
      'zcash-device-check-',
    );
    String? handle;
    try {
      final tip = await client.getTipHeight();
      final birthday = tip - syncBlocks + 1;
      final ufvk = freshMainnetUfvk();
      final opened = await accessWalletDatabase({
        'op': 'create',
        'path': '${directory.path}/wallet.db',
        'wallet': 'device-check',
        'fingerprint': zcashAccountFingerprint(
          accountIndex: 0,
          network: ZcashAddressNetwork.mainnet,
          ufvk: ufvk,
        ),
        'network': 'main',
      }, Uint8List.fromList(_randomBytes(32)));
      handle = opened['handle'] as String;
      Future<Map<String, Object?>> db(Map<String, Object?> request) =>
          accessWalletDatabase({...request, 'handle': handle});

      final prior = await client.getTreeStateAtHeight(birthday - 1);
      final chainState = {
        'height': birthday - 1,
        'hash': prior.hash,
        'orchard_tree': prior.orchardTree,
        'ironwood_tree': prior.ironwoodTree,
        'sapling_tree': prior.saplingTree,
      };
      await db({'op': 'initialize', 'ufvk': ufvk, 'birthday': chainState});
      final watch = Stopwatch()..start();
      await db({
        'op': 'scan',
        'prior': chainState,
        'blocks': [
          await for (final block in client.getBlockRangeByHeight(birthday, tip))
            base64Encode(block.writeToBuffer()),
        ],
      });
      watch.stop();
      final scanned = (await db({'op': 'info'}))['scanned'] as int?;
      return SyncMeasurement(
        caughtUp: scanned == tip,
        blocks: syncBlocks,
        elapsed: watch.elapsed,
      );
    } finally {
      if (handle != null) {
        await accessWalletDatabase({'op': 'close', 'handle': handle});
      }
      await directory.delete(recursive: true);
      await client.close();
    }
  }
}

List<int> _randomBytes(int length) =>
    List<int>.generate(length, (_) => Random.secure().nextInt(256));

class SyncMeasurement {
  const SyncMeasurement({
    required this.caughtUp,
    required this.blocks,
    required this.elapsed,
  });

  final bool caughtUp;
  final int blocks;
  final Duration elapsed;

  double get blocksPerSecond => blocks / (elapsed.inMilliseconds / 1000);

  @override
  String toString() =>
      '$blocks blocks in ${(elapsed.inMilliseconds / 1000).toStringAsFixed(1)} s '
      '(${blocksPerSecond.toStringAsFixed(0)} blocks/s)';
}
