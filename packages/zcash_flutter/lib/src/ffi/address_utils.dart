import 'dart:async';

import 'package:zcash/zcash.dart';

import 'native_result.dart';
import 'zcash_ffi_bindings.dart';

enum ZcashNetwork {
  mainnet,
  testnet,
  regtest;

  String get ffiLabel => switch (this) {
    ZcashNetwork.mainnet => 'main',
    ZcashNetwork.testnet => 'test',
    ZcashNetwork.regtest => 'regtest',
  };

  String get _ffiParam => ffiLabel;
}

enum AddressType {
  unknown,
  transparent,
  sapling,
  unified;

  static AddressType fromInt(int v) => switch (v) {
    1 => transparent,
    2 => sapling,
    3 => unified,
    _ => unknown,
  };
}

class UnifiedAddressSet {
  final String ua;

  final String? saplingAddress;

  final String? orchardAddress;

  final String? transparentAddress;

  final String? addressEncoding;

  /// The requested and actual diversifier indices. A UA search can advance
  /// past an index whose shielded diversifier is invalid; its transparent
  /// receiver is therefore the external child at [nextValidIndex], not
  /// necessarily child zero.
  final int requestedIndex;
  final int nextValidIndex;

  const UnifiedAddressSet({
    required this.ua,
    this.saplingAddress,
    this.orchardAddress,
    this.transparentAddress,
    this.addressEncoding,
    this.requestedIndex = 0,
    this.nextValidIndex = 0,
  });

  @override
  String toString() =>
      'UnifiedAddressSet(ua: $ua, sapling: $saplingAddress, '
      'orchard: $orchardAddress, transparent: $transparentAddress, '
      'encoding: $addressEncoding, index: $nextValidIndex)';
}

enum ZcashTransparentKeyScope { external, internal }

/// [seedHex] is the 64-byte BIP 39 seed in hex, not the phrase.
Future<UnifiedAddressSet> deriveAddress({
  required String seedHex,
  required ZcashNetwork network,
  int accountIndex = 0,
  int diversifierIndex = 0,
}) async {
  _checkUint32Index(diversifierIndex, 'diversifierIndex');
  final ffi = ZcashFfiBindings.instance;

  final ufvkJson = ffi.seedToAccountUfvk(
    seedHex,
    network._ffiParam,
    accountIndex,
  );
  final ufvk = requiredNativeString(
    ufvkJson,
    'ufvk',
    context: 'seed_to_account_ufvk/DynamicLibrary',
    redactSensitive: [seedHex],
  );

  final addrJson = ffi.ufvkToAddress(ufvk, network._ffiParam, diversifierIndex);
  final addrMap = parseNativeJsonObject(
    addrJson,
    context: 'ufvk_to_address/DynamicLibrary',
    redactSensitive: [ufvk],
  );
  final addressMap = addrMap['addresses'] is Map
      ? (addrMap['addresses'] as Map).cast<String, dynamic>()
      : addrMap;

  return UnifiedAddressSet(
    ua: requiredNativeStringFromObject(
      addressMap,
      'ua',
      context: 'ufvk_to_address/DynamicLibrary',
    ),
    saplingAddress: optionalNativeStringFromObject(
      addressMap,
      'sapling',
      context: 'ufvk_to_address/DynamicLibrary',
    ),
    orchardAddress: optionalNativeStringFromObject(
      addressMap,
      'orchard',
      context: 'ufvk_to_address/DynamicLibrary',
    ),
    transparentAddress: optionalNativeStringFromObject(
      addressMap,
      'transparent',
      context: 'ufvk_to_address/DynamicLibrary',
    ),
    addressEncoding: optionalNativeStringFromObject(
      addrMap,
      'address_encoding',
      context: 'ufvk_to_address/DynamicLibrary',
    ),
    requestedIndex: _requiredNativeInt(
      addrMap,
      'requested_index',
      context: 'ufvk_to_address/DynamicLibrary',
    ),
    nextValidIndex: _requiredNativeInt(
      addrMap,
      'next_valid_index',
      context: 'ufvk_to_address/DynamicLibrary',
    ),
  );
}

ZcashDiversifierSearchResult deriveNativeDiversifierSearch({
  required String ufvk,
  required ZcashNetwork network,
  int diversifierIndex = 0,
  ZcashFfiBindings? bindings,
}) {
  _checkUint32Index(diversifierIndex, 'diversifierIndex');
  final ffi = bindings ?? ZcashFfiBindings.instance;
  final raw = ffi.ufvkToAddress(ufvk, network._ffiParam, diversifierIndex);
  final json = parseNativeJsonObject(
    raw,
    context: 'ufvk_to_address/DynamicLibrary',
    redactSensitive: [ufvk],
  );
  return ZcashDiversifierSearchResult.fromJson(json);
}

ZcashAccountMetadata deriveNativeAccountMetadata({
  required String seedHex,
  required ZcashNetwork network,
  int accountIndex = 0,
  ZcashFfiBindings? bindings,
}) {
  final ffi = bindings ?? ZcashFfiBindings.instance;
  final raw = ffi.seedToAccountMetadata(
    seedHex,
    network._ffiParam,
    accountIndex,
  );
  final json = parseNativeJsonObject(
    raw,
    context: 'seed_to_account_metadata/DynamicLibrary',
    redactSensitive: [seedHex],
  );
  return ZcashAccountMetadata.fromJson(json);
}

ZcashViewingKeys deriveNativeViewingKeys({
  required String seedHex,
  required ZcashNetwork network,
  int accountIndex = 0,
  ZcashFfiBindings? bindings,
}) {
  final ffi = bindings ?? ZcashFfiBindings.instance;
  final raw = ffi.seedToViewingKeys(seedHex, network._ffiParam, accountIndex);
  final json = parseNativeJsonObject(
    raw,
    context: 'seed_to_viewing_keys/DynamicLibrary',
    redactSensitive: [seedHex],
  );
  return ZcashViewingKeys.fromJson(json);
}

ZcashKeyValidation validateNativeKey({
  required String key,
  required ZcashKeyType keyType,
  required ZcashNetwork network,
  ZcashFfiBindings? bindings,
}) {
  final ffi = bindings ?? ZcashFfiBindings.instance;
  final raw = ffi.validateKey(key, network._ffiParam, keyType.label);
  final json = parseNativeJsonObject(
    raw,
    context: 'validate_key/DynamicLibrary',
    redactSensitive: [key],
  );
  return ZcashKeyValidation.fromJson(json);
}

Future<String> deriveSaplingSpendingKey({
  required String seedHex,
  required ZcashNetwork network,
  int accountIndex = 0,
}) async {
  final ffi = ZcashFfiBindings.instance;

  final keyJson = ffi.seedToSaplingSpendingKey(
    seedHex,
    network._ffiParam,
    accountIndex,
  );
  return requiredNativeString(
    keyJson,
    'sapling_spending_key',
    context: 'seed_to_sapling_spending_key/DynamicLibrary',
    redactSensitive: [seedHex],
  );
}

Future<String> deriveTransparentAddress({
  required String seedHex,
  required ZcashNetwork network,
  int accountIndex = 0,
  int childIndex = 0,
}) async {
  final ffi = ZcashFfiBindings.instance;

  final xpubJson = ffi.seedToTransparentXpub(
    seedHex,
    network._ffiParam,
    accountIndex,
  );
  final xpub = requiredNativeString(
    xpubJson,
    'xpub',
    context: 'seed_to_transparent_xpub/DynamicLibrary',
    redactSensitive: [seedHex],
  );

  final addrJson = ffi.transparentAddress(xpub, network._ffiParam, childIndex);
  return requiredNativeString(
    addrJson,
    'address',
    context: 'transparent_address/DynamicLibrary',
    redactSensitive: [xpub],
  );
}

/// Derives one transparent receiver using public incoming viewing material.
///
/// [viewingKeyHex] is the serialized external or internal IVK returned by
/// [deriveNativeViewingKeys]. No seed or spending key is accepted, derived, or
/// persisted by this operation.
String deriveNativeTransparentAddressFromViewingKey({
  required String viewingKeyHex,
  required ZcashNetwork network,
  required int childIndex,
  required ZcashTransparentKeyScope scope,
  ZcashFfiBindings? bindings,
}) {
  _checkUint32Index(childIndex, 'childIndex');
  final raw = (bindings ?? ZcashFfiBindings.instance).transparentAddressFromIvk(
    viewingKeyHex,
    network._ffiParam,
    childIndex,
    scope.index,
  );
  final json = parseNativeJsonObject(
    raw,
    context: 'transparent_address_from_ivk/DynamicLibrary',
    redactSensitive: [viewingKeyHex],
  );
  final nativeScope = requiredNativeStringFromObject(
    json,
    'scope',
    context: 'transparent_address_from_ivk/DynamicLibrary',
  );
  if (nativeScope != scope.name ||
      _requiredNativeInt(
            json,
            'child_index',
            context: 'transparent_address_from_ivk/DynamicLibrary',
          ) !=
          childIndex) {
    throw StateError('native transparent receiver identity mismatch');
  }
  return requiredNativeStringFromObject(
    json,
    'address',
    context: 'transparent_address_from_ivk/DynamicLibrary',
  );
}

bool isValidAddress(String addr, ZcashNetwork network) {
  try {
    decodeNativeAddress(address: addr, network: network);
    return true;
  } on StateError {
    return false;
  } on FormatException {
    return false;
  }
}

AddressType classifyAddress(String addr) {
  return AddressType.fromInt(ZcashFfiBindings.instance.addressType(addr));
}

ZcashAddressMetadata decodeNativeAddress({
  required String address,
  required ZcashNetwork network,
  ZcashFfiBindings? bindings,
}) {
  final ffi = bindings ?? ZcashFfiBindings.instance;
  final raw = ffi.decodeAddress(address, network._ffiParam);
  final json = parseNativeJsonObject(
    raw,
    context: 'decode_address/DynamicLibrary',
    redactSensitive: [address],
  );
  return ZcashAddressMetadata.fromJson(json);
}

ZcashUnifiedAddressReceiverInventory inventoryUnifiedAddressReceivers({
  required String address,
  required ZcashNetwork network,
  ZcashFfiBindings? bindings,
}) {
  final ffi = bindings ?? ZcashFfiBindings.instance;
  final raw = ffi.unifiedAddressReceivers(address, network._ffiParam);
  final json = parseNativeJsonObject(
    raw,
    context: 'unified_address_receivers/DynamicLibrary',
    redactSensitive: [address],
  );
  return ZcashUnifiedAddressReceiverInventory.fromJson(json);
}

ZcashTransparentClassification classifyNativeTransparentAddress({
  required String address,
  required ZcashNetwork network,
  ZcashFfiBindings? bindings,
}) {
  final ffi = bindings ?? ZcashFfiBindings.instance;
  final raw = ffi.classifyTransparentAddress(address, network._ffiParam);
  final json = parseNativeJsonObject(
    raw,
    context: 'classify_transparent_address/DynamicLibrary',
    redactSensitive: [address],
  );
  return ZcashTransparentClassification.fromJson(json);
}

ZcashTransparentClassification classifyNativeTransparentScript({
  required String scriptHex,
  ZcashFfiBindings? bindings,
}) {
  final ffi = bindings ?? ZcashFfiBindings.instance;
  final raw = ffi.classifyTransparentScript(scriptHex);
  final json = parseNativeJsonObject(
    raw,
    context: 'classify_transparent_script/DynamicLibrary',
    redactSensitive: [scriptHex],
  );
  return ZcashTransparentClassification.fromJson(json);
}

ZcashTransactionSummary decodeNativeTransaction({
  required String txHex,
  required ZcashNetwork network,
  ZcashFfiBindings? bindings,
}) {
  final ffi = bindings ?? ZcashFfiBindings.instance;
  final raw = ffi.decodeTransaction(txHex, network._ffiParam);
  final json = parseNativeJsonObject(
    raw,
    context: 'decode_transaction/DynamicLibrary',
    redactSensitive: [txHex],
  );
  return ZcashTransactionSummary.fromJson(json);
}

ZcashTransactionId transactionTxid({
  required String txHex,
  ZcashFfiBindings? bindings,
}) {
  final ffi = bindings ?? ZcashFfiBindings.instance;
  final raw = ffi.transactionTxid(txHex);
  final json = parseNativeJsonObject(
    raw,
    context: 'transaction_txid/DynamicLibrary',
    redactSensitive: [txHex],
  );
  return ZcashTransactionId.fromJson(json);
}

void _checkUint32Index(int value, String name) {
  if (value < 0 || value > 0xffffffff) {
    throw RangeError.range(value, 0, 0xffffffff, name);
  }
}

int _requiredNativeInt(
  Map<String, Object?> json,
  String key, {
  required String context,
}) {
  final value = json[key];
  if (value is int) return value;
  throw FormatException('$context missing integer field $key');
}
