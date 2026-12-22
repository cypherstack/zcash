@TestOn('vm')
library;

import 'dart:convert';
import 'dart:io';
import 'dart:typed_data';

import 'package:test/test.dart';
import 'package:zcash_flutter/zcash_flutter.dart';

import 'integration/harness.dart'
    show
        kIronwoodProofMinerAddress,
        kIronwoodProofUnifiedAddress,
        kMinerChildIndex,
        kMinerScript;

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
        'transparent viewing keys derive public external and internal children',
        () {
          final viewing = deriveNativeViewingKeys(
            seedHex: _seed,
            network: ZcashNetwork.regtest,
          ).transparent;

          for (final scope in ZcashTransparentKeyScope.values) {
            final address = deriveNativeTransparentAddressFromViewingKey(
              viewingKeyHex: switch (scope) {
                ZcashTransparentKeyScope.external => viewing.externalIvk!,
                ZcashTransparentKeyScope.internal => viewing.internalIvk!,
              },
              network: ZcashNetwork.regtest,
              childIndex: 7,
              scope: scope,
            );
            expect(
              address,
              scope == ZcashTransparentKeyScope.external
                  ? 'tmYEZQD5AkGNLMnKtQi8h8SnUj2cHiuWN4f'
                  : 'tmTesh2cUREVpvEZwZ6KMdJKmuCksyPTdr5',
            );
          }
        },
      );

      test('UA exposes the exact transparent child on regtest', () async {
        final ua = await deriveAddress(
          seedHex: _seed,
          network: ZcashNetwork.regtest,
        );
        final address = await deriveTransparentAddress(
          seedHex: _seed,
          network: ZcashNetwork.regtest,
          childIndex: ua.nextValidIndex,
        );
        expect(ua.requestedIndex, 0);
        expect(address, ua.transparentAddress);
      });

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
    'fundRegtestWallet',
    skip: _libAvailable ? false : 'ZCASH_FFI_LIB not set',
    () {
      RegtestFunding fund({int satoshis = 60000, int activation = 1}) =>
          fundRegtestWallet(
            seedHex: _seed,
            childIndex: kMinerChildIndex,
            coins: [
              for (final index in [0, 1])
                AddressUtxo(
                  address: kIronwoodProofMinerAddress,
                  txid: '22' * 32,
                  outputIndex: index,
                  script: kMinerScript,
                  satoshis: satoshis,
                  height: 1,
                ),
            ],
            unifiedAddress: kIronwoodProofUnifiedAddress,
            treeHex: '',
            targetHeight: 10,
            nu63ActivationHeight: activation,
          );

      test('sends every coin, less the fee, to the pool of its height', () {
        for (final (activation, version) in [
          (11, ZcashTransactionVersion.v5),
          (10, ZcashTransactionVersion.v6),
        ]) {
          final funding = fund(activation: activation);
          expect(funding.feeZatoshis, 20000);
          expect(funding.valueZatoshis, 100000);
          final decoded = decodeNativeTransaction(
            txHex: funding.transactionHex,
            network: ZcashNetwork.regtest,
          );
          expect(decoded.txid, funding.txid);
          expect(decoded.version, version);
          expect(decoded.transparent.vin, 2);
          expect(decoded.orchard.present, activation == 11);
          expect(decoded.ironwood.present, activation == 10);
        }
      });

      test('names the reason of a refusal and not the seed', () {
        expect(
          () => fund(satoshis: 5000),
          throwsA(
            isA<StateError>().having(
              (e) => e.message,
              'message',
              allOf(contains('insufficient_funds'), isNot(contains(_seed))),
            ),
          ),
        );
      });
    },
  );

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
