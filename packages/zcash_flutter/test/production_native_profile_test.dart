import 'package:test/test.dart';
import 'package:zcash_flutter/zcash_flutter.dart';

void main() {
  test('the production wallet profile enables every wallet capability', () {
    expect(productionWalletNativeFeatureProfile.cargoFeatures, {
      'ironwood-tx-build',
      'orchard-tx-build',
    });
  });

  test('the production profile produces deterministic Cargo arguments', () {
    expect(productionWalletNativeFeatureProfile.cargoArguments, [
      '--no-default-features',
      '--features',
      'ironwood-tx-build,orchard-tx-build',
    ]);
  });

  test('the production capability assertion accepts a complete library', () {
    final capabilities = NativeCapabilitySnapshot({
      for (final capability
          in productionWalletNativeFeatureProfile.requiredCapabilities)
        capability: CapabilityStatus.supported,
    });

    expect(
      () => requireProductionWalletNativeCapabilities(capabilities),
      returnsNormally,
    );
  });

  for (final key in [
    'transparent_input_derivation',
    'zip318_scheduling',
    'zip318_engine',
    'encrypted_wallet_db',
    'transaction_rules',
  ]) {
    test('the wallet rejects a library without $key', () {
      final current = nativeCapabilities();
      requireProductionWalletNativeCapabilities(current);
      final legacy = NativeCapabilitySnapshot({
        for (final entry in current.statuses.entries)
          if (entry.key.jsonKey != key) entry.key: entry.value,
      });
      expect(
        () => requireProductionWalletNativeCapabilities(legacy),
        throwsA(
          isA<ZcashProductionNativeCapabilitiesException>().having(
            (error) => error.toString(),
            'message',
            contains(key),
          ),
        ),
      );
    });
  }

  test('what the library of 0.0.4 reports is not read as this one', () {
    // The answer of zcash_ffi_capabilities in zcash_flutter 0.0.4, built
    // with every feature.
    const published = {
      'capabilities': {
        'unified_address_derivation': 'supported',
        'transparent_address_derivation': 'supported',
        'sapling_scan': 'supported',
        'equihash_solver': 'supported',
        'orchard_receiver_exposure': 'exposed',
        'orchard_compact_block_parsing': 'parsedOnly',
        'orchard_note_discovery': 'supported',
        'transparent_transaction_build': 'supported',
        'sapling_transaction_build': 'supported',
        'orchard_transaction_build': 'supported',
        'ironwood_note_discovery': 'supported',
        'ironwood_transaction_build': 'supported',
        'memo_read': 'supported',
      },
    };
    expect(
      () => NativeCapabilitySnapshot.fromJson(published),
      throwsStateError,
    );

    // Without the keys this version does not know, it lacks what a wallet
    // needs.
    final known = NativeCapabilitySnapshot.fromJson({
      'capabilities': {
        for (final entry in published['capabilities']!.entries)
          if (NativeCapability.fromJsonKey(entry.key) != null &&
              entry.value != 'parsedOnly')
            entry.key: entry.value,
      },
    });
    expect(
      () => requireProductionWalletNativeCapabilities(known),
      throwsA(
        isA<ZcashProductionNativeCapabilitiesException>().having(
          (error) => error.missingCapabilities,
          'missingCapabilities',
          containsAll({
            NativeCapability.encryptedWalletDb,
            NativeCapability.zip318Engine,
            NativeCapability.transparentInputDerivation,
          }),
        ),
      ),
    );
  });

  test('the assertion reports every missing production capability', () {
    final capabilities = NativeCapabilitySnapshot({
      for (final capability
          in productionWalletNativeFeatureProfile.requiredCapabilities)
        capability: CapabilityStatus.supported,
      NativeCapability.encryptedWalletDb: CapabilityStatus.unsupported,
      NativeCapability.ironwoodTransactionBuild: CapabilityStatus.unsupported,
    });

    expect(
      () => requireProductionWalletNativeCapabilities(capabilities),
      throwsA(
        isA<ZcashProductionNativeCapabilitiesException>()
            .having(
              (error) => error.missingCapabilities,
              'missingCapabilities',
              containsAll({
                NativeCapability.encryptedWalletDb,
                NativeCapability.ironwoodTransactionBuild,
              }),
            )
            .having(
              (error) => error.toString(),
              'message',
              allOf(
                contains('encrypted_wallet_db'),
                contains('ironwood_transaction_build'),
              ),
            ),
      ),
    );
  });
}
