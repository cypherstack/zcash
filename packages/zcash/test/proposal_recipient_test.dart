import 'dart:typed_data';

import 'package:test/test.dart';
import 'package:zcash/zcash.dart';

void main() {
  group('ProposalRecipient', () {
    test('keeps the address, the amount and the memo', () {
      final recipient = ProposalRecipient(
        address: 'zs1validaddress',
        amountZatoshis: 150000,
        memo: Uint8List.fromList([0x01, 0x02, 0x03]),
      );

      expect(recipient.address, 'zs1validaddress');
      expect(recipient.amountZatoshis, 150000);
      expect(recipient.memo, [1, 2, 3]);
    });

    test('rejects empty address', () {
      expect(
        () => ProposalRecipient(address: '', amountZatoshis: 1),
        throwsA(isA<ZcashModelException>()),
      );
    });

    test('rejects non-positive amount', () {
      expect(
        () => ProposalRecipient(address: 'zs1a', amountZatoshis: 0),
        throwsA(isA<ZcashModelException>()),
      );
      expect(
        () => ProposalRecipient(address: 'zs1a', amountZatoshis: -5),
        throwsA(isA<ZcashModelException>()),
      );
    });

    test('rejects amount above max money', () {
      expect(
        () => ProposalRecipient(
          address: 'zs1a',
          amountZatoshis: maxMoneyZatoshis + 1,
        ),
        throwsA(isA<ZcashModelException>()),
      );
    });

    test('rejects memo longer than 512 bytes', () {
      expect(
        () => ProposalRecipient(
          address: 'zs1a',
          amountZatoshis: 1,
          memo: Uint8List(513),
        ),
        throwsA(isA<ZcashModelException>()),
      );
    });
  });
}
