import 'dart:typed_data';

import 'package:test/test.dart';
import 'package:zcash/zcash.dart';

void main() {
  const ua = 'uregtest1-user-encoded-address';

  ZcashAddressMetadata unifiedMetadata({
    ZcashAddressNetwork network = ZcashAddressNetwork.regtest,
    int? expiryHeight,
    int? expiryTime,
  }) => ZcashAddressMetadata(
    network: network,
    receiverType: ZcashAddressReceiverType.unified,
    pool: ZcashAddressPool.mixed,
    receivers: const ZcashAddressReceiverPresence(
      orchard: true,
      sapling: true,
      transparent: true,
    ),
    expiryHeight: expiryHeight,
    expiryTime: expiryTime,
  );

  ZcashUnifiedAddressReceiverInventory inventory({
    List<ZcashUnifiedAddressReceiver>? receivers,
  }) => ZcashUnifiedAddressReceiverInventory(
    network: ZcashAddressNetwork.regtest,
    receivers:
        receivers ??
        const [
          ZcashUnifiedAddressReceiver(
            kind: ZcashAddressReceiverType.p2pkh,
            address: 'tmReceiver',
          ),
          ZcashUnifiedAddressReceiver(
            kind: ZcashAddressReceiverType.sapling,
            address: 'zregtestsaplingReceiver',
          ),
          ZcashUnifiedAddressReceiver(kind: ZcashAddressReceiverType.orchard),
        ],
  );

  group('Ironwood proposal routing', () {
    test('selects the Orchard receiver but records an Ironwood output', () {
      final output = resolveProposalOutput(
        recipient: ProposalRecipient(
          address: ua,
          amountZatoshis: 123456,
          memo: Uint8List.fromList([0xf6]),
        ),
        address: unifiedMetadata(),
        unifiedReceivers: inventory(),
        network: ZcashAddressNetwork.regtest,
        targetHeight: 301,
        transactionExpiryHeight: 340,
        currentUnixTime: 1000,
      );

      expect(output.encodedAddress, ua);
      expect(output.receiverAddress, ua);
      expect(output.selectedReceiver, ZcashAddressReceiverType.orchard);
      expect(output.actualOutputPool, ProposalOutputPool.ironwood);
      expect(output.amountZatoshis, 123456);
      expect(output.memo, [0xf6]);
    });

    test('treats unknown receiver items as absent and selects Orchard', () {
      final withUnknown = inventory(
        receivers: const [
          ZcashUnifiedAddressReceiver(kind: ZcashAddressReceiverType.unknown),
          ZcashUnifiedAddressReceiver(kind: ZcashAddressReceiverType.orchard),
        ],
      );
      final output = resolveProposalOutput(
        recipient: ProposalRecipient(address: ua, amountZatoshis: 1),
        address: unifiedMetadata(),
        unifiedReceivers: withUnknown,
        network: ZcashAddressNetwork.regtest,
        targetHeight: 301,
        transactionExpiryHeight: 340,
        currentUnixTime: 1000,
      );

      expect(output.encodedAddress, ua);
      expect(output.selectedReceiver, ZcashAddressReceiverType.orchard);
      expect(output.actualOutputPool, ProposalOutputPool.ironwood);
    });

    test('checks network and both address expiry forms', () {
      ProposalOutput invoke(ZcashAddressMetadata metadata) =>
          resolveProposalOutput(
            recipient: ProposalRecipient(address: ua, amountZatoshis: 1),
            address: metadata,
            unifiedReceivers: inventory(),
            network: ZcashAddressNetwork.regtest,
            targetHeight: 301,
            transactionExpiryHeight: 340,
            currentUnixTime: 1000,
          );

      expect(
        () => invoke(unifiedMetadata(network: ZcashAddressNetwork.mainnet)),
        throwsA(
          isA<ProposalRoutingException>().having(
            (e) => e.refusal,
            'refusal',
            ProposalRoutingRefusal.wrongNetwork,
          ),
        ),
      );
      expect(
        () => invoke(unifiedMetadata(expiryHeight: 299)),
        throwsA(
          isA<ProposalRoutingException>().having(
            (e) => e.refusal,
            'refusal',
            ProposalRoutingRefusal.expired,
          ),
        ),
      );
      expect(
        () => invoke(unifiedMetadata(expiryTime: 999)),
        throwsA(
          isA<ProposalRoutingException>().having(
            (e) => e.refusal,
            'refusal',
            ProposalRoutingRefusal.expired,
          ),
        ),
      );
    });
  });

  group('transparent proposal routing', () {
    const transparent = 'tmExactTransparentReceiver';
    final metadata = ZcashAddressMetadata(
      network: ZcashAddressNetwork.regtest,
      receiverType: ZcashAddressReceiverType.p2pkh,
      pool: ZcashAddressPool.transparent,
      receivers: const ZcashAddressReceiverPresence(
        orchard: false,
        sapling: false,
        transparent: true,
      ),
    );

    test('records the exact direct receiver and transparent output pool', () {
      final output = resolveProposalOutput(
        recipient: ProposalRecipient(
          address: transparent,
          amountZatoshis: 50000,
        ),
        address: metadata,
        network: ZcashAddressNetwork.regtest,
        targetHeight: 301,
        transactionExpiryHeight: 340,
        currentUnixTime: 1000,
      );

      expect(output.encodedAddress, transparent);
      expect(output.receiverAddress, transparent);
      expect(output.selectedReceiver, ZcashAddressReceiverType.p2pkh);
      expect(output.actualOutputPool, ProposalOutputPool.transparent);
    });

    test('prohibits memos instead of silently dropping them', () {
      final transparentOnly = inventory(
        receivers: const [
          ZcashUnifiedAddressReceiver(
            kind: ZcashAddressReceiverType.p2pkh,
            address: transparent,
          ),
        ],
      );
      expect(
        () => resolveProposalOutput(
          recipient: ProposalRecipient(
            address: ua,
            amountZatoshis: 50000,
            memo: Uint8List.fromList([0xf6]),
          ),
          address: unifiedMetadata(),
          unifiedReceivers: transparentOnly,
          network: ZcashAddressNetwork.regtest,
          targetHeight: 301,
          transactionExpiryHeight: 340,
          currentUnixTime: 1000,
        ),
        throwsA(
          isA<ProposalRoutingException>().having(
            (e) => e.refusal,
            'refusal',
            ProposalRoutingRefusal.transparentMemo,
          ),
        ),
      );
    });

    test(
      'does not claim TEX support without the ZIP 320 two-transaction path',
      () {
        const texMetadata = ZcashAddressMetadata(
          network: ZcashAddressNetwork.regtest,
          receiverType: ZcashAddressReceiverType.tex,
          pool: ZcashAddressPool.transparent,
          receivers: ZcashAddressReceiverPresence(
            orchard: false,
            sapling: false,
            transparent: true,
          ),
        );
        expect(
          () => resolveProposalOutput(
            recipient: ProposalRecipient(
              address: 'texregtest1exact',
              amountZatoshis: 50000,
            ),
            address: texMetadata,
            network: ZcashAddressNetwork.regtest,
            targetHeight: 301,
            transactionExpiryHeight: 340,
            currentUnixTime: 1000,
          ),
          throwsA(
            isA<ProposalRoutingException>().having(
              (e) => e.refusal,
              'refusal',
              ProposalRoutingRefusal.texRequiresTwoTransactions,
            ),
          ),
        );
      },
    );
  });
}
