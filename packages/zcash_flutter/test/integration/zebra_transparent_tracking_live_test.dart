@TestOn('vm')
@Timeout(Duration(minutes: 15))
library;

import 'dart:io';

import 'package:test/test.dart';
import 'package:zcash_flutter/zcash_flutter.dart';

import 'harness.dart';
import 'lightwalletd_harness.dart';
import 'wallet_db_harness.dart';

/// The transparent coins that the wallet database finds in the blocks of a
/// real node, next to what the address index of that node says.
void main() {
  const activation = 130;
  const status = ZcashTransparentCoinStatus.values;
  final enabled =
      Platform.environment.containsKey('ZEBRA_INTEGRATION') &&
      Platform.environment.containsKey('LIGHTWALLETD_INTEGRATION');
  final skip = enabled
      ? false
      : 'needs ZEBRA_INTEGRATION, LIGHTWALLETD_INTEGRATION, an '
            'Ironwood-aware ZEBRA_BIN, and LIGHTWALLETD_BIN';
  final seed = '2a' * 32;
  final keys = deriveNativeViewingKeys(
    seedHex: seed,
    network: ZcashNetwork.regtest,
  ).transparent;
  final paid = <String>{};
  String address(ZcashTransparentKeyScope scope, int index) {
    final address = deriveNativeTransparentAddressFromViewingKey(
      viewingKeyHex: switch (scope) {
        ZcashTransparentKeyScope.external => keys.externalIvk!,
        ZcashTransparentKeyScope.internal => keys.internalIvk!,
      },
      network: ZcashNetwork.regtest,
      childIndex: index,
      scope: scope,
    );
    paid.add(address);
    return address;
  }

  String external(int index) =>
      address(ZcashTransparentKeyScope.external, index);
  String internal(int index) =>
      address(ZcashTransparentKeyScope.internal, index);

  late ZebraHarness zebra;
  late LightwalletdHarness lightwalletd;

  setUp(paid.clear);

  Future<void> start({required String minerAddress}) async {
    zebra = await ZebraHarness.start(
      schedule: ZebraConsensusSchedule.stagedNu63(activationHeight: activation),
      minerAddress: minerAddress,
    );
    addTearDown(zebra.shutdown);
    await zebra.mineBlocks(activation + 2);
    lightwalletd = await LightwalletdHarness.start(
      backend: LightwalletdBackend.zebra(rpcPort: zebra.rpcPort),
    );
    addTearDown(lightwalletd.shutdown);
  }

  Future<WalletDbHarness> wallet(int birthday, String seedHex) async {
    final directory = await Directory.systemTemp.createTemp('zcash-coins-');
    addTearDown(() => directory.delete(recursive: true));
    final wallet = WalletDbHarness(
      zebra: zebra,
      lightwalletd: lightwalletd,
      activation: activation,
      birthday: birthday,
      directory: directory,
      seedHex: seedHex,
    );
    await wallet.open(create: true);
    addTearDown(wallet.close);
    return wallet;
  }

  /// Syncs [wallet], compares its coins with the node, and gives the status
  /// of each by value.
  Future<Map<int, ZcashTransparentCoinStatus>> sync(
    WalletDbHarness wallet,
  ) async {
    await wallet.sync();
    final coins = await wallet.coins();
    expect(
      {
        for (final c in coins)
          '${c.outpoint} ${c.address} ${c.valueZatoshis} ${c.height}',
      },
      {
        for (final u in await zebra.client.getAddressUtxos([...paid]))
          if (u.height >= wallet.birthday)
            '${u.txid}:${u.outputIndex} ${u.address} ${u.satoshis} ${u.height}',
      },
    );
    return {for (final coin in coins) coin.valueZatoshis: coin.status};
  }

  /// Replaces the blocks above [height] with [count] others, which hold what
  /// zebrad still has in its mempool.
  Future<void> reorganize(int height, int count) async {
    await zebra.client.invalidateBlock(
      await zebra.client.getBlockHash(height + 1),
    );
    expect(await zebra.client.getBlockCount(), height);
    await zebra.mineBlocks(count, replacing: true);
  }

  test('coinbase outputs mature, are replaced and are restored', () async {
    await start(minerAddress: external(0));
    const birthday = activation - 20;
    final first = await wallet(birthday, seed);
    Future<Map<ZcashTransparentCoinStatus, int>> count() async {
      await sync(first);
      final coins = await first.coins();
      expect(coins.every((coin) => coin.isCoinbase), isTrue);
      return {
        for (final s in status)
          if (coins.where((coin) => coin.status == s) case final of
              when of.isNotEmpty)
            s: of.length,
      };
    }

    await zebra.mineBlocks(birthday + 98 - await zebra.client.getBlockCount());
    expect(await count(), {ZcashTransparentCoinStatus.immature: 99});
    await zebra.mineBlocks(1);
    expect(await count(), {
      ZcashTransparentCoinStatus.spendable: 1,
      ZcashTransparentCoinStatus.immature: 99,
    });

    final tip = await zebra.client.getBlockCount();
    await reorganize(tip - 3, 5);
    await first.rewind(tip - 3);
    expect(await count(), {
      ZcashTransparentCoinStatus.spendable: 3,
      ZcashTransparentCoinStatus.immature: 99,
    });
    final coins = {for (final coin in await first.coins()) coin.outpoint};
    final restored = await wallet(birthday, seed);
    await sync(restored);
    expect({for (final coin in await restored.coins()) coin.outpoint}, coins);
  }, skip: skip);

  test('deposits, moves and reorganizations', () async {
    const spendable = ZcashTransparentCoinStatus.spendable;
    const uneconomic = ZcashTransparentCoinStatus.uneconomic;
    const held = ZcashTransparentCoinStatus.held;
    await start(minerAddress: kIronwoodProofMinerAddress);
    final mined = await zebra.client.getAddressUtxos([
      kIronwoodProofMinerAddress,
    ]);
    final tip = await zebra.client.getBlockCount();
    final shielding = await buildMinerShield(
      zebra,
      coins: [mined.firstWhere((coin) => coin.height + 100 <= tip)],
      nu63Activation: activation,
    );
    await zebra.mineAcceptedTransaction(
      await zebra.client.sendRawTransaction(shielding.transactionHex),
    );
    final payer = await wallet(
      await zebra.client.getBlockCount(),
      kMinerSeedHex,
    );
    Future<void> pay(Map<String, int> amounts) async {
      await zebra.mineBlocks(3);
      await payer.sync();
      await zebra.mineAcceptedTransaction(
        await payer.send({
          'source': 'ironwood',
          'payments': [
            for (final MapEntry(:key, :value) in amounts.entries)
              {'address': key, 'amount': value, 'pool': 'transparent'},
          ],
          'nullifiers': [(await payer.deposit('ironwood')).nullifier!],
        }),
      );
    }

    final birthday = await zebra.client.getBlockCount();
    final first = await wallet(birthday, seed);
    Future<Map<String, Object?>> move(Set<int> values) async => {
      'source': 'transparent',
      'outpoints': [
        for (final coin in await first.coins())
          if (values.contains(coin.valueZatoshis)) coin.outpoint,
      ],
    };

    // The wallet watches 200 addresses past the last one used. A payment to a
    // later one shows once a rescan knows how far the wallet goes.
    final later = external(219);
    paid.remove(later);
    await pay({later: 200000});
    await pay({internal(199): 400000});
    expect(await sync(first), {400000: spendable});
    await pay({external(199): 100000, external(0): 4000});
    expect(await sync(first), {
      400000: spendable,
      100000: spendable,
      4000: uneconomic,
    });
    paid.add(later);
    final all = {
      400000: spendable,
      200000: spendable,
      100000: spendable,
      4000: uneconomic,
    };
    await first.rewind();
    expect(await sync(first), all);
    final second = await wallet(birthday, seed);
    expect(await sync(second), all);

    // The first device moves two coins; the second only sees the chain.
    final before = await zebra.client.getBlockCount();
    final moved = await first.send(await move({200000, 400000}));
    final submitted = ZcashWalletSend.listFromJson(
      await first.db({'op': 'sends'}),
    ).single;
    expect(submitted.txid, moved);
    expect(submitted.source, ZcashSendSource.transparent);
    expect(submitted.outpoints, hasLength(2));
    expect(submitted.payments.single.own, isTrue);
    expect(await sync(first), {...all, 400000: held, 200000: held});
    await zebra.mineAcceptedTransaction(moved);
    const left = {100000: spendable, 4000: uneconomic};
    expect(await sync(first), left);
    expect(await sync(second), left);

    // Its block is replaced by one without it. It can still be mined: until
    // block `before + 10`, which the second device does not know.
    await reorganize(before, 2);
    for (final device in [first, second]) {
      await device.rewind(before);
      expect(await sync(device), {...all, 400000: held, 200000: held});
    }
    await zebra.mineBlocks(8);
    expect(await sync(first), all);
    expect(await sync(second), {...all, 400000: held, 200000: held});
    await zebra.mineBlocks(31);
    expect(await sync(second), all);

    // The chain changes under a move that no block holds yet.
    final sentAt = await first.sync();
    final waiting = await first.send(await move({200000}));
    await reorganize(sentAt - 2, 3);
    await first.rewind(sentAt - 2);
    if ((await sync(first)).containsKey(200000)) {
      expect(await sync(first), {...all, 200000: held});
      await expectLater(first.prepare(await move({200000})), throwsStateError);
      await first.submit(waiting);
      await zebra.mineAcceptedTransaction(waiting);
    }
    expect(await sync(first), {...all}..remove(200000));

    // What a TEX address sends back goes to an address of the change of the
    // first of two transactions: m/44'/1'/0'/2/0.
    const refunded = 'tmQmjx99WmiJCugN2fFtaRdEqRnP1x4obyC';
    paid.add(refunded);
    await pay({refunded: 250000});
    expect(await sync(first), {
      ...{...all}..remove(200000),
      250000: spendable,
    });
    await zebra.mineAcceptedTransaction(await first.send(await move({250000})));
    expect(await sync(first), {...all}..remove(200000));
  }, skip: skip);
}
