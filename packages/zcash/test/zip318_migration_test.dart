import 'package:test/test.dart';
import 'package:zcash/zcash.dart';

void main() {
  group('NU7 block spacing', () {
    const uniform = Zip318Parameters();
    const nu7 = 3543405;

    test('presets carry the NU6.3 and NU7 activation heights', () {
      expect(Zip318Parameters.provisional.nu7ActivationHeight, nu7);
      expect(Zip318Parameters.testnet.nu7ActivationHeight, 4465026);
      expect(uniform.nu7ActivationHeight, isNull);
      expect(Zip318Parameters.mainnet.nu63ActivationHeight, 3428143);
      expect(Zip318Parameters.testnet.nu63ActivationHeight, 4134000);
      expect(uniform.nu63ActivationHeight, isNull);
    });

    test('forNetwork picks the preset for the network', () {
      expect(
        Zip318Parameters.forNetwork(ZcashConsensusNetwork.mainnet),
        same(Zip318Parameters.mainnet),
      );
      expect(
        Zip318Parameters.forNetwork(ZcashConsensusNetwork.testnet),
        same(Zip318Parameters.testnet),
      );
      expect(
        Zip318Parameters.forNetwork(
          ZcashConsensusNetwork.regtest,
        ).nu7ActivationHeight,
        isNull,
      );
      expect(
        Zip318Parameters.forNetwork(
          ZcashConsensusNetwork.regtest,
          regtestNu7ActivationHeight: 200,
        ).blockSpacing.blocksPerReferenceBlock(200),
        3,
      );
      final regtest = Zip318Parameters.forNetwork(
        ZcashConsensusNetwork.regtest,
        regtestNu63ActivationHeight: 5,
      );
      expect(regtest.nu63ActivationHeight, 5);
      expect(
        Zip318Parameters.forNetwork(
          ZcashConsensusNetwork.regtest,
        ).nu63ActivationHeight,
        isNull,
      );
    });

    test('only post-activation blocks use the shorter spacing', () {
      final spacing = Zip318Parameters.mainnet.blockSpacing;
      expect(spacing.blocksPerReferenceBlock(nu7 - 1), 1);
      expect(spacing.blocksPerReferenceBlock(nu7), 3);
      expect(uniform.blockSpacing.blocksPerReferenceBlock(nu7), 1);
    });
  });
}
