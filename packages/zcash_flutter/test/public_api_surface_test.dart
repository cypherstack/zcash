@TestOn('vm')
library;

import 'package:test/test.dart';
import 'package:zcash_flutter/zcash_flutter.dart';

void main() {
  test('native operations resolve through the public package', () {
    final surface = <Function>[
      zcashNativeVersion,
      zcashNativeCapabilities,
      zcashNativeDecodeAddress,
      zcashNativeDecodeTransaction,
      zcashNativeTransactionTxid,
      zcashNativeUfvkToAddress,
      zcashNativeUfvkToDiversifierSearch,
      zcashNativeTransparentAddress,
      zcashNativeValidateKey,
      zcashNativeSeedToAccountUfvk,
      zcashNativeSeedToAccountMetadata,
      zcashNativeSeedToViewingKeys,
      zcashNativeSeedToTransparentXpub,
      zcashNativeSeedToSaplingSpendingKey,
      zcashNativeScanCompactBlocks,
      buildNativeTransparentTransaction,
      buildNativeSaplingTransaction,
      buildNativeOrchardTransaction,
      buildNativeIronwoodTransaction,
    ];

    expect(surface, hasLength(19));
    expect(
      surface.toSet(),
      hasLength(surface.length),
      reason: 'native wrapper tear-offs should be distinct',
    );
  });
}
