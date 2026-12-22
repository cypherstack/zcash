enum ZcashAddressNetwork {
  mainnet,
  testnet,
  regtest;

  factory ZcashAddressNetwork.fromJson(String value) => switch (value) {
    'mainnet' || 'main' => ZcashAddressNetwork.mainnet,
    'testnet' || 'test' => ZcashAddressNetwork.testnet,
    'regtest' => ZcashAddressNetwork.regtest,
    _ => throw FormatException('Unknown Zcash address network: $value'),
  };
}

enum ZcashAddressReceiverType {
  /// An unrecognized ZIP 316 Receiver Item. Senders treat it as absent; this
  /// is not an unknown MUST-understand Metadata Item, which parsing rejects.
  unknown,
  sprout,
  p2pkh,
  p2sh,
  tex,
  sapling,
  orchard,
  unified;

  factory ZcashAddressReceiverType.fromJson(String value) => switch (value) {
    'unknown' => ZcashAddressReceiverType.unknown,
    'sprout' => ZcashAddressReceiverType.sprout,
    'p2pkh' => ZcashAddressReceiverType.p2pkh,
    'p2sh' => ZcashAddressReceiverType.p2sh,
    'tex' => ZcashAddressReceiverType.tex,
    'sapling' => ZcashAddressReceiverType.sapling,
    'orchard' => ZcashAddressReceiverType.orchard,
    'unified' => ZcashAddressReceiverType.unified,
    _ => throw FormatException('Unknown Zcash address receiver type: $value'),
  };
}

enum ZcashAddressPool {
  unknown,
  sprout,
  transparent,
  sapling,
  orchard,
  mixed;

  factory ZcashAddressPool.fromJson(String value) => switch (value) {
    'unknown' => ZcashAddressPool.unknown,
    'sprout' => ZcashAddressPool.sprout,
    'transparent' => ZcashAddressPool.transparent,
    'sapling' => ZcashAddressPool.sapling,
    'orchard' => ZcashAddressPool.orchard,
    'mixed' => ZcashAddressPool.mixed,
    _ => throw FormatException('Unknown Zcash address pool: $value'),
  };
}

class ZcashAddressReceiverPresence {
  final bool orchard;
  final bool sapling;
  final bool transparent;

  const ZcashAddressReceiverPresence({
    required this.orchard,
    required this.sapling,
    required this.transparent,
  });

  factory ZcashAddressReceiverPresence.fromJson(Map<String, dynamic> json) =>
      ZcashAddressReceiverPresence(
        orchard: json['orchard'] as bool,
        sapling: json['sapling'] as bool,
        transparent: json['transparent'] as bool,
      );

  Map<String, Object?> toJson() => {
    'orchard': orchard,
    'sapling': sapling,
    'transparent': transparent,
  };
}

/// What an address is, as the native library reads it.
class ZcashAddressMetadata {
  final ZcashAddressNetwork network;
  final ZcashAddressReceiverType receiverType;
  final ZcashAddressPool pool;
  final ZcashAddressReceiverPresence receivers;

  /// ZIP 316 Revision 2 expiry; the wallet database refuses to pay past it.
  final int? expiryHeight;

  /// Unix seconds.
  final int? expiryTime;

  const ZcashAddressMetadata({
    required this.network,
    required this.receiverType,
    required this.pool,
    required this.receivers,
    this.expiryHeight,
    this.expiryTime,
  });

  factory ZcashAddressMetadata.fromJson(Map<String, dynamic> json) {
    final receivers = json['receivers'];
    if (receivers is! Map) {
      throw const FormatException('Address metadata missing receivers object');
    }

    return ZcashAddressMetadata(
      network: ZcashAddressNetwork.fromJson(json['network'] as String),
      receiverType: ZcashAddressReceiverType.fromJson(
        json['receiver_type'] as String,
      ),
      pool: ZcashAddressPool.fromJson(json['pool'] as String),
      receivers: ZcashAddressReceiverPresence.fromJson(
        receivers.cast<String, dynamic>(),
      ),
      expiryHeight: (json['expiry_height'] as num?)?.toInt(),
      expiryTime: (json['expiry_time'] as num?)?.toInt(),
    );
  }

  Map<String, Object?> toJson() => {
    'network': network.name,
    'receiver_type': receiverType.name,
    'pool': pool.name,
    'receivers': receivers.toJson(),
    'expiry_height': expiryHeight,
    'expiry_time': expiryTime,
  };
}

class ZcashUnifiedAddressReceiver {
  final ZcashAddressReceiverType kind;

  /// The standalone encoding of this receiver, when one exists. Orchard
  /// receivers intentionally remain inside their Unified Address because
  /// Ironwood uses the Orchard receiver and Unified Address encoding.
  final String? address;

  const ZcashUnifiedAddressReceiver({required this.kind, this.address});

  factory ZcashUnifiedAddressReceiver.fromJson(Map<String, dynamic> json) =>
      ZcashUnifiedAddressReceiver(
        kind: ZcashAddressReceiverType.fromJson(json['kind'] as String),
        address: json['address'] as String?,
      );
}

/// The receivers of a Unified Address that a wallet can pay.
class ZcashUnifiedAddressReceiverInventory {
  final ZcashAddressNetwork network;
  final List<ZcashUnifiedAddressReceiver> receivers;

  const ZcashUnifiedAddressReceiverInventory({
    required this.network,
    required this.receivers,
  });
}

class AddressBalance {
  final int zatoshis;
  final int? received;

  const AddressBalance({required this.zatoshis, this.received});

  factory AddressBalance.fromJson(Map<String, dynamic> json) => AddressBalance(
    zatoshis: (json['balance'] as num).toInt(),
    received: json['received'] != null
        ? (json['received'] as num).toInt()
        : null,
  );

  double get zec => zatoshis / 1e8;

  @override
  String toString() => 'AddressBalance($zatoshis zatoshis / $zec ZEC)';
}

class AddressUtxo {
  final String address;
  final String txid;
  final int outputIndex;
  final String script;
  final int satoshis;
  final int height;

  const AddressUtxo({
    required this.address,
    required this.txid,
    required this.outputIndex,
    required this.script,
    required this.satoshis,
    required this.height,
  });

  factory AddressUtxo.fromJson(Map<String, dynamic> json) => AddressUtxo(
    address: json['address'] as String,
    txid: json['txid'] as String,
    outputIndex: (json['outputIndex'] as num).toInt(),
    script: json['script'] as String,
    satoshis: (json['satoshis'] as num).toInt(),
    height: (json['height'] as num).toInt(),
  );

  double get zec => satoshis / 1e8;

  @override
  String toString() =>
      'AddressUtxo(txid: $txid, index: $outputIndex, $satoshis zatoshis)';
}
