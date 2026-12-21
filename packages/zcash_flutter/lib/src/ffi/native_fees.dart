import 'dart:convert';

import 'native_result.dart';
import 'zcash_ffi_bindings.dart';

/// ZIP 317 and ZIP 318 fees in zatoshis at the expected mining height.
/// [fee] includes builder padding for the requested counts (including change)
/// and assumes P2PKH transparent inputs and outputs. With no counts it is
/// [minimum]. [transfer] and [preparation] quote one ZIP 318 step each.
final class NativeZcashFees {
  factory NativeZcashFees({
    required String network,
    required int targetHeight,
    int? regtestNu63ActivationHeight,
    int transparentInputs = 0,
    int saplingInputs = 0,
    int ironwoodInputs = 0,
    int transparentOutputs = 0,
    int saplingOutputs = 0,
    int ironwoodOutputs = 0,
  }) {
    final raw = ZcashFfiBindings.instance.planZip318Migration(
      jsonEncode({
        'network': network,
        'target_height': targetHeight,
        'regtest_nu63_activation_height': ?regtestNu63ActivationHeight,
        'fees': {
          if (transparentInputs != 0) 'transparent_inputs': transparentInputs,
          if (saplingInputs != 0) 'sapling_inputs': saplingInputs,
          if (ironwoodInputs != 0) 'ironwood_inputs': ironwoodInputs,
          if (transparentOutputs != 0)
            'transparent_outputs': transparentOutputs,
          if (saplingOutputs != 0) 'sapling_outputs': saplingOutputs,
          if (ironwoodOutputs != 0) 'ironwood_outputs': ironwoodOutputs,
        },
      }),
    );
    final quote = parseNativeJsonObject(raw, context: 'native fees');
    int amount(String key) => switch (quote[key]) {
      int n when n > 0 => n,
      _ => throw StateError('Invalid native fee for $key'),
    };
    return NativeZcashFees._(
      network,
      targetHeight,
      regtestNu63ActivationHeight,
      amount('expiry_height'),
      quote['sapling_deposits_closed']! as bool,
      amount('marginal'),
      amount('minimum'),
      amount('transfer'),
      amount('preparation'),
      amount('fee'),
      quote['ironwood_actions']! as int,
    );
  }

  const NativeZcashFees._(
    this.network,
    this.targetHeight,
    this.regtestNu63ActivationHeight,
    this.expiryHeight,
    this.saplingDepositsClosed,
    this.marginal,
    this.minimum,
    this.transfer,
    this.preparation,
    this.fee,
    this.ironwoodActions,
  );

  final String network;
  final int targetHeight;
  final int? regtestNu63ActivationHeight;

  /// The builder's default for ordinary transactions. ZIP 318 has its own expiry.
  final int expiryHeight;

  /// Whether ZIP 219 has closed Sapling to new deposits at this height.
  final bool saplingDepositsClosed;
  final int marginal;
  final int minimum;
  final int transfer;
  final int preparation;
  final int fee;
  final int ironwoodActions;
}
