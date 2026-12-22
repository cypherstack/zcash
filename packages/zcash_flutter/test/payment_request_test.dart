@TestOn('vm')
library;

import 'dart:convert';

import 'package:test/test.dart';
import 'package:zcash_flutter/zcash_flutter.dart';

const _transparent = 't1PKtYdJJHhc3Pxowmznkg7vdTwnhEsCvR4';
const _unified =
    'u1qpatys4zruk99pg59gcscrt7y6akvl9vrhcfyhm9yxvxz7h87q6n8cgrzzpe9zru68uq39'
    'uhmlpp5uefxu0su5uqyqfe5zp3tycn0ecl';

void main() {
  test('a request gives each payment with what it asks', () {
    final payments = parseZcashUri(
      'ZCASH:?address=$_unified&amount=1.5&memo=VGhhbmsgeW91&label=a%20b'
      '&message=%C3%BC&address.1=$_transparent&amount.1=20999999.99999999',
    )!.payments;

    expect(payments, hasLength(2));
    expect(payments[0].address, _unified);
    expect(payments[0].amountZatoshis, BigInt.from(150000000));
    expect(utf8.decode(payments[0].memo!), 'Thank you');
    expect(payments[0].label, 'a b');
    expect(payments[0].message, '\u00fc');
    expect(payments[1].address, _transparent);
    expect(payments[1].amountZatoshis, BigInt.parse('2099999999999999'));
    expect(payments[1].memo, isNull);
    expect(payments[1].label, isNull);
    expect(payments[1].message, isNull);
  });

  test('an address alone asks for no amount', () {
    final payment = parseZcashUri('zcash:$_unified')!.payments.single;
    expect(payment.address, _unified);
    expect(payment.amountZatoshis, isNull);
  });

  test('what is not a valid request is null', () {
    for (final uri in [
      '',
      'zcash:',
      'bitcoin:$_transparent',
      'zcash:$_transparent?memo=SGk',
      'zcash:$_unified?req-new=1',
      'zcash:$_unified\x00?amount=1',
      'zcash:$_unified?amount=1\x00',
      'zcash:${_unified}x',
    ]) {
      expect(parseZcashUri(uri), isNull, reason: jsonEncode(uri));
    }
  });
}
