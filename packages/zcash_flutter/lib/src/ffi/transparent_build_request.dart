import 'dart:convert';

import 'package:zcash/zcash.dart';

const int transparentBuildRequestVersion = 1;

class TransparentBuildInput {
  const TransparentBuildInput({required this.utxo, required this.receiver});

  final AddressUtxo utxo;
  final ZcashTransparentReceiver receiver;

  Map<String, Object?> toRequestJson() {
    if (utxo.address != receiver.address) {
      throw ArgumentError('transparent input belongs to a different receiver');
    }
    return {
      'txid': utxo.txid,
      'vout': utxo.outputIndex,
      'value_zatoshis': utxo.satoshis,
      'script': utxo.script,
      ...receiver.toJson(),
    };
  }
}

class TransparentBuildOutput {
  final String address;

  final int valueZatoshis;

  /// For a Sapling destination of the Ironwood builder. The builder refuses a
  /// memo for a transparent destination (`memo_to_transparent_output`).
  final String? memoHex;

  const TransparentBuildOutput({
    required this.address,
    required this.valueZatoshis,
    this.memoHex,
  });

  Map<String, Object?> toRequestJson() => {
    'address': address,
    'value_zatoshis': valueZatoshis,
    if (memoHex != null) 'memo': memoHex,
  };
}

String encodeTransparentBuildRequest({
  required String network,
  required int targetHeight,
  required String seedHex,
  int account = 0,
  required int feeZatoshis,
  required Iterable<TransparentBuildInput> inputs,
  required Iterable<TransparentBuildOutput> outputs,
}) {
  return jsonEncode({
    'transparent_build_version': transparentBuildRequestVersion,
    'network': network,
    'target_height': targetHeight,
    'seed': seedHex,
    'account': account,
    'fee_zatoshis': feeZatoshis,
    'inputs': [for (final input in inputs) input.toRequestJson()],
    'outputs': [for (final output in outputs) output.toRequestJson()],
  });
}
