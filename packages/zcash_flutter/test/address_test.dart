@TestOn('vm')
library;

import 'dart:typed_data';

import 'package:test/test.dart';
import 'package:zcash_flutter/zcash_flutter.dart';

const _p2pkh = 't1JEqX7n7BoFB9YXmjrJdYE6iEQsDG4iECM';
const _p2sh = 't3KCn5Vnmu49zQ967TmLc1uxVMzumyMyaAx';
const _tex = 'tex1qszqgpqyqszqgpqyqszqgpqyqszqgpqyqjdl25';
const _sapling =
    'zs1zt3mq96vp65l8ch54r78nc50ml68qsyg3pkteq8pn8sfgzakhgw4vqn6px5w08hrf2uzuam5kmj';
const _sprout =
    'zc8tAr5uL71XnUUbbbvTeTqV2FqXzTicgSMN2znQz8ZJ3Sd8maUQ6TjKxxUSKHSdJHnMbgRbj67J4kcUnbECMKJZiDYkt19';

// Unified Addresses, named by revision and receivers.
const _r0OrchardSaplingP2pkh =
    'u1s5yraadz759vtu7wvcxm0hnga04yx6h4eajtwfhzp0uzzhc2jmkk5mvn0jnkupzvf5mckecdrd2eahhx9cljprgvwlpvepsa9myl9x7vlttdl6m7w6j6hl3mv869cf8ayeqlvplqzvqnlyreat35nhyrx7ynf3v6ttdezg4nscw6llgc7a03a68r5f4m7kesj8zcunwq5pny7m8ctzv';
const _r0SaplingP2pkh =
    'u1wysreyvq3cj9l0yd025eqadw5n80z96rhr532gsu7duhq00fazk7445raf4ptrwdsr202cjhfne7r56n5jvex7hfg779uejtpq6q6gnytmvgmf4epxhetr2ls6gjknxj3dmacf2eyh0';
const _r2OrchardP2pkh =
    'tu15vk2d5wk8pdpuygf850qc28l3cl0yjp6nanz5vd3l9p29gavj3fqqmkvmrgtfee7djlmxx29p9ax7za7dg2vs5hvmfkepcwp4jqk4zuahlgyhzz6nlp8lhtq9jdzcx2js0k3qne9jur';
const _r2P2pkh =
    'tu1883587gjaqg329s6evrpmehgsr6twkzlzjlpr8g0t89jfss6kgnn2z9wcl5cc0v7lgt';
const _r2P2sh =
    'tu1v4h2m92qg5y39st4wprd76ttwlr9j3wz2fy9j39k7d5teh8w3wh74zwsvct8gyvq0v5';
// Expires at height 3600000 and Unix time 1900000000.
const _r2P2pkhExpiry =
    'tu1ard42t2d9l9485acwvvxyhmlkhvdwajn6k3l7z45qw39ya99z66mad2qw9d82j6fsnd3h5j24zuyuj7eak4aasskeah0k';
// A post-quantum P2SH receiver, which no payment of this wallet can reach.
const _r2PostQuantum =
    'tu1la6e3y5k7aqpz47jweht0xqs5lxxacjyc7afz4r2lkmh0vug63ufv3tg2ppcm4ugj233kf6r06tl2j6afu62mqcm';

const _regtestP2pkh = 'tmA5aqxGWaTkgHnjDQacNPtmTqPx2jiuwSo';
const _regtestTex = 'texregtest1qszqgpqyqszqgpqyqszqgpqyqszqgpqyn2zhqm';
const _regtestR2OrchardP2pkh =
    'turegtest1sjp8e03rte5r6dy68nd7zm3k25jwwd2m2jp07eq02ags509rp4nhs4hzyq4w0e2w0djm7p4ta4e5ptrf8nwvvfz7y7k9tn2fuva66sma4x4mlwt30gq27jezle3srf4jw0l2wp9llp3';

class _CountingBindings implements ZcashFfiBindings {
  int calls = 0;
  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);

  @override
  String decodeAddress(String addr, String network) {
    calls++;
    return ZcashFfiBindings.instance.decodeAddress(addr, network);
  }
}

ProposalOutput _route(
  String address, {
  ZcashNetwork network = ZcashNetwork.mainnet,
  Uint8List? memo,
  int targetHeight = 3500000,
  ZcashFfiBindings? bindings,
}) {
  final (:metadata, :inventory) = decodePaymentAddress(
    address: address,
    network: network,
    bindings: bindings,
  );
  return resolveProposalOutput(
    recipient: ProposalRecipient(
      address: address,
      amountZatoshis: 1,
      memo: memo,
    ),
    address: metadata,
    unifiedReceivers: inventory,
    network: metadata.network,
    targetHeight: targetHeight,
    transactionExpiryHeight: targetHeight + 40,
    currentUnixTime: 1800000000,
  );
}

Matcher _refuses(ProposalRoutingRefusal refusal) => throwsA(
  isA<ProposalRoutingException>().having((e) => e.refusal, 'refusal', refusal),
);

void main() {
  test('payment routing decodes each recipient once', () {
    for (final address in [_p2pkh, _r0OrchardSaplingP2pkh, _r2P2pkhExpiry]) {
      final bindings = _CountingBindings();
      _route(address, bindings: bindings);
      expect(bindings.calls, 1);
    }
  });

  test(
    'a payment goes to the best receiver, with a memo if that takes one',
    () {
      for (final (address, pool, receiver) in [
        (_p2pkh, ProposalOutputPool.transparent, _p2pkh),
        (_p2sh, ProposalOutputPool.transparent, _p2sh),
        (_sapling, ProposalOutputPool.sapling, _sapling),
        (
          _r0OrchardSaplingP2pkh,
          ProposalOutputPool.ironwood,
          _r0OrchardSaplingP2pkh,
        ),
        (_r0SaplingP2pkh, ProposalOutputPool.sapling, _sapling),
        (_r2OrchardP2pkh, ProposalOutputPool.ironwood, _r2OrchardP2pkh),
        (_r2P2pkh, ProposalOutputPool.transparent, _p2pkh),
        (_r2P2sh, ProposalOutputPool.transparent, _p2sh),
        (_r2P2pkhExpiry, ProposalOutputPool.transparent, _p2pkh),
      ]) {
        final output = _route(address);
        expect(output.actualOutputPool, pool, reason: address);
        expect(output.receiverAddress, receiver);
        expect(output.encodedAddress, address);

        final memo = Uint8List.fromList([0x61]);
        if (pool == ProposalOutputPool.transparent) {
          expect(
            () => _route(address, memo: memo),
            _refuses(ProposalRoutingRefusal.transparentMemo),
          );
        } else {
          expect(_route(address, memo: memo).memo, memo);
        }
      }
    },
  );

  test('an address that this wallet cannot pay is refused', () {
    expect(
      () => _route(_tex),
      _refuses(ProposalRoutingRefusal.texRequiresTwoTransactions),
    );
    expect(
      () => _route(_r2PostQuantum),
      _refuses(ProposalRoutingRefusal.noSupportedReceiver),
    );
    expect(
      () => _route(_r2P2pkhExpiry, targetHeight: 3600002),
      _refuses(ProposalRoutingRefusal.expired),
    );
    expect(isValidAddress(_sprout, ZcashNetwork.mainnet), isFalse);
  });

  test('an address is valid on its network, and testnet t-addresses on '
      'regtest', () {
    for (final (address, networks) in [
      (_p2pkh, [ZcashNetwork.mainnet]),
      (_tex, [ZcashNetwork.mainnet]),
      (_r2P2pkh, [ZcashNetwork.mainnet]),
      (_regtestP2pkh, [ZcashNetwork.testnet, ZcashNetwork.regtest]),
      (_regtestTex, [ZcashNetwork.regtest]),
      (_regtestR2OrchardP2pkh, [ZcashNetwork.regtest]),
    ]) {
      expect(
        ZcashNetwork.values.where((on) => isValidAddress(address, on)),
        networks,
        reason: address,
      );
    }
  });

  test('a bech32 address may be in upper case, and not in mixed case', () {
    for (final address in [_tex, _sapling, _r2OrchardP2pkh]) {
      final upper = address.toUpperCase();
      expect(isValidAddress(upper, ZcashNetwork.mainnet), isTrue);
      final mixed = upper[0] + address.substring(1);
      expect(isValidAddress(mixed, ZcashNetwork.mainnet), isFalse);
    }
    expect(isValidAddress(_p2pkh.toUpperCase(), ZcashNetwork.mainnet), isFalse);
  });

  test('a broken checksum and what follows a NUL are not ignored', () {
    for (final address in [_p2pkh, _tex, _sapling, _r2OrchardP2pkh]) {
      final last = address.endsWith('q') ? 'p' : 'q';
      final broken = address.substring(0, address.length - 1) + last;
      expect(isValidAddress(broken, ZcashNetwork.mainnet), isFalse);
      expect(isValidAddress('$address\x00', ZcashNetwork.mainnet), isFalse);
      expect(
        () =>
            zcashNativeDecodeAddress(address: '$address\x00', network: 'main'),
        throwsFormatException,
      );
    }
  });
}
