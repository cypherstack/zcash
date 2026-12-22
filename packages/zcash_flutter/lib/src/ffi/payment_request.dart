import 'dart:convert';
import 'dart:typed_data';

import 'native_result.dart';
import 'zcash_ffi_bindings.dart';

/// One payment of a ZIP 321 payment request.
class ZcashPaymentTarget {
  const ZcashPaymentTarget({
    required this.address,
    this.amountZatoshis,
    this.memo,
    this.label,
    this.message,
  });

  final String address;
  final BigInt? amountZatoshis;

  /// The memo without the zeros that pad it to 512 bytes.
  final Uint8List? memo;
  final String? label;
  final String? message;
}

/// A ZIP 321 payment request. It has at least one payment.
class ZcashPaymentRequest {
  const ZcashPaymentRequest({required this.payments});

  final List<ZcashPaymentTarget> payments;
}

/// The payment request of [uri], as librustzcash's `zip321` reads it, or null
/// when it is not a valid one or needs a parameter that `zip321` does not know.
ZcashPaymentRequest? parseZcashUri(String uri, {ZcashFfiBindings? bindings}) {
  // The native string would end there.
  if (uri.contains('\x00')) return null;
  final json = parseNativeJsonObject(
    (bindings ?? ZcashFfiBindings.instance).readPaymentRequest(uri),
    context: 'read_payment_request',
    redactSensitive: [uri],
  );
  final payments = json['payments'] as List<Object?>?;
  if (payments == null) return null;
  return ZcashPaymentRequest(
    payments: [
      for (final payment in payments.cast<Map<String, Object?>>())
        ZcashPaymentTarget(
          address: payment['address']! as String,
          amountZatoshis: switch (payment['amount']) {
            final int amount => BigInt.from(amount),
            _ => null,
          },
          memo: switch (payment['memo']) {
            final String memo => base64Url.decode(base64Url.normalize(memo)),
            _ => null,
          },
          label: payment['label'] as String?,
          message: payment['message'] as String?,
        ),
    ],
  );
}
