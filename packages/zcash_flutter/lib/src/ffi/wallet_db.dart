@DefaultAsset('package:zcash_flutter/src/ffi/zcash_native_assets.dart')
library;

import 'dart:convert';
import 'dart:ffi';
import 'dart:isolate';
import 'dart:typed_data';

import 'package:ffi/ffi.dart';

import 'native_asset_symbols.dart';
import 'native_result.dart';
import 'native_string.dart';

@Native<Void Function(Pointer<Utf8>)>(symbol: 'zcash_ffi_free_string')
external void _free(Pointer<Utf8> value);

/// Creates or opens an encrypted wallet with a platform-protected key.
/// Later operations use its process-local handle until the caller closes it.
///
/// On a retry of a payment or a move outside ZIP 318, `delivery` can answer
/// `begin` with `replay_ineligible: true` in place of an attempt and bytes.
/// The inputs cannot be used on the current chain. Keep the payment pending
/// and try the next one. A database error still throws.
Future<Map<String, Object?>> accessWalletDatabase(
  Map<String, Object?> request, [
  Uint8List? key,
]) {
  final opening = request['op'] == 'open' || request['op'] == 'create';
  if ((opening && key == null) || (key != null && key.length != 32)) {
    throw ArgumentError('Invalid wallet key length');
  }
  return Isolate.run(() {
    final buffer = calloc<Uint8>(32);
    final bytes = buffer.asTypedList(32);
    try {
      if (key != null) bytes.setAll(0, key);
      final encoded = jsonEncode(request).toNativeUtf8();
      try {
        return parseNativeJsonObject(
          takeNativeString(walletDatabaseCall(encoded, buffer), free: _free),
          context: 'wallet database',
        );
      } finally {
        encoded
            .cast<Uint8>()
            .asTypedList(encoded.length)
            .fillRange(0, encoded.length, 0);
        malloc.free(encoded);
      }
    } finally {
      bytes.fillRange(0, 32, 0);
      calloc.free(buffer);
      key?.fillRange(0, 32, 0);
    }
  });
}
