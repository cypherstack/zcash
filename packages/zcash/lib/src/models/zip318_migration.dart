import 'consensus.dart';

/// The cost of a three-action transfer at 5000 zatoshis per action.
/// The native engine prices each plan at its target height.
const int zip318TransferFeeZatoshis = 15000;

/// ZIP 218: NU7 cuts the target block spacing from 75 to 25 seconds.
const int nu7PowTargetSpacingRatio = 3;

/// Converts ZIP 318 durations, stated in 75-second reference blocks, into
/// block heights on a chain whose spacing drops to 25 seconds at NU7.
class Zip318BlockSpacing {
  const Zip318BlockSpacing([this.nu7ActivationHeight]);

  final int? nu7ActivationHeight;

  int blocksPerReferenceBlock(int height) {
    final activation = nu7ActivationHeight;
    return activation != null && height >= activation
        ? nu7PowTargetSpacingRatio
        : 1;
  }
}

/// Network data used to display ZIP 318 plans and estimate their duration.
class Zip318Parameters {
  static const mainnet = Zip318Parameters(
    network: ZcashConsensusNetwork.mainnet,
    nu63ActivationHeight: 3428143,
    nu7ActivationHeight: 3543405,
  );

  static const testnet = Zip318Parameters(
    network: ZcashConsensusNetwork.testnet,
    nu63ActivationHeight: 4134000,
    nu7ActivationHeight: 4465026,
  );

  static const provisional = mainnet;

  /// Use the private chain's activation heights on regtest.
  factory Zip318Parameters.forNetwork(
    ZcashConsensusNetwork network, {
    int? regtestNu63ActivationHeight,
    int? regtestNu7ActivationHeight,
  }) => switch (network) {
    ZcashConsensusNetwork.mainnet => mainnet,
    ZcashConsensusNetwork.testnet => testnet,
    ZcashConsensusNetwork.regtest => Zip318Parameters(
      nu63ActivationHeight: regtestNu63ActivationHeight,
      nu7ActivationHeight: regtestNu7ActivationHeight,
    ),
  };

  const Zip318Parameters({
    this.network = ZcashConsensusNetwork.regtest,
    this.nu63ActivationHeight,
    this.nu7ActivationHeight,
  });

  /// Public presets also identify the chain whose signing branches apply.
  final ZcashConsensusNetwork network;

  /// NU6.3 activates the Ironwood pool; every anchor lies strictly above it.
  /// Null when unknown, as on regtest without a configured height.
  final int? nu63ActivationHeight;

  /// Null on a chain where NU7 never activates.
  final int? nu7ActivationHeight;

  Zip318BlockSpacing get blockSpacing =>
      Zip318BlockSpacing(nu7ActivationHeight);

  /// The smallest ZIP 318 denomination, 0.01 ZEC.
  final int maxResidualValueZatoshis = 1000000;
}
