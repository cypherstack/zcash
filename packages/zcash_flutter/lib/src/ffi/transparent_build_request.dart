import 'package:zcash/zcash.dart';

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
