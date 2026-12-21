import 'package:test/test.dart';
import 'package:zcash_flutter/zcash_flutter.dart';

void main() {
  test('the production wallet profile enables every wallet capability', () {
    expect(productionWalletNativeFeatureProfile.cargoFeatures, {
      'ironwood-note-discovery',
      'ironwood-tx-build',
      'orchard-note-discovery',
      'orchard-tx-build',
      'sapling-spend-build',
      'transparent-tx-build',
    });
  });

  test('the production profile produces deterministic Cargo arguments', () {
    expect(productionWalletNativeFeatureProfile.cargoArguments, [
      '--no-default-features',
      '--features',
      'ironwood-note-discovery,ironwood-tx-build,orchard-note-discovery,'
          'orchard-tx-build,sapling-spend-build,transparent-tx-build',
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

  test('the assertion reports every missing production capability', () {
    final capabilities = NativeCapabilitySnapshot({
      for (final capability
          in productionWalletNativeFeatureProfile.requiredCapabilities)
        capability: CapabilityStatus.supported,
      NativeCapability.orchardNoteDiscovery: CapabilityStatus.unsupported,
      NativeCapability.saplingTransactionBuild: CapabilityStatus.unsupported,
    });

    expect(
      () => requireProductionWalletNativeCapabilities(capabilities),
      throwsA(
        isA<ZcashProductionNativeCapabilitiesException>()
            .having(
              (error) => error.missingCapabilities,
              'missingCapabilities',
              containsAll({
                NativeCapability.orchardNoteDiscovery,
                NativeCapability.saplingTransactionBuild,
              }),
            )
            .having(
              (error) => error.toString(),
              'message',
              allOf(
                contains('orchard_note_discovery'),
                contains('sapling_transaction_build'),
              ),
            ),
      ),
    );
  });
}
