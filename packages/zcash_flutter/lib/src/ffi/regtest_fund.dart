import 'dart:convert';

import 'package:zcash/zcash.dart';

import 'native_result.dart';
import 'zcash_ffi_bindings.dart';

/// A transaction from [fundRegtestWallet], ready to send.
typedef RegtestFunding = ({
  String transactionHex,
  String txid,
  int feeZatoshis,
  int valueZatoshis,
});

/// Spends all of the mined [coins] to the Orchard receiver of
/// [unifiedAddress], less the ZIP 317 fee, so that a live test has a shielded
/// note. Only regtest has this; a wallet spends through its database.
///
/// The note is an Orchard one below [nu63ActivationHeight] and an Ironwood one
/// from there on. [treeHex] is that pool's commitment tree at the block below
/// [targetHeight], empty while the pool has no notes. The coins must all pay
/// the external transparent address [childIndex] of the first account of
/// [seedHex].
RegtestFunding fundRegtestWallet({
  required String seedHex,
  required int childIndex,
  required Iterable<AddressUtxo> coins,
  required String unifiedAddress,
  required String treeHex,
  required int targetHeight,
  required int nu63ActivationHeight,
  ZcashFfiBindings? bindings,
}) {
  final spent = coins.toList();
  final json = parseNativeJsonObject(
    (bindings ?? ZcashFfiBindings.instance).fundRegtestWallet(
      jsonEncode({
        'seed': seedHex,
        'child_index': childIndex,
        'address': unifiedAddress,
        'tree': treeHex,
        'target_height': targetHeight,
        'nu63_activation_height': nu63ActivationHeight,
        'coins': [
          for (final coin in spent)
            {
              'txid': coin.txid,
              'vout': coin.outputIndex,
              'value_zatoshis': coin.satoshis,
            },
        ],
      }),
    ),
    context: 'fund_regtest_wallet/DynamicLibrary',
    redactSensitive: [seedHex],
  );
  final fee = json['fee_zatoshis']! as int;
  return (
    transactionHex: json['transaction']! as String,
    txid: json['txid']! as String,
    feeZatoshis: fee,
    valueZatoshis: spent.fold(0, (sum, coin) => sum + coin.satoshis) - fee,
  );
}
