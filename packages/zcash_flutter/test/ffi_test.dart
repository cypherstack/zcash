@TestOn('vm')
library;

import 'dart:convert';
import 'dart:io';
import 'dart:typed_data';

import 'package:test/test.dart';
import 'package:zcash_flutter/zcash_flutter.dart';

const _seed =
    '000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f'
    '202122232425262728292a2b2c2d2e2f303132333435363738393a3b3c3d3e3f';

const _expectedMainnetTAddr = 't1c8oqrzA1kYPdgVhfDNUZn3buAbk6rXxiX';
const _expectedMainnetSapling =
    'zs1zt3mq96vp65l8ch54r78nc50ml68qsyg3pkteq8pn8sfgzakhgw4vqn6px5w08hrf2uzuam5kmj';
const _expectedMainnetUa =
    'u1tcw2tuatlzdc4ncep4nef7v9h5q87jx7t4fzyj7sw5g6775u3fwkucjafgsl2dg6h3hfjtml85ggqakl5mf2c746ygk7qnp8kyhentqkcnpqwarfcceczd0drzuvtxaeak9kadkwp6sn5xpj40cwmpjcu8aqy6v8rueum0h9mvefhhfytvrq2dcwxsx4cdk7uzv99yhspftg72ut509';
// ZIP 316 Revision 2, Orchard and Sapling, expiring at height 3600000 and
// Unix time 1900000000.
const _mainnetR2UaWithExpiry =
    'zu16a535yvr5k7dkpptjhxcf3f2w5hnwxgxt9assj6c2vec3hhxyl8re3t84kt9cgjxyat37hglc772w4qawz84h0hflhfpd4lnpnvr75qvray3ufkf2jjv2hn50229j5ytzv895ke3le4xg9lwwnduvkx26tammmrp4lp770yx4zj67xd4enzt3jvzrn02f25unn6salt4nz';
const _p2pkhScriptHex = '76a914040404040404040404040404040404040404040488ac';
const _p2shScriptHex = 'a914070707070707070707070707070707070707070787';

bool get _libAvailable =>
    (Platform.environment['ZCASH_FFI_LIB'] ?? '').isNotEmpty;

void main() {
  group(
    'FFI address utilities',
    skip: _libAvailable ? false : 'ZCASH_FFI_LIB not set',
    () {
      test('deriveAddress returns correct mainnet UA', () async {
        final set = await deriveAddress(
          seedHex: _seed,
          network: ZcashNetwork.mainnet,
        );
        expect(set.ua, equals(_expectedMainnetUa));
        expect(set.saplingAddress, equals(_expectedMainnetSapling));
        expect(set.transparentAddress, equals(_expectedMainnetTAddr));
      });

      test(
        'deriveNativeTransparentSpendingKey binds the secret to its address',
        () {
          final key = deriveNativeTransparentSpendingKey(
            seedHex: _seed,
            network: ZcashNetwork.mainnet,
          );

          expect(key.address, _expectedMainnetTAddr);
          expect(key.secretKeyHex, hasLength(64));
          expect(key.accountIndex, 0);
          expect(key.childIndex, 0);
          expect(key.scope, ZcashTransparentKeyScope.external);
          expect(key.toString(), isNot(contains(key.secretKeyHex)));

          final next = deriveNativeTransparentSpendingKey(
            seedHex: _seed,
            network: ZcashNetwork.mainnet,
            childIndex: 1,
          );
          expect(next.address, isNot(key.address));
          expect(next.secretKeyHex, isNot(key.secretKeyHex));
        },
      );

      test(
        'transparent viewing keys derive public external and internal children',
        () {
          final viewing = deriveNativeViewingKeys(
            seedHex: _seed,
            network: ZcashNetwork.mainnet,
          ).transparent;

          for (final scope in ZcashTransparentKeyScope.values) {
            final address = deriveNativeTransparentAddressFromViewingKey(
              viewingKeyHex: switch (scope) {
                ZcashTransparentKeyScope.external => viewing.externalIvk!,
                ZcashTransparentKeyScope.internal => viewing.internalIvk!,
              },
              network: ZcashNetwork.mainnet,
              childIndex: 7,
              scope: scope,
            );
            final spendingKey = deriveNativeTransparentSpendingKey(
              seedHex: _seed,
              network: ZcashNetwork.mainnet,
              childIndex: 7,
              scope: scope,
            );
            try {
              expect(address, spendingKey.address);
            } finally {
              spendingKey.destroy();
            }
          }
        },
      );

      test(
        'UA exposes the exact signable transparent child on regtest',
        () async {
          final ua = await deriveAddress(
            seedHex: _seed,
            network: ZcashNetwork.regtest,
          );
          final key = deriveNativeTransparentSpendingKey(
            seedHex: _seed,
            network: ZcashNetwork.regtest,
            childIndex: ua.nextValidIndex,
          );
          try {
            expect(ua.requestedIndex, 0);
            expect(key.address, ua.transparentAddress);
            expect(key.childIndex, ua.nextValidIndex);
          } finally {
            key.destroy();
          }
          expect(() => key.secretKeyHex, throwsStateError);
        },
      );

      test('deriveNativeDiversifierSearch returns structured metadata', () {
        final ufvkRaw = ZcashFfiBindings.instance.seedToAccountUfvk(
          _seed,
          'main',
          0,
        );
        final ufvk =
            (jsonDecode(ufvkRaw) as Map<String, dynamic>)['ufvk'] as String;

        final result = deriveNativeDiversifierSearch(
          ufvk: ufvk,
          network: ZcashNetwork.mainnet,
          diversifierIndex: 1,
        );

        expect(result.requestedIndex, 1);
        expect(result.nextValidIndex, greaterThanOrEqualTo(1));
        expect(result.skippedCount, result.nextValidIndex - 1);
        expect(result.receiverPresence.orchard, isTrue);
        expect(result.receiverPresence.sapling, isTrue);
        expect(result.receiverPresence.transparent, isTrue);
        expect(result.receiverPresence.total, 3);
        expect(result.addresses.ua, startsWith('u'));
        expect(result.addresses.saplingAddress, startsWith('zs'));
        expect(result.addresses.transparentAddress, startsWith('t1'));
      });

      test(
        'deriveNativeAccountMetadata returns read-only account metadata',
        () {
          final metadata = deriveNativeAccountMetadata(
            seedHex: _seed,
            network: ZcashNetwork.mainnet,
          );

          expect(metadata.network, ZcashAddressNetwork.mainnet);
          expect(metadata.accountIndex, 0);
          expect(metadata.ufvk, startsWith('uview'));
          expect(metadata.transparentAccountXpub, startsWith('xpub'));
          expect(metadata.hasOrchard, isTrue);
          expect(metadata.hasSapling, isTrue);
          expect(metadata.hasTransparent, isTrue);
          expect(metadata.receivers.total, 3);
          expect(
            metadata.receiverKinds.map((receiver) => receiver.kind),
            containsAll([
              ZcashAddressReceiverType.orchard,
              ZcashAddressReceiverType.sapling,
              ZcashAddressReceiverType.p2pkh,
            ]),
          );
          expect(metadata.toJson().toString(), isNot(contains(_seed)));
          expect(metadata.toJson().toString(), isNot(contains('secret-')));
        },
      );

      test(
        'deriveNativeViewingKeys returns read-only viewing-key metadata',
        () {
          final keys = deriveNativeViewingKeys(
            seedHex: _seed,
            network: ZcashNetwork.mainnet,
          );

          expect(keys.network, ZcashAddressNetwork.mainnet);
          expect(keys.accountIndex, 0);
          expect(keys.hasTransparent, isTrue);
          expect(keys.hasSapling, isTrue);
          expect(keys.hasOrchard, isTrue);
          expect(keys.transparent.externalIvk, hasLength(130));
          expect(keys.transparent.internalIvk, hasLength(130));
          expect(
            keys.transparent.externalIvk,
            isNot(equals(keys.transparent.internalIvk)),
          );
          expect(keys.transparent.defaultExternalAddress, startsWith('t1'));
          expect(keys.transparent.defaultExternalIndex, 0);
          expect(keys.sapling.defaultAddress, startsWith('zs1'));
          expect(keys.toJson().toString(), isNot(contains(_seed)));
          expect(keys.toJson().toString(), isNot(contains('secret-')));
        },
      );

      test('deriveNativeViewingKeys account indices differ', () {
        final account0 = deriveNativeViewingKeys(
          seedHex: _seed,
          network: ZcashNetwork.mainnet,
        );
        final account1 = deriveNativeViewingKeys(
          seedHex: _seed,
          network: ZcashNetwork.mainnet,
          accountIndex: 1,
        );
        expect(
          account0.transparent.externalIvk,
          isNot(equals(account1.transparent.externalIvk)),
        );
        expect(
          account0.sapling.defaultAddress,
          isNot(equals(account1.sapling.defaultAddress)),
        );
      });

      test('validateNativeKey accepts valid keys and flags wrong network', () {
        final ufvkRaw = ZcashFfiBindings.instance.seedToAccountUfvk(
          _seed,
          'main',
          0,
        );
        final ufvk =
            (jsonDecode(ufvkRaw) as Map<String, dynamic>)['ufvk'] as String;

        final valid = validateNativeKey(
          key: ufvk,
          keyType: ZcashKeyType.ufvk,
          network: ZcashNetwork.mainnet,
        );
        expect(valid.valid, isTrue);
        expect(valid.keyType, ZcashKeyType.ufvk);
        expect(valid.network, ZcashAddressNetwork.mainnet);
        expect(valid.components!.sapling, isTrue);

        final wrongNetwork = validateNativeKey(
          key: ufvk,
          keyType: ZcashKeyType.ufvk,
          network: ZcashNetwork.testnet,
        );
        expect(wrongNetwork.valid, isFalse);
        expect(wrongNetwork.reason, ZcashKeyValidationReason.wrongNetwork);

        final xpub = deriveNativeAccountMetadata(
          seedHex: _seed,
          network: ZcashNetwork.mainnet,
        ).transparentAccountXpub!;
        final xpubValid = validateNativeKey(
          key: xpub,
          keyType: ZcashKeyType.transparentXpub,
          network: ZcashNetwork.mainnet,
        );
        expect(xpubValid.valid, isTrue);
      });

      test('validateNativeKey reports invalid for garbage without echo', () {
        const garbage = 'uview-garbage-with-user-input';
        final result = validateNativeKey(
          key: garbage,
          keyType: ZcashKeyType.ufvk,
          network: ZcashNetwork.mainnet,
        );
        expect(result.valid, isFalse);
        expect(result.reason, ZcashKeyValidationReason.invalid);
        expect(result.toJson().toString(), isNot(contains(garbage)));
      });

      test('deriveTransparentAddress child 0 matches expected', () async {
        final addr = await deriveTransparentAddress(
          seedHex: _seed,
          network: ZcashNetwork.mainnet,
        );
        expect(addr, equals(_expectedMainnetTAddr));
      });

      test('deriveTransparentAddress child 1 and 2 differ', () async {
        final a0 = await deriveTransparentAddress(
          seedHex: _seed,
          network: ZcashNetwork.mainnet,
          childIndex: 0,
        );
        final a1 = await deriveTransparentAddress(
          seedHex: _seed,
          network: ZcashNetwork.mainnet,
          childIndex: 1,
        );
        final a2 = await deriveTransparentAddress(
          seedHex: _seed,
          network: ZcashNetwork.mainnet,
          childIndex: 2,
        );
        expect(a0, isNot(equals(a1)));
        expect(a1, isNot(equals(a2)));
      });

      test('classifyAddress transparent', () {
        expect(classifyAddress(_expectedMainnetTAddr), AddressType.transparent);
      });

      test('classifyAddress sapling', () {
        expect(classifyAddress(_expectedMainnetSapling), AddressType.sapling);
      });

      test('classifyAddress unified', () {
        expect(classifyAddress(_expectedMainnetUa), AddressType.unified);
      });

      test('classifyAddress unknown for garbage', () {
        expect(classifyAddress('notanaddress'), AddressType.unknown);
      });

      test('isValidAddress mainnet transparent', () {
        expect(
          isValidAddress(_expectedMainnetTAddr, ZcashNetwork.mainnet),
          isTrue,
        );
      });

      test('decodeNativeAddress returns structured transparent metadata', () {
        final metadata = decodeNativeAddress(
          address: _expectedMainnetTAddr,
          network: ZcashNetwork.mainnet,
        );

        expect(metadata.network, ZcashAddressNetwork.mainnet);
        expect(metadata.receiverType, ZcashAddressReceiverType.p2pkh);
        expect(metadata.pool, ZcashAddressPool.transparent);
        expect(metadata.receivers.transparent, isTrue);
        expect(metadata.receivers.transparentKind, 'p2pkh');
        expect(metadata.receivers.total, 1);
      });

      test('decodeNativeAddress returns structured unified metadata', () {
        final metadata = decodeNativeAddress(
          address: _expectedMainnetUa,
          network: ZcashNetwork.mainnet,
        );

        expect(metadata.network, ZcashAddressNetwork.mainnet);
        expect(metadata.receiverType, ZcashAddressReceiverType.unified);
        expect(metadata.pool, ZcashAddressPool.mixed);
        expect(metadata.receivers.orchard, isTrue);
        expect(metadata.receivers.sapling, isTrue);
        expect(metadata.receivers.transparent, isTrue);
        expect(metadata.receivers.total, 3);
      });

      test('decodeNativeAddress reports Revision 2 expiry metadata', () {
        final r0 = decodeNativeAddress(
          address: _expectedMainnetUa,
          network: ZcashNetwork.mainnet,
        );
        expect(r0.unifiedRevision, 'r0');
        expect(r0.expiryHeight, isNull);
        expect(r0.expiryTime, isNull);

        final r2 = decodeNativeAddress(
          address: _mainnetR2UaWithExpiry,
          network: ZcashNetwork.mainnet,
        );
        expect(r2.unifiedRevision, 'r2');
        expect(r2.expiryHeight, 3600000);
        expect(r2.expiryTime, 1900000000);
        expect(r2.receivers.total, 2);

        final inventory = inventoryUnifiedAddressReceivers(
          address: _mainnetR2UaWithExpiry,
          network: ZcashNetwork.mainnet,
        );
        expect(inventory.unifiedRevision, 'r2');
        expect(inventory.expiryHeight, 3600000);
        expect(inventory.receiverCount, 2);
      });

      test('inventoryUnifiedAddressReceivers returns receiver kinds', () {
        final inventory = inventoryUnifiedAddressReceivers(
          address: _expectedMainnetUa,
          network: ZcashNetwork.mainnet,
        );

        expect(inventory.network, ZcashAddressNetwork.mainnet);
        expect(inventory.receiverCount, 3);
        expect(inventory.counts.orchard, 1);
        expect(inventory.counts.sapling, 1);
        expect(inventory.counts.transparent, 1);
        expect(inventory.counts.p2pkh, 1);
        expect(inventory.counts.unknown, 0);
        expect(
          inventory.receivers.map((receiver) => receiver.kind),
          containsAll([
            ZcashAddressReceiverType.orchard,
            ZcashAddressReceiverType.sapling,
            ZcashAddressReceiverType.p2pkh,
          ]),
        );
      });

      test('classifyNativeTransparentAddress returns p2pkh metadata', () {
        final classification = classifyNativeTransparentAddress(
          address: _expectedMainnetTAddr,
          network: ZcashNetwork.mainnet,
        );

        expect(classification.network, ZcashAddressNetwork.mainnet);
        expect(
          classification.inputType,
          ZcashTransparentClassificationInput.address,
        );
        expect(classification.kind, ZcashTransparentClassificationKind.p2pkh);
        expect(classification.pool, ZcashAddressPool.transparent);
        expect(classification.standard, isTrue);
        expect(classification.transparent, isTrue);
        expect(classification.scriptSize, 25);
      });

      test(
        'classifyNativeTransparentScript returns p2pkh and p2sh metadata',
        () {
          final p2pkh = classifyNativeTransparentScript(
            scriptHex: _p2pkhScriptHex,
          );
          expect(p2pkh.network, isNull);
          expect(p2pkh.inputType, ZcashTransparentClassificationInput.script);
          expect(p2pkh.kind, ZcashTransparentClassificationKind.p2pkh);
          expect(p2pkh.pool, ZcashAddressPool.transparent);
          expect(p2pkh.standard, isTrue);
          expect(p2pkh.scriptSize, 25);

          final p2sh = classifyNativeTransparentScript(
            scriptHex: _p2shScriptHex,
          );
          expect(p2sh.kind, ZcashTransparentClassificationKind.p2sh);
          expect(p2sh.scriptSize, 23);
        },
      );

      test('classifyNativeTransparentScript reports non-standard scripts', () {
        final classification = classifyNativeTransparentScript(scriptHex: '6a');

        expect(
          classification.kind,
          ZcashTransparentClassificationKind.nonStandard,
        );
        expect(classification.pool, ZcashAddressPool.unknown);
        expect(classification.standard, isFalse);
        expect(classification.transparent, isFalse);
        expect(classification.scriptSize, 1);
      });

      test(
        'inventoryUnifiedAddressReceivers rejects non-UA without address echo',
        () {
          expect(
            () => inventoryUnifiedAddressReceivers(
              address: _expectedMainnetSapling,
              network: ZcashNetwork.mainnet,
            ),
            throwsA(
              isA<StateError>().having(
                (error) => error.message,
                'message',
                allOf(
                  contains('not_unified_address'),
                  isNot(contains(_expectedMainnetSapling)),
                ),
              ),
            ),
          );
        },
      );

      test(
        'classifyNativeTransparentAddress rejects wrong network without echo',
        () {
          expect(
            () => classifyNativeTransparentAddress(
              address: _expectedMainnetTAddr,
              network: ZcashNetwork.testnet,
            ),
            throwsA(
              isA<StateError>().having(
                (error) => error.message,
                'message',
                allOf(
                  contains('wrong_network'),
                  isNot(contains(_expectedMainnetTAddr)),
                ),
              ),
            ),
          );
        },
      );

      test(
        'classifyNativeTransparentScript rejects malformed hex without echo',
        () {
          const scriptHex = 'not-hex-user-input';

          expect(
            () => classifyNativeTransparentScript(scriptHex: scriptHex),
            throwsA(
              isA<StateError>().having(
                (error) => error.message,
                'message',
                allOf(contains('invalid_hex'), isNot(contains(scriptHex))),
              ),
            ),
          );
        },
      );

      test('nativeNetworkConstants returns mainnet consensus constants', () {
        final constants = nativeNetworkConstants(network: 'main');

        expect(constants.network, ZcashConsensusNetwork.mainnet);
        expect(constants.coinType, 133);
        expect(constants.zatoshisPerZec, 100000000);
        expect(constants.maxMoneyZatoshis, 2100000000000000);
        expect(constants.coinbaseMaturityBlocks, 100);
        expect(constants.addressPrefixes.saplingPaymentAddressHrp, 'zs');
        expect(constants.addressPrefixes.unifiedAddressHrp, 'u');
        expect(constants.addressPrefixes.transparentPubkeyAddressB58Prefix, [
          0x1c,
          0xb8,
        ]);
        expect(constants.activationByName('Sapling')?.activationHeight, 419200);
        expect(constants.activationByName('Sapling')?.branchId, '76b809bb');
        expect(constants.activationByName('Nu6.2')?.activationHeight, 3364600);
        expect(constants.activationByName('Nu6.2')?.branchId, '5437f330');
        expect(constants.activationByName('Nu6.3')?.activationHeight, 3428143);
        expect(constants.activationByName('Nu6.3')?.branchId, '37a5165b');
        expect(constants.activationByName('Nu7')?.activationHeight, 3543405);
        expect(constants.activationByName('Nu7')?.branchId, '77190ad9');
      });

      test('ZIP 318 presets match the native NU6.3 and NU7 heights', () {
        for (final (network, params) in [
          ('main', Zip318Parameters.mainnet),
          ('test', Zip318Parameters.testnet),
        ]) {
          final constants = nativeNetworkConstants(network: network);
          expect(
            params.nu63ActivationHeight,
            constants.activationByName('Nu6.3')?.activationHeight,
            reason: network,
          );
          expect(
            params.nu7ActivationHeight,
            constants.activationByName('Nu7')?.activationHeight,
            reason: network,
          );
        }
      });

      test(
        'nativeNetworkConstants exposes regtest constants without schedule',
        () {
          final constants = nativeNetworkConstants(network: 'regtest');

          expect(constants.network, ZcashConsensusNetwork.regtest);
          expect(constants.coinType, 1);
          expect(
            constants.addressPrefixes.saplingPaymentAddressHrp,
            'zregtestsapling',
          );
          expect(constants.addressPrefixes.unifiedAddressHrp, 'uregtest');
          expect(constants.activationHeights, isEmpty);
        },
      );

      test(
        'nativeNetworkConstants rejects unsupported network without echo',
        () {
          const network = 'devnet-with-user-input';

          expect(
            () => nativeNetworkConstants(network: network),
            throwsA(
              isA<StateError>().having(
                (error) => error.message,
                'message',
                allOf(
                  contains('unsupported_network'),
                  isNot(contains(network)),
                ),
              ),
            ),
          );
        },
      );

      test(
        'decodeNativeAddress rejects wrong network without address echo',
        () {
          expect(
            () => decodeNativeAddress(
              address: _expectedMainnetTAddr,
              network: ZcashNetwork.testnet,
            ),
            throwsA(
              isA<StateError>().having(
                (error) => error.message,
                'message',
                allOf(
                  contains('wrong_network'),
                  isNot(contains(_expectedMainnetTAddr)),
                ),
              ),
            ),
          );
        },
      );

      test('isValidAddress testnet transparent', () async {
        final addr = await deriveTransparentAddress(
          seedHex: _seed,
          network: ZcashNetwork.testnet,
        );
        expect(isValidAddress(addr, ZcashNetwork.testnet), isTrue);
        expect(isValidAddress(addr, ZcashNetwork.mainnet), isFalse);
      });

      test('different account indices produce different UFVKs', () async {
        final set0 = await deriveAddress(
          seedHex: _seed,
          network: ZcashNetwork.mainnet,
          accountIndex: 0,
        );
        final set1 = await deriveAddress(
          seedHex: _seed,
          network: ZcashNetwork.mainnet,
          accountIndex: 1,
        );
        expect(set0.ua, isNot(equals(set1.ua)));
      });

      test('deriveNativeAccountMetadata account indices differ', () {
        final account0 = deriveNativeAccountMetadata(
          seedHex: _seed,
          network: ZcashNetwork.testnet,
          accountIndex: 0,
        );
        final account1 = deriveNativeAccountMetadata(
          seedHex: _seed,
          network: ZcashNetwork.testnet,
          accountIndex: 1,
        );

        expect(account0.network, ZcashAddressNetwork.testnet);
        expect(account1.accountIndex, 1);
        expect(account0.ufvk, isNot(equals(account1.ufvk)));
        expect(
          account0.transparentAccountXpub,
          isNot(equals(account1.transparentAccountXpub)),
        );
      });

      test(
        'deriveSaplingSpendingKey returns deterministic zcashd import key',
        () async {
          final key = await deriveSaplingSpendingKey(
            seedHex: _seed,
            network: ZcashNetwork.testnet,
          );
          final repeated = await deriveSaplingSpendingKey(
            seedHex: _seed,
            network: ZcashNetwork.testnet,
          );
          expect(key, equals(repeated));
          expect(key, startsWith('secret-extended-key-test'));
          expect(key, isNot(contains(_seed)));
        },
      );

      test('seedToSaplingSpendingKey returns sanitized JSON errors', () {
        final raw = ZcashFfiBindings.instance.seedToSaplingSpendingKey(
          '000102',
          'test',
          0,
        );
        final decoded = jsonDecode(raw) as Map<String, dynamic>;
        expect(decoded['error'], contains('seed must be at least 32 bytes'));
        expect(raw, isNot(contains('000102')));
      });

      test('seedToAccountMetadata returns sanitized JSON errors', () {
        final raw = ZcashFfiBindings.instance.seedToAccountMetadata(
          '000102',
          'test',
          0,
        );
        final decoded = jsonDecode(raw) as Map<String, dynamic>;
        expect(decoded['category'], 'invalid_seed');
        expect(decoded['error'], contains('seed must be at least 32 bytes'));
        expect(raw, isNot(contains('000102')));
      });

      test('deriveNativeDiversifierSearch rejects out-of-range index', () {
        expect(
          () => deriveNativeDiversifierSearch(
            ufvk: 'uviewtest-secret-that-must-not-leak',
            network: ZcashNetwork.testnet,
            diversifierIndex: -1,
          ),
          throwsRangeError,
        );
        expect(
          () => deriveNativeDiversifierSearch(
            ufvk: 'uviewtest-secret-that-must-not-leak',
            network: ZcashNetwork.testnet,
            diversifierIndex: 0x100000000,
          ),
          throwsRangeError,
        );
      });

      test('different diversifier indices produce different UAs', () async {
        final set0 = await deriveAddress(
          seedHex: _seed,
          network: ZcashNetwork.mainnet,
          diversifierIndex: 0,
        );
        final set1 = await deriveAddress(
          seedHex: _seed,
          network: ZcashNetwork.mainnet,
          diversifierIndex: 1,
        );
        expect(set0.ua, isNot(equals(set1.ua)));
      });
    },
  );

  group(
    'FFI bindings version',
    skip: _libAvailable ? false : 'ZCASH_FFI_LIB not set',
    () {
      test('version is semver', () {
        final v = ZcashFfiBindings.instance.version();
        expect(v, matches(RegExp(r'^\d+\.\d+\.\d+')));
      });
    },
  );

  group(
    'FFI Equihash solver',
    skip: _libAvailable ? false : 'ZCASH_FFI_LIB not set',
    () {
      test('solveEquihash returns 32-byte nonce and 1344-byte solution', () {
        final header = Uint8List.fromList(List<int>.generate(108, (i) => i));
        final result = solveEquihash(header);
        expect(result.nonce, hasLength(32));
        expect(result.solution, hasLength(1344));
      });
    },
  );

  group(
    'FFI memo read (not gated)',
    skip: _libAvailable ? false : 'ZCASH_FFI_LIB not set',
    () {
      String ufvk() => deriveNativeAccountMetadata(
        seedHex: _seed,
        network: ZcashNetwork.testnet,
      ).ufvk;

      test(
        'an output that is not this wallet\'s reads as null, not an error',
        () {
          final memo = readNativeNoteMemo(
            network: ZcashNetwork.testnet,
            transactionHex: _v5TransparentTxHex,
            pool: ZcashMemoPool.sapling,
            outputIndex: 0,
            ufvk: ufvk(),
          );

          expect(memo, isNull);
        },
      );

      test('every pool answers the same way, separately', () {
        for (final pool in ZcashMemoPool.values) {
          expect(
            readNativeNoteMemo(
              network: ZcashNetwork.testnet,
              transactionHex: _v5TransparentTxHex,
              pool: pool,
              outputIndex: 0,
              ufvk: ufvk(),
            ),
            isNull,
            reason: 'a transparent transaction has no ${pool.jsonValue} output',
          );
        }
      });

      test('a malformed transaction is refused without echoing the key', () {
        final key = ufvk();
        expect(
          () => readNativeNoteMemo(
            network: ZcashNetwork.testnet,
            transactionHex: 'nothexzz',
            pool: ZcashMemoPool.sapling,
            outputIndex: 0,
            ufvk: key,
          ),
          throwsA(
            isA<StateError>().having(
              (error) => error.message,
              'message',
              allOf(contains('invalid_transaction'), isNot(contains(key))),
            ),
          ),
        );
      });

      test('a negative output index is refused before the native call', () {
        expect(
          () => readNativeNoteMemo(
            network: ZcashNetwork.testnet,
            transactionHex: _v5TransparentTxHex,
            pool: ZcashMemoPool.sapling,
            outputIndex: -1,
            ufvk: ufvk(),
          ),
          throwsArgumentError,
        );
      });

      test(
        'one read of a transaction gives what reading each output gives',
        () {
          // The crate's v6 fixture, paying "a note for you" to this seed's
          // regtest account in one of its Ironwood actions.
          final transactionHex = File(
            'native/zcash-ffi/tests/fixtures/ironwood_memo_tx.hex',
          ).readAsStringSync().trim();
          final key = deriveNativeAccountMetadata(
            seedHex: _seed,
            network: ZcashNetwork.regtest,
          ).ufvk;

          final memos = readNativeTransactionMemos(
            network: ZcashNetwork.regtest,
            transactionHex: transactionHex,
            ufvk: key,
          );

          expect(memos, hasLength(1));
          final memo = memos.single;
          expect(memo.pool, ZcashMemoPool.ironwood.jsonValue);
          expect(memo.valueZatoshis, 58000);
          expect(memo.text, 'a note for you');
          final one = readNativeNoteMemo(
            network: ZcashNetwork.regtest,
            transactionHex: transactionHex,
            pool: ZcashMemoPool.ironwood,
            outputIndex: memo.outputIndex,
            ufvk: key,
          );
          expect(one?.bytes, memo.bytes);
          expect(one?.valueZatoshis, memo.valueZatoshis);
        },
      );

      test('one read of a transaction not for this wallet gives nothing', () {
        expect(
          readNativeTransactionMemos(
            network: ZcashNetwork.testnet,
            transactionHex: _v5TransparentTxHex,
            ufvk: ufvk(),
          ),
          isEmpty,
        );
      });

      test('one read refuses a malformed transaction without the key', () {
        final key = ufvk();
        expect(
          () => readNativeTransactionMemos(
            network: ZcashNetwork.testnet,
            transactionHex: 'nothexzz',
            ufvk: key,
          ),
          throwsA(
            isA<StateError>().having(
              (error) => error.message,
              'message',
              allOf(contains('invalid_transaction'), isNot(contains(key))),
            ),
          ),
        );
      });
    },
  );

  group(
    'FFI transaction decode',
    skip: _libAvailable ? false : 'ZCASH_FFI_LIB not set',
    () {
      test('decodeNativeTransaction summarizes a v5 transparent tx', () {
        final summary = decodeNativeTransaction(
          txHex: _v5TransparentTxHex,
          network: ZcashNetwork.testnet,
        );
        expect(summary.network, ZcashAddressNetwork.testnet);
        expect(summary.version, ZcashTransactionVersion.v5);
        expect(summary.txid, equals(_v5TransparentTxid));
        expect(summary.consensusBranchId, equals('nu5'));
        expect(summary.consensusBranchIdHex, equals('c2d6d0b4'));
        expect(summary.transparent.present, isTrue);
        expect(summary.transparent.vin, 1);
        expect(summary.transparent.vout, 2);
        expect(summary.transparent.isCoinbase, isFalse);
        expect(
          summary.transparent.inputs.single.prevoutTxid,
          '0000000000000000000000000000000000000000000000000000000000000000',
        );
        expect(summary.transparent.inputs.single.prevoutIndex, 0);
        expect(summary.transparent.outputs, hasLength(2));
        expect(summary.transparent.outputs.first.outputIndex, 0);
        expect(summary.transparent.outputs.first.valueZatoshis, 1000);
        expect(summary.transparent.outputs.first.scriptHex, isEmpty);
        expect(summary.transparent.outputs.first.address, isNull);
        expect(summary.sapling.present, isFalse);
        expect(summary.orchard.present, isFalse);
        expect(summary.sprout.present, isFalse);
      });

      test('decodeNativeTransaction reports null branch for a v4 tx', () {
        final summary = decodeNativeTransaction(
          txHex: _v4EmptyTxHex,
          network: ZcashNetwork.mainnet,
        );
        expect(summary.version, ZcashTransactionVersion.v4);
        expect(summary.txid, equals(_v4EmptyTxid));
        expect(summary.consensusBranchId, isNull);
        expect(summary.consensusBranchIdHex, isNull);
      });

      test('decodeNativeTransaction rejects malformed hex without echo', () {
        const bad = 'nothexzz';
        expect(
          () => decodeNativeTransaction(
            txHex: bad,
            network: ZcashNetwork.mainnet,
          ),
          throwsA(
            isA<StateError>().having(
              (error) => error.message,
              'message',
              allOf(contains('invalid_hex'), isNot(contains(bad))),
            ),
          ),
        );
      });

      test('decodeNativeTransaction rejects garbage bytes without echo', () {
        const garbage = 'deadbeef';
        expect(
          () => decodeNativeTransaction(
            txHex: garbage,
            network: ZcashNetwork.mainnet,
          ),
          throwsA(
            isA<StateError>().having(
              (error) => error.message,
              'message',
              allOf(contains('invalid_transaction'), isNot(contains(garbage))),
            ),
          ),
        );
      });

      test('zcashNativeDecodeTransaction accepts regtest network', () {
        final summary = zcashNativeDecodeTransaction(
          txHex: _v5TransparentTxHex,
          network: 'regtest',
        );
        expect(summary.network, ZcashAddressNetwork.regtest);
        expect(summary.version, ZcashTransactionVersion.v5);
        expect(summary.transparent.vout, 2);
      });

      test('transactionTxid returns txid and v5 auth digest', () {
        final id = transactionTxid(txHex: _v5TransparentTxHex);
        expect(id.txid, equals(_v5TransparentTxid));
        expect(id.authDigest, equals(_v5TransparentAuthDigest));
      });

      test('transactionTxid reports null auth digest for a v4 tx', () {
        final id = transactionTxid(txHex: _v4EmptyTxHex);
        expect(id.txid, equals(_v4EmptyTxid));
        expect(id.authDigest, isNull);
      });

      test('zcashNativeTransactionTxid matches the DynamicLibrary path', () {
        final id = zcashNativeTransactionTxid(txHex: _v5TransparentTxHex);
        expect(id.txid, equals(_v5TransparentTxid));
        expect(id.authDigest, equals(_v5TransparentAuthDigest));
      });

      test('transactionTxid rejects malformed hex without echo', () {
        const bad = 'nothexzz';
        expect(
          () => transactionTxid(txHex: bad),
          throwsA(
            isA<StateError>().having(
              (error) => error.message,
              'message',
              allOf(contains('invalid_hex'), isNot(contains(bad))),
            ),
          ),
        );
      });
    },
  );

  group(
    'FFI transparent transaction build (experimental gate)',
    skip: _libAvailable ? false : 'ZCASH_FFI_LIB not set',
    () {
      const secretKey =
          '1111111111111111111111111111111111111111111111111111111111111111';
      final inputs = [
        TransparentBuildInput(
          txid: '22' * 32,
          vout: 0,
          valueZatoshis: 100000,
          secretKeyHex: secretKey,
        ),
      ];
      const outputs = [
        TransparentBuildOutput(
          address: 'tmEgiuT9b9XHFTGqMHQ7gK6yY6JhsKqYZ9q',
          valueZatoshis: 90000,
        ),
      ];

      test('throws without explicit experimental opt-in', () {
        expect(
          () => buildNativeTransparentTransaction(
            network: ZcashNetwork.testnet,
            targetHeight: 10,
            feeZatoshis: 10000,
            inputs: inputs,
            outputs: outputs,
          ),
          throwsA(
            isA<StateError>().having(
              (error) => error.message,
              'message',
              contains('experimental'),
            ),
          ),
        );
      });

      test(
        'default build reports feature disabled without echoing the key',
        () {
          expect(
            () => buildNativeTransparentTransaction(
              network: ZcashNetwork.testnet,
              targetHeight: 10,
              feeZatoshis: 10000,
              inputs: inputs,
              outputs: outputs,
              allowExperimentalTransparentBuild: true,
            ),
            throwsA(
              isA<StateError>().having(
                (error) => error.message,
                'message',
                allOf(
                  contains('experimental_feature_disabled'),
                  isNot(contains(secretKey)),
                ),
              ),
            ),
          );
        },
      );
    },
  );

  group(
    'FFI sapling transaction build (experimental gate)',
    skip: _libAvailable ? false : 'ZCASH_FFI_LIB not set',
    () {
      const seedHex =
          '000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f'
          '202122232425262728292a2b2c2d2e2f303132333435363738393a3b3c3d3e3f';
      const spendNotes = [SaplingBuildSpendNote(valueZatoshis: 100000)];
      const outputs = [
        SaplingBuildOutput(
          address: 'tmEgiuT9b9XHFTGqMHQ7gK6yY6JhsKqYZ9q',
          valueZatoshis: 90000,
        ),
      ];

      test('throws without explicit experimental opt-in', () {
        expect(
          () => buildNativeSaplingTransaction(
            network: ZcashNetwork.testnet,
            targetHeight: 10,
            feeZatoshis: 10000,
            seedHex: seedHex,
            spendNotes: spendNotes,
            outputs: outputs,
          ),
          throwsA(
            isA<StateError>().having(
              (error) => error.message,
              'message',
              contains('experimental'),
            ),
          ),
        );
      });

      test(
        'default build reports feature disabled without echoing the seed',
        () {
          expect(
            () => buildNativeSaplingTransaction(
              network: ZcashNetwork.testnet,
              targetHeight: 10,
              feeZatoshis: 10000,
              seedHex: seedHex,
              spendNotes: spendNotes,
              outputs: outputs,
              allowExperimentalSaplingBuild: true,
            ),
            throwsA(
              isA<StateError>().having(
                (error) => error.message,
                'message',
                allOf(
                  contains('experimental_feature_disabled'),
                  isNot(contains(seedHex)),
                ),
              ),
            ),
          );
        },
      );
    },
  );

  group(
    'FFI Ironwood transaction build (experimental gate)',
    skip: _libAvailable ? false : 'ZCASH_FFI_LIB not set',
    () {
      const secretKey =
          '1111111111111111111111111111111111111111111111111111111111111111';
      final inputs = [
        TransparentBuildInput(
          txid: '22' * 32,
          vout: 0,
          valueZatoshis: 100000,
          secretKeyHex: secretKey,
        ),
      ];
      const ironwoodOutput = IronwoodBuildOutput(
        address: 'utest1notarealaddress',
      );
      const anchor = IronwoodAnchorSource.tree('');

      // With the feature compiled in, the request passes the gate and fails
      // on the placeholder address; without it, the gate refuses it.
      String expectedRejection() =>
          nativeCapabilities().statusFor(
                NativeCapability.ironwoodTransactionBuild,
              ) ==
              CapabilityStatus.supported
          ? 'invalid_output_address'
          : 'experimental_feature_disabled';

      test('throws without explicit experimental opt-in', () {
        expect(
          () => buildNativeIronwoodTransaction(
            network: ZcashNetwork.testnet,
            targetHeight: 4134000,
            anchor: anchor,
            inputs: inputs,
            ironwoodOutput: ironwoodOutput,
          ),
          throwsA(
            isA<StateError>().having(
              (error) => error.message,
              'message',
              contains('experimental'),
            ),
          ),
        );
      });

      test('opt-in reaches the compiled gate without echoing the key', () {
        expect(
          () => buildNativeIronwoodTransaction(
            network: ZcashNetwork.testnet,
            targetHeight: 4134000,
            anchor: anchor,
            inputs: inputs,
            ironwoodOutput: ironwoodOutput,
            allowExperimentalIronwoodBuild: true,
          ),
          throwsA(
            isA<StateError>().having(
              (error) => error.message,
              'message',
              allOf(contains(expectedRejection()), isNot(contains(secretKey))),
            ),
          ),
        );
      });

      test('the fee quote is gated exactly as the build is', () {
        expect(
          () => quoteNativeIronwoodFee(
            network: ZcashNetwork.testnet,
            targetHeight: 4134000,
            anchor: anchor,
            inputs: inputs,
            ironwoodOutput: ironwoodOutput,
          ),
          throwsA(
            isA<StateError>().having(
              (error) => error.message,
              'message',
              contains('experimental'),
            ),
          ),
        );
        expect(
          () => quoteNativeIronwoodFee(
            network: ZcashNetwork.testnet,
            targetHeight: 4134000,
            anchor: anchor,
            inputs: inputs,
            ironwoodOutput: ironwoodOutput,
            allowExperimentalIronwoodBuild: true,
          ),
          throwsA(
            isA<StateError>().having(
              (error) => error.message,
              'message',
              allOf(contains(expectedRejection()), isNot(contains(secretKey))),
            ),
          ),
        );
      });
    },
  );

  group(
    'FFI Sapling notes of either scope',
    skip: _libAvailable ? false : 'ZCASH_FFI_LIB not set',
    () {
      // Two notes of _seed's regtest account in one tree: the first to its
      // change (internal) address, where Sapling change goes, the second to
      // its default address.
      final fixture =
          jsonDecode(
                File(
                  'native/zcash-ffi/tests/fixtures/sapling_notes_of_both_scopes.json',
                ).readAsStringSync(),
              )
              as Map<String, Object?>;
      final saplingAnchor = fixture['sapling_anchor']! as String;
      final ironwoodAnchor = fixture['ironwood_anchor']! as String;
      final notes = [
        for (final (index, note)
            in (fixture['notes']! as List).cast<Map<String, Object?>>().indexed)
          ZcashScannedNote(
            height: 9,
            tx: 'dd' * 32,
            output: index,
            value: note['value_zatoshis']! as int,
            pool: 'sapling',
            nullifier: note['nullifier']! as String,
            commitmentPosition: note['commitment_position']! as int,
            recipient: note['recipient']! as String,
            rseed: note['rseed']! as String,
            witness: note['witness']! as String,
          ),
      ];
      final spendParams =
          Platform.environment['ZCASH_SAPLING_SPEND_PARAMS'] ?? '';
      final outputParams =
          Platform.environment['ZCASH_SAPLING_OUTPUT_PARAMS'] ?? '';

      Future<String> accountAddress() async => (await deriveAddress(
        seedHex: _seed,
        network: ZcashNetwork.regtest,
      )).ua;

      test('a note to the internal key is quoted as one to the external '
          'key', () async {
        final address = await accountAddress();
        for (final spent in [
          [notes[0]],
          [notes[1]],
          notes,
        ]) {
          final quote = quoteNativeIronwoodFee(
            network: ZcashNetwork.regtest,
            targetHeight: 10,
            anchor: IronwoodAnchorSource.anchor(ironwoodAnchor),
            inputs: const [],
            saplingSpends: [
              for (final note in spent)
                IronwoodBuildSpendNote.fromScannedNote(
                  note,
                  anchorHex: saplingAnchor,
                ),
            ],
            ironwoodOutput: IronwoodBuildOutput(address: address),
            seedHex: _seed,
            spendParamsPath: '/nonexistent/sapling-spend.params',
            outputParamsPath: '/nonexistent/sapling-output.params',
            allowExperimentalIronwoodBuild: true,
          );
          expect(quote.saplingSpends, spent.length);
          expect(
            quote.totalInputZatoshis,
            spent.fold(0, (sum, note) => sum + note.value),
          );
        }
      });

      test(
        'a move into Ironwood spends a note of each scope',
        skip: spendParams.isEmpty || outputParams.isEmpty
            ? 'set ZCASH_SAPLING_SPEND_PARAMS and ZCASH_SAPLING_OUTPUT_PARAMS'
            : false,
        () async {
          final cache = await Directory.systemTemp.createTemp(
            'zcash-sapling-scopes-',
          );
          addTearDown(() => cache.delete(recursive: true));
          final provingParameters =
              await SaplingProvingParameterCache(cacheRoot: cache).resolve(
                source: FileSaplingParameterSource(
                  manifest: officialSaplingParameterManifestV1,
                  spendFile: File(spendParams),
                  outputFile: File(outputParams),
                ),
              );
          final address = await accountAddress();
          final output = resolveProposalOutput(
            recipient: ProposalRecipient(
              address: address,
              amountZatoshis: 120000,
            ),
            address: decodeNativeAddress(
              address: address,
              network: ZcashNetwork.regtest,
            ),
            unifiedReceivers: inventoryUnifiedAddressReceivers(
              address: address,
              network: ZcashNetwork.regtest,
            ),
            network: ZcashAddressNetwork.regtest,
            targetHeight: 10,
            transactionExpiryHeight: 50,
            currentUnixTime: 0,
          );

          final prepared = prepareNativeSaplingPayment(
            network: ZcashNetwork.regtest,
            scan: ZcashScanResult(
              scannedBlocks: 1,
              discoveredNotes: notes.length,
              totalValue: notes.fold(0, (sum, note) => sum + note.value),
              notes: notes,
              saplingAnchor: saplingAnchor,
              ironwoodAnchor: ironwoodAnchor,
            ),
            output: output,
            saplingChangeAddress: notes[0].recipient!,
            targetHeight: 10,
            expiryHeight: 50,
            provingParameters: provingParameters,
            seedHex: _seed,
            allowExperimentalIronwoodBuild: true,
            toInternalAddress: true,
          );

          expect(prepared.plan.spentNullifiers, {
            for (final note in notes) note.nullifier,
          });
          expect(prepared.transaction.saplingSpends, 2);
          expect(prepared.transaction.proofValidity, 'real');
          expect(prepared.plan.amountZatoshis, 120000);
        },
      );
    },
  );

  group('Compact-block conversion request shape (no FFI)', () {
    Map<String, Object?> decode(String json) =>
        (jsonDecode(json) as Map).cast<String, Object?>();

    test('carries the prior tree sizes a mid-chain range needs', () {
      final request = decode(
        encodeCompactBlockRequest(
          network: 'regtest',
          rawBlockHex: const ['00aa'],
          priorSaplingSize: 7,
          priorOrchardSize: 9,
          priorIronwoodSize: 3,
          regtestNu63ActivationHeight: 130,
        ),
      );
      expect(request['compact_block_version'], compactBlockRequestVersion);
      expect(request['network'], 'regtest');
      expect(request['prior_sapling_size'], 7);
      expect(request['prior_orchard_size'], 9);
      expect(request['prior_ironwood_size'], 3);
      expect(request['regtest_nu63_activation_height'], 130);
      expect(request['blocks'], ['00aa']);
    });

    test('omits the activation height when the chain is not staged', () {
      final request = decode(
        encodeCompactBlockRequest(network: 'main', rawBlockHex: const []),
      );
      expect(request.containsKey('regtest_nu63_activation_height'), isFalse);
      expect(request['prior_orchard_size'], 0);
      expect(request['blocks'], isEmpty);
    });
  });

  group('Orchard build request shape (pre-NU6.3 setup path, no FFI)', () {
    final inputs = [
      TransparentBuildInput(
        txid: '22' * 32,
        vout: 0,
        valueZatoshis: 100000,
        secretKeyHex: '11' * 32,
      ),
    ];

    Map<String, Object?> decode(String json) =>
        (jsonDecode(json) as Map).cast<String, Object?>();

    test('emits a versioned envelope with the tree as the anchor source', () {
      final request = decode(
        encodeOrchardBuildRequest(
          network: 'regtest',
          targetHeight: 10,
          anchor: const OrchardAnchorSource.tree(''),
          inputs: inputs,
          orchardOutput: const OrchardBuildOutput(address: 'uregtest1x'),
        ),
      );
      expect(request['orchard_build_version'], orchardBuildRequestVersion);
      expect(request['network'], 'regtest');
      expect(request['target_height'], 10);
      expect(request['orchard_tree'], '');
      expect(request.containsKey('orchard_anchor'), isFalse);
      expect(request.containsKey('fee_zatoshis'), isFalse);
      expect(request.containsKey('rng_seed'), isFalse);
      expect(request['orchard_output'], {'address': 'uregtest1x'});
      expect(request['outputs'], isEmpty);
    });

    test('preserves every Ironwood recipient output', () {
      final request = decode(
        encodeIronwoodBuildRequest(
          network: 'regtest',
          targetHeight: 10,
          anchor: const IronwoodAnchorSource.tree(''),
          inputs: inputs,
          ironwoodOutput: const IronwoodBuildOutput(
            address: 'uregtest1first',
            valueZatoshis: 20000,
          ),
          additionalIronwoodOutputs: const [
            IronwoodBuildOutput(
              address: 'uregtest1second',
              valueZatoshis: 30000,
              memoHex: 'abcd',
            ),
          ],
        ),
      );

      expect(request['ironwood_outputs'], [
        {'address': 'uregtest1first', 'value_zatoshis': 20000},
        {'address': 'uregtest1second', 'value_zatoshis': 30000, 'memo': 'abcd'},
      ]);
      expect(request.containsKey('ironwood_output'), isFalse);
    });

    test('emits a directly supplied anchor instead of a tree', () {
      final request = decode(
        encodeOrchardBuildRequest(
          network: 'main',
          targetHeight: 3400000,
          anchor: OrchardAnchorSource.anchor('cd' * 32),
          inputs: inputs,
          orchardOutput: const OrchardBuildOutput(address: 'u1x'),
        ),
      );
      expect(request['orchard_anchor'], 'cd' * 32);
      expect(request.containsKey('orchard_tree'), isFalse);
    });

    test('carries transparent change, an explicit value, fee, and expiry', () {
      final request = decode(
        encodeOrchardBuildRequest(
          network: 'regtest',
          targetHeight: 10,
          anchor: const OrchardAnchorSource.tree('abcd'),
          inputs: inputs,
          outputs: const [
            TransparentBuildOutput(address: 'tmchange', valueZatoshis: 30000),
          ],
          expiryHeight: 60,
          feeZatoshis: 12000,
          rngSeedHex: '0a' * 32,
          orchardOutput: OrchardBuildOutput(
            address: 'uregtest1x',
            valueZatoshis: 58000,
            memoHex: 'aabb',
            outgoingViewingKeyHex: '33' * 32,
          ),
        ),
      );
      expect(request['expiry_height'], 60);
      expect(request['fee_zatoshis'], 12000);
      expect(request['rng_seed'], '0a' * 32);
      expect(request['outputs'], [
        {'address': 'tmchange', 'value_zatoshis': 30000},
      ]);
      expect(request['orchard_output'], {
        'address': 'uregtest1x',
        'value_zatoshis': 58000,
        'memo': 'aabb',
        'outgoing_viewing_key': '33' * 32,
      });
    });

    test('carries a staged regtest activation height when one is declared', () {
      // ZIP 258 closes the pool at NU6.3; on regtest only the caller knows H.
      final request = decode(
        encodeOrchardBuildRequest(
          network: 'regtest',
          targetHeight: 50,
          anchor: const OrchardAnchorSource.tree(''),
          inputs: inputs,
          regtestNu63ActivationHeight: 100,
          orchardOutput: const OrchardBuildOutput(address: 'uregtest1x'),
        ),
      );
      expect(request['regtest_nu63_activation_height'], 100);

      final without = decode(
        encodeOrchardBuildRequest(
          network: 'regtest',
          targetHeight: 50,
          anchor: const OrchardAnchorSource.tree(''),
          inputs: inputs,
          orchardOutput: const OrchardBuildOutput(address: 'uregtest1x'),
        ),
      );
      expect(without.containsKey('regtest_nu63_activation_height'), isFalse);
    });

    test('the native-backed wrappers refuse without an explicit opt-in', () {
      expect(
        () => zcashNativeBuildOrchardTransaction(
          network: 'regtest',
          targetHeight: 10,
          anchor: const OrchardAnchorSource.tree(''),
          inputs: inputs,
          orchardOutput: const OrchardBuildOutput(address: 'uregtest1x'),
        ),
        throwsA(
          isA<StateError>().having(
            (error) => error.message,
            'message',
            allOf(
              contains('allowExperimentalOrchardBuild'),
              contains('orchard-tx-build'),
              isNot(contains('11' * 32)),
            ),
          ),
        ),
      );
    });
  });

  group('Ironwood build request shape (no FFI)', () {
    final inputs = [
      TransparentBuildInput(
        txid: '22' * 32,
        vout: 0,
        valueZatoshis: 100000,
        secretKeyHex: '11' * 32,
      ),
    ];

    Map<String, Object?> decode(String json) =>
        (jsonDecode(json) as Map).cast<String, Object?>();

    test('emits a versioned envelope with the tree as the anchor source', () {
      final request = decode(
        encodeIronwoodBuildRequest(
          network: 'regtest',
          targetHeight: 10,
          anchor: const IronwoodAnchorSource.tree('abcd'),
          inputs: inputs,
          ironwoodOutput: const IronwoodBuildOutput(address: 'uregtest1x'),
        ),
      );
      expect(request['ironwood_build_version'], ironwoodBuildRequestVersion);
      expect(request['network'], 'regtest');
      expect(request['target_height'], 10);
      expect(request['ironwood_tree'], 'abcd');
      expect(request.containsKey('ironwood_anchor'), isFalse);
      expect(request.containsKey('fee_zatoshis'), isFalse);
      expect(request.containsKey('rng_seed'), isFalse);
      expect(request['ironwood_output'], {'address': 'uregtest1x'});
      expect(request['outputs'], isEmpty);
    });

    test('asks for the internal address, and no address of its own, for an '
        'output to the internal address', () {
      final request = decode(
        encodeIronwoodBuildRequest(
          network: 'regtest',
          targetHeight: 10,
          anchor: const IronwoodAnchorSource.tree('abcd'),
          inputs: inputs,
          ironwoodOutput: const IronwoodBuildOutput.internal(
            valueZatoshis: 90000,
            memoHex: 'aa',
          ),
          seedHex: _seed,
        ),
      );
      expect(request['ironwood_output'], {
        'to_internal': true,
        'value_zatoshis': 90000,
        'memo': 'aa',
      });
      expect(const IronwoodBuildOutput.internal().isInternal, isTrue);
      expect(
        const IronwoodBuildOutput(address: 'uregtest1x').isInternal,
        isFalse,
      );
    });

    test('carries the current time only when one is given', () {
      String encode({int? currentUnixTime}) => encodeIronwoodBuildRequest(
        network: 'regtest',
        targetHeight: 10,
        anchor: const IronwoodAnchorSource.tree(''),
        inputs: inputs,
        ironwoodOutput: const IronwoodBuildOutput(address: 'uregtest1x'),
        currentUnixTime: currentUnixTime,
      );
      expect(decode(encode()).containsKey('current_unix_time'), isFalse);
      expect(
        decode(encode(currentUnixTime: 1800000000))['current_unix_time'],
        1800000000,
      );
      expect(
        decode(
          encodeOrchardBuildRequest(
            network: 'regtest',
            targetHeight: 10,
            anchor: const OrchardAnchorSource.tree(''),
            inputs: inputs,
            orchardOutput: const OrchardBuildOutput(address: 'uregtest1x'),
            currentUnixTime: 1800000000,
          ),
        )['current_unix_time'],
        1800000000,
      );
    });

    test('carries a staged regtest activation height when one is declared', () {
      final request = decode(
        encodeIronwoodBuildRequest(
          network: 'regtest',
          targetHeight: 120,
          anchor: const IronwoodAnchorSource.tree(''),
          inputs: inputs,
          regtestNu63ActivationHeight: 100,
          ironwoodOutput: const IronwoodBuildOutput(address: 'uregtest1x'),
        ),
      );
      expect(request['regtest_nu63_activation_height'], 100);
    });

    test('emits a directly supplied anchor instead of a tree', () {
      final request = decode(
        encodeIronwoodBuildRequest(
          network: 'main',
          targetHeight: 3428143,
          anchor: IronwoodAnchorSource.anchor('cd' * 32),
          inputs: inputs,
          ironwoodOutput: const IronwoodBuildOutput(address: 'u1x'),
        ),
      );
      expect(request['ironwood_anchor'], 'cd' * 32);
      expect(request.containsKey('ironwood_tree'), isFalse);
    });

    test('emits Sapling spends with the seed and MPC parameter paths', () {
      final request = decode(
        encodeIronwoodBuildRequest(
          network: 'regtest',
          targetHeight: 10,
          anchor: const IronwoodAnchorSource.tree(''),
          inputs: const [],
          saplingSpends: [
            IronwoodBuildSpendNote(
              valueZatoshis: 100000,
              recipientAddress: 'zregtest1note',
              rseedHex: '2a' * 32,
              witnessHex: 'aabbcc',
              anchorHex: '55' * 32,
            ),
          ],
          seedHex: '00' * 32,
          account: 3,
          spendParamsPath: '/params/sapling-spend.params',
          outputParamsPath: '/params/sapling-output.params',
          ironwoodOutput: const IronwoodBuildOutput(address: 'uregtest1x'),
        ),
      );
      expect(request['inputs'], isEmpty);
      expect(request['sapling_spends'], [
        {
          'value_zatoshis': 100000,
          'recipient': 'zregtest1note',
          'rseed': '2a' * 32,
          'witness': 'aabbcc',
          'anchor': '55' * 32,
        },
      ]);
      expect(request['seed'], '00' * 32);
      expect(request['account'], 3);
      expect(request['spend_params_path'], '/params/sapling-spend.params');
      expect(request['output_params_path'], '/params/sapling-output.params');
    });

    test('omits Sapling fields entirely for a transparent-only build', () {
      final request = decode(
        encodeIronwoodBuildRequest(
          network: 'regtest',
          targetHeight: 10,
          anchor: const IronwoodAnchorSource.tree(''),
          inputs: inputs,
          ironwoodOutput: const IronwoodBuildOutput(address: 'uregtest1x'),
        ),
      );
      expect(request.containsKey('sapling_spends'), isFalse);
      expect(request.containsKey('seed'), isFalse);
      expect(request.containsKey('account'), isFalse);
      expect(request.containsKey('spend_params_path'), isFalse);
    });

    test('emits value, memo, viewing key, fee, seed, and change outputs', () {
      final request = decode(
        encodeIronwoodBuildRequest(
          network: 'regtest',
          targetHeight: 10,
          anchor: const IronwoodAnchorSource.tree(''),
          inputs: inputs,
          ironwoodOutput: IronwoodBuildOutput(
            address: 'uregtest1x',
            valueZatoshis: 58000,
            memoHex: 'aabb',
            outgoingViewingKeyHex: '33' * 32,
          ),
          outputs: const [
            TransparentBuildOutput(address: 'tmChange', valueZatoshis: 30000),
          ],
          feeZatoshis: 12000,
          rngSeedHex: '44' * 32,
        ),
      );
      expect(request['ironwood_tree'], '');
      expect(request['fee_zatoshis'], 12000);
      expect(request['rng_seed'], '44' * 32);
      expect(request['ironwood_output'], {
        'address': 'uregtest1x',
        'value_zatoshis': 58000,
        'memo': 'aabb',
        'outgoing_viewing_key': '33' * 32,
      });
      expect(request['outputs'], [
        {'address': 'tmChange', 'value_zatoshis': 30000},
      ]);
    });

    test('emits an Orchard spend with rho and the note version', () {
      final request = decode(
        encodeIronwoodBuildRequest(
          network: 'regtest',
          targetHeight: 10,
          anchor: const IronwoodAnchorSource.tree(''),
          inputs: const [],
          orchardSpends: [
            IronwoodBuildOrchardSpendNote(
              valueZatoshis: 1000000,
              recipientAddress: 'uregtest1note',
              rseedHex: '2a' * 32,
              rhoHex: '3b' * 32,
              witnessHex: 'aabbcc',
              anchorHex: '55' * 32,
            ),
          ],
          orchardChangeZatoshis: 300000,
          expiryHeight: 69120,
          seedHex: '00' * 32,
          ironwoodOutput: const IronwoodBuildOutput(address: 'uregtest1x'),
        ),
      );
      expect(request['orchard_spends'], [
        {
          'value_zatoshis': 1000000,
          'recipient': 'uregtest1note',
          'rseed': '2a' * 32,
          'rho': '3b' * 32,
          'note_version': 'v2',
          'witness': 'aabbcc',
          'anchor': '55' * 32,
        },
      ]);
      expect(request['orchard_change_zatoshis'], 300000);
      expect(request['expiry_height'], 69120);
      expect(request.containsKey('spend_params_path'), isFalse);
      expect(request.containsKey('sapling_spends'), isFalse);
    });

    test('omits Orchard fields entirely for a non-migration build', () {
      final request = decode(
        encodeIronwoodBuildRequest(
          network: 'regtest',
          targetHeight: 10,
          anchor: const IronwoodAnchorSource.tree(''),
          inputs: inputs,
          ironwoodOutput: const IronwoodBuildOutput(address: 'uregtest1x'),
        ),
      );
      expect(request.containsKey('orchard_spends'), isFalse);
      expect(request.containsKey('orchard_change_zatoshis'), isFalse);
      expect(request.containsKey('ironwood_spends'), isFalse);
      expect(request.containsKey('ironwood_change_zatoshis'), isFalse);
      expect(request.containsKey('expiry_height'), isFalse);
    });

    test('emits an Ironwood spend with change and no ZIP 318 fields', () {
      final request = decode(
        encodeIronwoodBuildRequest(
          network: 'regtest',
          targetHeight: 10,
          anchor: IronwoodAnchorSource.anchor('55' * 32),
          inputs: const [],
          ironwoodSpends: [
            IronwoodBuildIronwoodSpendNote(
              valueZatoshis: 1000000,
              recipientAddress: 'uregtest1note',
              rseedHex: '2a' * 32,
              rhoHex: '3b' * 32,
              witnessHex: 'aabbcc',
              anchorHex: '55' * 32,
            ),
          ],
          ironwoodChangeZatoshis: 250000,
          seedHex: '00' * 32,
          ironwoodOutput: const IronwoodBuildOutput(address: 'uregtest1x'),
        ),
      );
      expect(request['ironwood_spends'], [
        {
          'value_zatoshis': 1000000,
          'recipient': 'uregtest1note',
          'rseed': '2a' * 32,
          'rho': '3b' * 32,
          'note_version': 'v3',
          'witness': 'aabbcc',
          'anchor': '55' * 32,
        },
      ]);
      expect(request['ironwood_change_zatoshis'], 250000);
      expect(request['ironwood_anchor'], '55' * 32);
      expect(request.containsKey('orchard_spends'), isFalse);
      expect(request.containsKey('expiry_height'), isFalse);
    });

    test('builds an Ironwood spend entry from a scanned note', () {
      final note = ZcashScannedNote.fromJson({
        'height': 3428400,
        'tx': 'aa' * 32,
        'output': 0,
        'value': 900000,
        'pool': 'ironwood',
        'recipient': 'uregtest1note',
        'rseed': '2a' * 32,
        'rho': '3b' * 32,
        'note_version': 'v3',
        'witness': 'aabbcc',
      }, allowExperimentalOrchardNotes: true);

      final spend = IronwoodBuildIronwoodSpendNote.fromScannedNote(
        note,
        anchorHex: '77' * 32,
      );
      expect(spend.valueZatoshis, 900000);
      expect(spend.rhoHex, '3b' * 32);
      expect(spend.noteVersion, 'v3');
      expect(spend.anchorHex, '77' * 32);

      final orchardNote = ZcashScannedNote.fromJson({
        'height': 3428400,
        'tx': 'aa' * 32,
        'output': 0,
        'value': 900000,
        'pool': 'orchard',
        'recipient': 'uregtest1note',
        'rseed': '2a' * 32,
        'rho': '3b' * 32,
        'note_version': 'v2',
        'witness': 'aabbcc',
      }, allowExperimentalOrchardNotes: true);
      expect(
        () => IronwoodBuildIronwoodSpendNote.fromScannedNote(
          orchardNote,
          anchorHex: '77' * 32,
        ),
        throwsA(isA<ArgumentError>()),
      );
    });
  });

  group('ZIP 318 schedule -> builder wiring', () {
    Map<String, Object?> decode(String json) =>
        (jsonDecode(json) as Map).cast<String, Object?>();

    ZcashScannedNote scannedOrchardNote(int value, {int height = 3428200}) =>
        ZcashScannedNote.fromJson({
          'height': height,
          'tx': 'aa' * 32,
          'output': 0,
          'value': value,
          'pool': 'orchard',
          'recipient': 'uregtest1note',
          'rseed': '2a' * 32,
          'rho': '3b' * 32,
          'note_version': 'v2',
          'witness': 'aabbcc',
        }, allowExperimentalOrchardNotes: true);

    const denomination = 10000000;
    const fee = 15000;
    final scheduled = Zip318ScheduledTransfer(
      denominationZatoshis: denomination,
      feeZatoshis: fee,
      broadcastHeight: 3428600,
      expiryHeight: Zip318Schedule.canonicalExpiryHeight(3428600),
    );

    // At tip 3428599 the most recent boundary is 3428496; 3428352 is age 1.
    Zip318TransferPlan planFor(int noteValue) => Zip318TransferPlan.forTransfer(
      transfer: scheduled,
      funding: Zip318FundingSelection.select(
        transfer: scheduled,
        notes: [scannedOrchardNote(noteValue)],
      ),
      anchorHeight: 3428352,
      orchardAnchorHex: 'cd' * 32,
      ironwoodAnchorHex: 'ef' * 32,
      observedTipHeight: 3428599,
      recipientAddress: 'uregtest1self',
    );

    test('takes every canonical field from the plan', () {
      final request = decode(
        encodeZip318MigrationRequest(
          network: 'main',
          plan: planFor(denomination + fee),
          seedHex: '00' * 32,
        ),
      );
      expect(request['target_height'], 3428600);
      expect(
        request['expiry_height'],
        Zip318Schedule.canonicalExpiryHeight(3428600),
      );
      expect(request['ironwood_anchor'], 'ef' * 32);
      expect(request['inputs'], isEmpty);
      expect(request['outputs'], isEmpty);
      expect(request.containsKey('sapling_spends'), isFalse);
      expect(request.containsKey('orchard_change_zatoshis'), isFalse);
      expect(
        (request['orchard_spends'] as List).single,
        containsPair('rho', '3b' * 32),
      );
      expect(
        (request['orchard_spends'] as List).single,
        containsPair('anchor', 'cd' * 32),
      );
      expect(request['ironwood_output'], {
        'address': 'uregtest1self',
        'value_zatoshis': denomination,
      });
    });

    test('pays the internal address, as ZIP 318 requires, when the plan names '
        'no recipient', () {
      final plan = Zip318TransferPlan.forTransfer(
        transfer: scheduled,
        funding: Zip318FundingSelection.select(
          transfer: scheduled,
          notes: [scannedOrchardNote(denomination + fee)],
        ),
        anchorHeight: 3428352,
        orchardAnchorHex: 'cd' * 32,
        ironwoodAnchorHex: 'ef' * 32,
        observedTipHeight: 3428599,
      );
      expect(plan.recipientAddress, isNull);
      final request = decode(
        encodeZip318MigrationRequest(
          network: 'main',
          plan: plan,
          seedHex: '00' * 32,
        ),
      );
      expect(request['ironwood_output'], {
        'to_internal': true,
        'value_zatoshis': denomination,
      });
    });

    test('passes the regtest activation height on, when given one', () {
      Zip318TransferPlan regtestPlan() => Zip318TransferPlan.forTransfer(
        transfer: scheduled,
        funding: Zip318FundingSelection.select(
          transfer: scheduled,
          notes: [scannedOrchardNote(denomination + fee)],
        ),
        anchorHeight: 3428352,
        orchardAnchorHex: 'cd' * 32,
        ironwoodAnchorHex: 'ef' * 32,
        observedTipHeight: 3428599,
        recipientAddress: 'uregtest1self',
        parameters: Zip318Parameters.forNetwork(
          ZcashConsensusNetwork.regtest,
          regtestNu63ActivationHeight: 130,
        ),
      );
      expect(
        decode(
          encodeZip318MigrationRequest(
            network: 'regtest',
            plan: regtestPlan(),
            seedHex: '00' * 32,
            regtestNu63ActivationHeight: 130,
          ),
        )['regtest_nu63_activation_height'],
        130,
      );
      expect(
        decode(
          encodeZip318MigrationRequest(
            network: 'regtest',
            plan: regtestPlan(),
            seedHex: '00' * 32,
          ),
        ).containsKey('regtest_nu63_activation_height'),
        isFalse,
      );
    });

    test('refuses a plan scheduled for another network', () {
      expect(
        () => encodeZip318MigrationRequest(
          network: 'test',
          plan: planFor(denomination + fee),
          seedHex: '00' * 32,
        ),
        throwsA(isA<ArgumentError>()),
      );
      expect(
        decode(
          encodeZip318MigrationRequest(
            network: 'regtest',
            plan: planFor(denomination + fee),
            seedHex: '00' * 32,
          ),
        )['target_height'],
        3428600,
      );
    });

    test('states the denomination explicitly when change is present', () {
      final request = decode(
        encodeZip318MigrationRequest(
          network: 'main',
          plan: planFor(denomination + fee + 4200),
          seedHex: '00' * 32,
        ),
      );
      expect(request['orchard_change_zatoshis'], 4200);
      expect(
        (request['ironwood_output'] as Map)['value_zatoshis'],
        denomination,
      );
    });

    test('builds a pre-NU7 transfer built late at the NU7 target', () {
      const mainnet = Zip318Parameters.mainnet;
      final late = Zip318ScheduledTransfer(
        denominationZatoshis: denomination,
        feeZatoshis: fee,
        broadcastHeight: 3543300,
        expiryHeight: Zip318Schedule.canonicalExpiryHeight(3543300, mainnet),
      );
      final plan = Zip318TransferPlan.forTransfer(
        transfer: late,
        funding: Zip318FundingSelection.select(
          transfer: late,
          notes: [scannedOrchardNote(denomination + fee, height: 3542000)],
        ),
        anchorHeight: 3543120,
        orchardAnchorHex: 'cd' * 32,
        ironwoodAnchorHex: 'ef' * 32,
        observedTipHeight: 3543500,
        recipientAddress: 'uregtest1self',
        parameters: mainnet,
      );
      final request = decode(
        encodeZip318MigrationRequest(
          network: 'main',
          plan: plan,
          seedHex: '00' * 32,
        ),
      );
      expect(
        request['target_height'] as int,
        greaterThanOrEqualTo(mainnet.nu7ActivationHeight!),
      );
      expect(request['target_height'], 3543501);
      expect(request['expiry_height'], 3594240);
    });

    test('refuses a plan whose NU6.3 height is not the network\'s', () {
      final params = Zip318Parameters(
        nu63ActivationHeight: 3428000,
        nu7ActivationHeight: Zip318Parameters.mainnet.nu7ActivationHeight,
      );
      final plan = Zip318TransferPlan.forTransfer(
        transfer: scheduled,
        funding: Zip318FundingSelection.select(
          transfer: scheduled,
          notes: [scannedOrchardNote(denomination + fee)],
        ),
        anchorHeight: 3428352,
        orchardAnchorHex: 'cd' * 32,
        ironwoodAnchorHex: 'ef' * 32,
        observedTipHeight: 3428599,
        recipientAddress: 'uregtest1self',
        parameters: params,
      );
      expect(
        () => encodeZip318MigrationRequest(
          network: 'main',
          plan: plan,
          seedHex: '00' * 32,
        ),
        throwsA(isA<ArgumentError>()),
      );
    });

    test(
      'derives both anchor roots from the boundary tree state',
      skip: _libAvailable ? false : 'ZCASH_FFI_LIB not set',
      () {
        final ufvk =
            (jsonDecode(
                      ZcashFfiBindings.instance.seedToAccountUfvk(
                        _seed,
                        'main',
                        0,
                      ),
                    )
                    as Map<String, dynamic>)['ufvk']
                as String;
        // A one-leaf tree: left leaf 0, no right leaf, no parents.
        final oneLeaf = '01${'00' * 32}0000';
        final anchors = Zip318BoundaryAnchors(
          boundaryHeight: 3428352,
          orchardTreeHex: oneLeaf,
          ironwoodTreeHex: '',
        );
        final plan = planNativeZip318Transfer(
          transfer: scheduled,
          funding: Zip318FundingSelection.select(
            transfer: scheduled,
            notes: [scannedOrchardNote(denomination + fee)],
          ),
          anchors: anchors,
          observedTipHeight: 3428599,
          recipientAddress: 'uregtest1self',
          ufvk: ufvk,
          network: 'main',
        );
        expect(plan.anchorHeight, 3428352);
        expect(plan.orchardAnchorHex, hasLength(64));
        expect(plan.orchardAnchorHex, isNot(orchardFamilyEmptyTreeRootHex));
        expect(plan.ironwoodAnchorHex, orchardFamilyEmptyTreeRootHex);
        final both = nativeZip318BoundaryRoots(
          Zip318BoundaryAnchors(
            boundaryHeight: 3428352,
            orchardTreeHex: oneLeaf,
            ironwoodTreeHex: oneLeaf,
          ),
          ufvk: ufvk,
          network: 'main',
        );
        expect(both.orchardAnchorHex, plan.orchardAnchorHex);
        expect(both.ironwoodAnchorHex, plan.orchardAnchorHex);
        expect(
          () => planNativeZip318Transfer(
            transfer: scheduled,
            funding: Zip318FundingSelection.select(
              transfer: scheduled,
              notes: [scannedOrchardNote(denomination + fee)],
            ),
            anchors: Zip318BoundaryAnchors(
              boundaryHeight: 3428496,
              orchardTreeHex: oneLeaf,
              ironwoodTreeHex: '',
            ),
            observedTipHeight: 3428599,
            recipientAddress: 'uregtest1self',
            ufvk: ufvk,
            network: 'main',
          ),
          throwsA(
            isA<Zip318PlanException>().having(
              (e) => e.refusal,
              'refusal',
              Zip318PlanRefusal.anchorAgeOutOfRange,
            ),
          ),
        );
      },
    );

    test('refuses a scanned note that cannot be rebuilt', () {
      final bare = ZcashScannedNote.fromJson({
        'height': 3428400,
        'tx': 'bb' * 32,
        'output': 0,
        'value': denomination + fee,
        'pool': 'orchard',
      }, allowExperimentalOrchardNotes: true);
      expect(
        () => IronwoodBuildOrchardSpendNote.fromScannedNote(
          bare,
          anchorHex: 'cd' * 32,
        ),
        throwsA(isA<ArgumentError>()),
      );
    });

    test('refuses an Ironwood note as a migration source', () {
      final ironwood = ZcashScannedNote.fromJson({
        'height': 3428400,
        'tx': 'cc' * 32,
        'output': 0,
        'value': denomination + fee,
        'pool': 'ironwood',
        'recipient': 'uregtest1note',
        'rseed': '2a' * 32,
        'rho': '3b' * 32,
        'note_version': 'v3',
        'witness': 'aabbcc',
      }, allowExperimentalOrchardNotes: true);
      expect(
        () => IronwoodBuildOrchardSpendNote.fromScannedNote(
          ironwood,
          anchorHex: 'cd' * 32,
        ),
        throwsA(isA<ArgumentError>()),
      );
    });
  });

  group('Sapling build request shape (no FFI)', () {
    final rseedHex = '2a' * 32;
    final anchorHex = '11' * 32;

    test('synthesized spend note encodes only value', () {
      const note = SaplingBuildSpendNote(valueZatoshis: 100000);
      expect(note.isRealNote, isFalse);
      expect(note.toRequestJson(), {'value_zatoshis': 100000});
    });

    test('real spend note encodes recipient/rseed/witness/anchor', () {
      final note = SaplingBuildSpendNote(
        valueZatoshis: 100000,
        recipientAddress: 'zregtestsapling1abc',
        rseedHex: rseedHex,
        witnessHex: 'deadbeef',
        anchorHex: anchorHex,
      );
      expect(note.isRealNote, isTrue);
      expect(note.toRequestJson(), {
        'value_zatoshis': 100000,
        'recipient': 'zregtestsapling1abc',
        'rseed': rseedHex,
        'witness': 'deadbeef',
        'anchor': anchorHex,
      });
    });

    test('partial real spend note is rejected (together-or-neither)', () {
      const note = SaplingBuildSpendNote(
        valueZatoshis: 100000,
        recipientAddress: 'zregtestsapling1abc',
      );
      expect(note.isRealNote, isTrue);
      expect(note.toRequestJson, throwsArgumentError);
    });

    test(
      'a memo rides on the output it is addressed to, and only that one',
      () {
        final json =
            jsonDecode(
                  encodeSaplingBuildRequest(
                    network: 'regtest',
                    targetHeight: 10,
                    seedHex: _seed,
                    spendNotes: const [
                      SaplingBuildSpendNote(valueZatoshis: 100000),
                    ],
                    outputs: const [
                      SaplingBuildOutput(
                        address: 'zregtestsapling1recipient',
                        valueZatoshis: 50000,
                        memoHex: 'deadbeef',
                      ),
                      SaplingBuildOutput(
                        address: 'zregtestsapling1mine',
                        valueZatoshis: 40000,
                      ),
                    ],
                  ),
                )
                as Map<String, Object?>;

        expect(json['outputs'], [
          {
            'address': 'zregtestsapling1recipient',
            'value_zatoshis': 50000,
            'memo': 'deadbeef',
          },
          {'address': 'zregtestsapling1mine', 'value_zatoshis': 40000},
        ]);
      },
    );

    test('encodeSaplingBuildRequest carries real-note fields verbatim', () {
      final json =
          jsonDecode(
                encodeSaplingBuildRequest(
                  network: 'regtest',
                  targetHeight: 10,
                  feeZatoshis: 10000,
                  seedHex: _seed,
                  spendNotes: [
                    SaplingBuildSpendNote(
                      valueZatoshis: 100000,
                      recipientAddress: 'zregtestsapling1abc',
                      rseedHex: rseedHex,
                      witnessHex: 'deadbeef',
                      anchorHex: anchorHex,
                    ),
                  ],
                  outputs: const [
                    SaplingBuildOutput(
                      address: 'zregtestsapling1abc',
                      valueZatoshis: 90000,
                    ),
                  ],
                ),
              )
              as Map<String, Object?>;
      expect(json['sapling_build_version'], saplingBuildRequestVersion);
      final spendNotes = json['spend_notes'] as List<Object?>;
      final note = spendNotes.single as Map<String, Object?>;
      expect(note['recipient'], 'zregtestsapling1abc');
      expect(note['rseed'], rseedHex);
      expect(note['witness'], 'deadbeef');
      expect(note['anchor'], anchorHex);
    });

    test('omits the staged activation height unless it is stated', () {
      final json =
          jsonDecode(
                encodeSaplingBuildRequest(
                  network: 'regtest',
                  targetHeight: 10,
                  feeZatoshis: 10000,
                  seedHex: _seed,
                  spendNotes: const [
                    SaplingBuildSpendNote(valueZatoshis: 100000),
                  ],
                  outputs: const [
                    SaplingBuildOutput(
                      address: 'zregtestsapling1abc',
                      valueZatoshis: 90000,
                    ),
                  ],
                ),
              )
              as Map<String, Object?>;
      expect(json.containsKey('regtest_nu63_activation_height'), isFalse);
    });

    test('a shielding request carries inputs and no spend notes', () {
      final json =
          jsonDecode(
                encodeSaplingBuildRequest(
                  network: 'regtest',
                  targetHeight: 140,
                  feeZatoshis: 15000,
                  seedHex: _seed,
                  inputs: const [
                    TransparentBuildInput(
                      txid: '33',
                      vout: 0,
                      valueZatoshis: 100000,
                      secretKeyHex: '11',
                    ),
                  ],
                  outputs: const [
                    SaplingBuildOutput(
                      address: 'zregtestsapling1abc',
                      valueZatoshis: 85000,
                    ),
                  ],
                ),
              )
              as Map<String, Object?>;
      expect(json['spend_notes'], isEmpty);
      final inputs = json['inputs'] as List<Object?>;
      final input = inputs.single as Map<String, Object?>;
      expect(input['txid'], '33');
      expect(input['vout'], 0);
      expect(input['value_zatoshis'], 100000);
      expect(input['secret_key'], '11');
    });

    test('a quote request omits the fee and asks for the remainder', () {
      final json =
          jsonDecode(
                encodeSaplingBuildRequest(
                  network: 'regtest',
                  targetHeight: 140,
                  quoteOnly: true,
                  seedHex: _seed,
                  inputs: const [
                    TransparentBuildInput(
                      txid: '33',
                      vout: 0,
                      valueZatoshis: 100000,
                      secretKeyHex: '11',
                    ),
                  ],
                  outputs: const [
                    SaplingBuildOutput(address: 'zregtestsapling1abc'),
                  ],
                ),
              )
              as Map<String, Object?>;
      expect(json['quote_only'], isTrue);
      expect(json.containsKey('fee_zatoshis'), isFalse);
      final outputs = json['outputs'] as List<Object?>;
      final output = outputs.single as Map<String, Object?>;
      expect(output['address'], 'zregtestsapling1abc');
      expect(
        output.containsKey('value_zatoshis'),
        isFalse,
        reason: 'an absent value is what asks for the remainder',
      );
    });

    test('a build request still states its fee when the caller states one', () {
      final json =
          jsonDecode(
                encodeSaplingBuildRequest(
                  network: 'regtest',
                  targetHeight: 140,
                  feeZatoshis: 20000,
                  seedHex: _seed,
                  spendNotes: const [
                    SaplingBuildSpendNote(valueZatoshis: 100000),
                  ],
                  outputs: const [
                    SaplingBuildOutput(
                      address: 'zregtestsapling1abc',
                      valueZatoshis: 80000,
                    ),
                  ],
                ),
              )
              as Map<String, Object?>;
      expect(json['fee_zatoshis'], 20000);
      expect(json.containsKey('quote_only'), isFalse);
    });

    test('quoting refuses without the experimental opt-in', () {
      expect(
        () => quoteNativeSaplingFee(
          network: ZcashNetwork.regtest,
          targetHeight: 140,
          seedHex: _seed,
          inputs: [
            TransparentBuildInput(
              txid: '33',
              vout: 0,
              valueZatoshis: 100000,
              secretKeyHex: '11' * 32,
            ),
          ],
          outputs: const [SaplingBuildOutput(address: 'zregtestsapling1abc')],
        ),
        throwsA(
          isA<StateError>().having(
            (error) => error.message,
            'message',
            allOf(
              contains('allowExperimentalSaplingBuild'),
              contains('sapling-spend-build'),
              isNot(contains('11' * 32)),
            ),
          ),
        ),
      );
    });

    test('a scanned note becomes a spend input with three components', () {
      final note = ZcashScannedNote(
        height: 200,
        tx: 'aa' * 32,
        output: 0,
        value: 100000,
        pool: 'sapling',
        nullifier: 'ab' * 32,
        commitmentPosition: 0,
        isChange: false,
        recipient: 'zregtestsapling1example',
        rseed: '11' * 32,
        witness: '33' * 40,
      );
      final spend = SaplingBuildSpendNote.fromScannedNote(
        note,
        anchorHex: '44' * 32,
      ).toRequestJson();

      expect(spend['value_zatoshis'], 100000);
      expect(spend['recipient'], 'zregtestsapling1example');
      expect(spend['rseed'], '11' * 32);
      expect(spend['witness'], '33' * 40);
      expect(spend['anchor'], '44' * 32);
    });

    test('a note from another pool is not a Sapling spend input', () {
      final note = ZcashScannedNote(
        height: 200,
        tx: 'aa' * 32,
        output: 0,
        value: 100000,
        pool: 'ironwood',
        nullifier: 'ab' * 32,
        commitmentPosition: 0,
        isChange: false,
        recipient: 'uregtest1example',
        rseed: '11' * 32,
        rho: '22' * 32,
        noteVersion: 'v3',
        witness: '33' * 40,
      );
      expect(
        () => SaplingBuildSpendNote.fromScannedNote(note, anchorHex: '44' * 32),
        throwsA(isA<ArgumentError>()),
      );
    });

    test('a note with no witness cannot be spent yet', () {
      final note = ZcashScannedNote(
        height: 200,
        tx: 'aa' * 32,
        output: 0,
        value: 100000,
        pool: 'sapling',
        nullifier: 'ab' * 32,
        commitmentPosition: 0,
        isChange: false,
        recipient: 'zregtestsapling1example',
        rseed: '11' * 32,
      );
      expect(
        () => SaplingBuildSpendNote.fromScannedNote(note, anchorHex: '44' * 32),
        throwsA(
          isA<ArgumentError>().having(
            (error) => error.message.toString(),
            'message',
            contains('includeSaplingWitnesses'),
          ),
        ),
      );
    });

    test('a send refuses without the experimental opt-in', () {
      expect(
        () => prepareNativeSaplingSend(
          network: ZcashNetwork.regtest,
          scan: ZcashScanResult(
            scannedBlocks: 0,
            discoveredNotes: 0,
            totalValue: 0,
            notes: const [],
          ),
          toAddress: 'zregtestsapling1recipient',
          changeAddress: 'zregtestsapling1mine',
          amountZatoshis: 1000,
          targetHeight: 200,
          seedHex: _seed,
          spendParamsPath: '/nonexistent/spend.params',
          outputParamsPath: '/nonexistent/output.params',
        ),
        throwsA(
          isA<StateError>().having(
            (error) => error.message,
            'message',
            allOf(
              contains('allowExperimentalSaplingBuild'),
              contains('sapling-spend-build'),
              contains('does not broadcast'),
            ),
          ),
        ),
      );
    });

    test('a send refuses without the MPC parameters, before planning', () {
      expect(
        () => prepareNativeSaplingSend(
          network: ZcashNetwork.regtest,
          scan: ZcashScanResult(
            scannedBlocks: 0,
            discoveredNotes: 0,
            totalValue: 0,
            notes: const [],
          ),
          toAddress: 'zregtestsapling1recipient',
          changeAddress: 'zregtestsapling1mine',
          amountZatoshis: 1000,
          targetHeight: 200,
          seedHex: _seed,
          spendParamsPath: '',
          outputParamsPath: '',
          allowExperimentalSaplingBuild: true,
        ),
        throwsA(
          isA<ArgumentError>().having(
            (error) => error.message.toString(),
            'message',
            contains('without which the build is refused'),
          ),
        ),
      );
    });

    test('shielding into Ironwood refuses without an anchor', () {
      expect(
        () => prepareNativeShieldingSend(
          network: ZcashNetwork.regtest,
          destination: ShieldingDestination.ironwood,
          coins: TransparentCoinSet.fromUtxos(
            utxos: const [],
            chainHeight: 500,
            coinbaseOutpoints: const {},
          ),
          toAddress: 'uregtest1example',
          targetHeight: 501,
          signingKeyForCoin: (coin) => '11' * 32,
          allowExperimentalBuild: true,
        ),
        throwsA(
          isA<ShieldingException>().having(
            (e) => e.refusal,
            'refusal',
            ShieldingRefusal.noIronwoodAnchor,
          ),
        ),
      );
    });

    test('shielding into Sapling refuses without the MPC parameters', () {
      expect(
        () => prepareNativeShieldingSend(
          network: ZcashNetwork.regtest,
          destination: ShieldingDestination.sapling,
          coins: TransparentCoinSet.fromUtxos(
            utxos: const [],
            chainHeight: 500,
            coinbaseOutpoints: const {},
          ),
          toAddress: 'zregtestsapling1example',
          targetHeight: 501,
          signingKeyForCoin: (coin) => '11' * 32,
          allowExperimentalBuild: true,
        ),
        throwsA(
          isA<ShieldingException>().having(
            (e) => e.refusal,
            'refusal',
            ShieldingRefusal.noSaplingParameters,
          ),
        ),
      );
    });

    test('shielding to the internal address refuses what it cannot derive or '
        'what names another destination', () {
      ShieldingPreparedSend shield({
        ShieldingDestination destination = ShieldingDestination.ironwood,
        String toAddress = '',
        String? seedHex = _seed,
      }) => prepareNativeShieldingSend(
        network: ZcashNetwork.regtest,
        destination: destination,
        coins: TransparentCoinSet.fromUtxos(
          utxos: const [],
          chainHeight: 500,
          coinbaseOutpoints: const {},
        ),
        toAddress: toAddress,
        toInternalAddress: true,
        targetHeight: 501,
        signingKeyForCoin: (coin) => '11' * 32,
        seedHex: seedHex,
        allowExperimentalBuild: true,
      );
      final refused = throwsA(
        isA<ShieldingException>().having(
          (e) => e.refusal,
          'refusal',
          ShieldingRefusal.invalidRecipient,
        ),
      );
      expect(() => shield(seedHex: null), refused);
      expect(() => shield(toAddress: 'uregtest1example'), refused);
      expect(() => shield(destination: ShieldingDestination.sapling), refused);
    });

    test('shielding refuses without the experimental opt-in', () {
      expect(
        () => prepareNativeShieldingSend(
          network: ZcashNetwork.regtest,
          destination: ShieldingDestination.ironwood,
          coins: TransparentCoinSet.fromUtxos(
            utxos: const [],
            chainHeight: 500,
            coinbaseOutpoints: const {},
          ),
          toAddress: 'uregtest1example',
          targetHeight: 501,
          signingKeyForCoin: (coin) => '11' * 32,
        ),
        throwsA(
          isA<StateError>().having(
            (error) => error.message,
            'message',
            allOf(
              contains('allowExperimentalBuild'),
              contains('does not broadcast'),
            ),
          ),
        ),
      );
    });

    test('carries the staged activation height when it is stated', () {
      final json =
          jsonDecode(
                encodeSaplingBuildRequest(
                  network: 'regtest',
                  targetHeight: 140,
                  feeZatoshis: 10000,
                  seedHex: _seed,
                  spendNotes: const [
                    SaplingBuildSpendNote(valueZatoshis: 100000),
                  ],
                  outputs: const [
                    SaplingBuildOutput(
                      address: 'zregtestsapling1abc',
                      valueZatoshis: 90000,
                    ),
                  ],
                  regtestNu63ActivationHeight: 130,
                ),
              )
              as Map<String, Object?>;
      expect(json['regtest_nu63_activation_height'], 130);
    });
  });

  group('ZcashNetwork', () {
    test('maps each network to the label the native exports take', () {
      expect(ZcashNetwork.mainnet.ffiLabel, 'main');
      expect(ZcashNetwork.testnet.ffiLabel, 'test');
      expect(ZcashNetwork.regtest.ffiLabel, 'regtest');
      expect(
        ZcashNetwork.values.map((n) => n.ffiLabel).toSet(),
        hasLength(ZcashNetwork.values.length),
        reason: 'no two networks may share a label',
      );
    });
  });

  group(
    'regtest reaches the native layer',
    skip: _libAvailable ? false : 'ZCASH_FFI_LIB not set',
    () {
      test('derives regtest-encoded addresses distinct from testnet', () async {
        final regtest = await deriveAddress(
          seedHex: _seed,
          network: ZcashNetwork.regtest,
        );
        final testnet = await deriveAddress(
          seedHex: _seed,
          network: ZcashNetwork.testnet,
        );

        expect(regtest.addressEncoding, 'regtest');
        expect(testnet.addressEncoding, 'testnet');
        expect(regtest.ua, startsWith('uregtest'));
        expect(testnet.ua, startsWith('utest'));
        expect(regtest.saplingAddress, startsWith('zregtestsapling'));

        expect(regtest.ua, isNot(equals(testnet.ua)));
        expect(regtest.transparentAddress, equals(testnet.transparentAddress));
      });

      test(
        'a regtest UA decodes under regtest and not under testnet',
        () async {
          final regtest = await deriveAddress(
            seedHex: _seed,
            network: ZcashNetwork.regtest,
          );

          expect(
            decodeNativeAddress(
              address: regtest.ua,
              network: ZcashNetwork.regtest,
            ).network,
            ZcashAddressNetwork.regtest,
          );
          expect(isValidAddress(regtest.ua, ZcashNetwork.regtest), isTrue);
          expect(isValidAddress(regtest.ua, ZcashNetwork.testnet), isFalse);
        },
      );
    },
  );
}

// From the crate's Rust decode tests: a v5 with one transparent input and two
// outputs, and an empty v4. Txids are in display order.
const _v5TransparentTxHex =
    '050000800a27a726b4d0d6c20000000000000000010000000000000000000000000000'
    '0000000000000000000000000000000000000000000000ffffffff02e803000000000000'
    '00e80300000000000000000000';
const _v5TransparentTxid =
    'ce9b14d1d12ada71c58f9b17eab6935b30d6e039f73f01e72a0e5a39aae8af6d';
const _v5TransparentAuthDigest =
    '8d713d7b61f8362a98041252eb3d254394d67f5601f05591d3d8b09581e15ba5';
const _v4EmptyTxHex =
    '0400008085202f89000000000000000000000000000000000000000000';
const _v4EmptyTxid =
    'e22daacccd32e2335184e5604d86742609cf4ee106884a0603dbedf736ddd782';
