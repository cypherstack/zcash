enum CapabilityStatus { supported, exposed, experimental, unsupported }

enum NativeCapability {
  unifiedAddressDerivation('unified_address_derivation'),
  transparentAddressDerivation('transparent_address_derivation'),
  equihashSolver('equihash_solver'),
  orchardReceiverExposure('orchard_receiver_exposure'),
  transparentTransactionBuild('transparent_transaction_build'),

  /// Builders derive transparent input keys from the account and receiver
  /// path and check the previous output script before signing.
  transparentInputDerivation('transparent_input_derivation'),
  saplingTransactionBuild('sapling_transaction_build'),

  /// ZIP 258: permanently off after NU6.3; only creates pre-activation
  /// notes for a ZIP 318 migration proof.
  orchardTransactionBuild('orchard_transaction_build'),

  ironwoodTransactionBuild('ironwood_transaction_build'),
  zip318Scheduling('zip318_scheduling'),
  zip318Engine('zip318_engine'),
  encryptedWalletDb('encrypted_wallet_db'),
  transactionRules('transaction_rules'),
  memoRead('memo_read');

  const NativeCapability(this.jsonKey);

  final String jsonKey;

  static NativeCapability? fromJsonKey(String value) {
    for (final capability in values) {
      if (capability.jsonKey == value) {
        return capability;
      }
    }
    return null;
  }
}

class NativeCapabilitySnapshot {
  const NativeCapabilitySnapshot(this.statuses);

  static const documented = NativeCapabilitySnapshot({
    NativeCapability.unifiedAddressDerivation: CapabilityStatus.supported,
    NativeCapability.transparentAddressDerivation: CapabilityStatus.supported,
    NativeCapability.equihashSolver: CapabilityStatus.supported,
    NativeCapability.orchardReceiverExposure: CapabilityStatus.exposed,
    NativeCapability.transparentTransactionBuild: CapabilityStatus.unsupported,
    NativeCapability.transparentInputDerivation: CapabilityStatus.supported,
    NativeCapability.saplingTransactionBuild: CapabilityStatus.unsupported,
    NativeCapability.orchardTransactionBuild: CapabilityStatus.unsupported,
    NativeCapability.ironwoodTransactionBuild: CapabilityStatus.supported,
    NativeCapability.zip318Scheduling: CapabilityStatus.supported,
    NativeCapability.zip318Engine: CapabilityStatus.supported,
    NativeCapability.encryptedWalletDb: CapabilityStatus.experimental,
    NativeCapability.transactionRules: CapabilityStatus.supported,
    NativeCapability.memoRead: CapabilityStatus.supported,
  });

  final Map<NativeCapability, CapabilityStatus> statuses;

  factory NativeCapabilitySnapshot.fromJson(Map<String, Object?> json) {
    final rawCapabilities = json['capabilities'];
    if (rawCapabilities is! Map) {
      throw StateError('native capabilities missing "capabilities" object');
    }
    final statuses = <NativeCapability, CapabilityStatus>{};
    for (final entry in rawCapabilities.entries) {
      final key = entry.key;
      if (key is! String) {
        throw StateError('native capabilities contain a non-string key');
      }
      final capability = NativeCapability.fromJsonKey(key);
      if (capability == null) {
        throw StateError('native capabilities contain unsupported key "$key"');
      }
      final status = _capabilityStatusFromJson(entry.value);
      statuses[capability] = status;
    }
    return NativeCapabilitySnapshot(Map.unmodifiable(statuses));
  }

  CapabilityStatus statusFor(NativeCapability capability) {
    return statuses[capability] ?? CapabilityStatus.unsupported;
  }

  Map<String, Object?> toJson() => {
    'capabilities': {
      for (final entry in statuses.entries) entry.key.jsonKey: entry.value.name,
    },
  };
}

CapabilityStatus _capabilityStatusFromJson(Object? value) {
  if (value is! String || value.isEmpty) {
    throw StateError('native capability status must be a non-empty string');
  }
  for (final status in CapabilityStatus.values) {
    if (status.name == value) {
      return status;
    }
  }
  throw StateError('unsupported native capability status "$value"');
}
