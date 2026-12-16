import 'package:fixnum/fixnum.dart';
import 'package:test/test.dart';
import 'package:zcash/zcash.dart';

List<int> _bytes(int value) => List<int>.filled(32, value);

void main() {
  test('joins a lightwalletd UTXO to its canonical coinbase transaction', () {
    final transaction = CompactTx()
      ..index = Int64.ZERO
      ..txid = _bytes(0x11)
      ..vout.add(
        TxOut()
          ..value = Int64(125000)
          ..scriptPubKey = [0x51],
      );
    final block = CompactBlock()
      ..height = Int64(90)
      ..hash = _bytes(0x33)
      ..time = 1700000000
      ..vtx.add(transaction);
    final reply = GetAddressUtxosReply()
      ..address = 'tmDefaultAccountAddress'
      ..txid = _bytes(0x11)
      ..index = 0
      ..script = [0x51]
      ..valueZat = Int64(125000)
      ..height = Int64(90);

    final refresh = buildTransparentRefreshFromLightwalletd(
      network: ZcashAddressNetwork.regtest,
      accountFingerprint: 'account-fingerprint',
      queriedAddresses: const ['tmDefaultAccountAddress'],
      chainHeight: 90,
      blocks: [block],
      replies: [reply],
    );

    expect(refresh.chainTipHash, '33' * 32);
    expect(refresh.canonicalBlockHashes, {90: '33' * 32});
    expect(refresh.unspentOutputs, hasLength(1));
    final output = refresh.unspentOutputs.single;
    expect(output.protocolTxid, '11' * 32);
    expect(output.outputIndex, 0);
    expect(output.scriptHex, '51');
    expect(output.valueZatoshis, 125000);
    expect(output.blockTime, 1700000000);
    expect(output.isCoinbase, isTrue);
  });

  test(
    'fetches a complete account snapshot through bounded adapter seams',
    () async {
      final account = ZcashAccountMetadata(
        network: ZcashAddressNetwork.regtest,
        accountIndex: 0,
        ufvk: 'uview-regtest',
        transparentAccountXpub: 'xpub',
        receivers: const ZcashAccountReceiverSet(
          orchard: true,
          sapling: true,
          transparent: true,
          p2pkh: true,
          p2sh: false,
          unknown: 0,
          total: 3,
        ),
        receiverKinds: const [],
      );
      final state = ZcashTransparentState.fromAccount(
        account: account,
        viewingKeys: const ZcashViewingKeys(
          network: ZcashAddressNetwork.regtest,
          accountIndex: 0,
          transparent: ZcashTransparentViewingKeys(
            available: true,
            defaultExternalAddress: 'tmDefaultAccountAddress',
            defaultExternalIndex: 0,
          ),
          sapling: ZcashSaplingViewingKey(available: true),
          orchard: ZcashOrchardViewingKey(available: true),
        ),
      );
      final transaction = CompactTx()
        ..index = Int64.ONE
        ..txid = _bytes(0x11);
      final block = CompactBlock()
        ..height = Int64(90)
        ..hash = _bytes(0x33)
        ..vtx.add(transaction);
      final reply = GetAddressUtxosReply()
        ..address = 'tmDefaultAccountAddress'
        ..txid = _bytes(0x11)
        ..index = 0
        ..script = [0x51]
        ..valueZat = Int64(125000)
        ..height = Int64(90);
      final requestedHeights = <int>[];

      final refresh = await fetchTransparentRefresh(
        state: state,
        latestBlock: () async => BlockID()..height = Int64(90),
        fetchUtxos: (addresses) async {
          expect(addresses, ['tmDefaultAccountAddress']);
          return [reply];
        },
        fetchBlockAtHeight: (height) async {
          requestedHeights.add(height);
          return block;
        },
        fetchRange: (start, end) async => throw StateError(
          'an initial snapshot only needs blocks containing current outputs',
        ),
      );

      expect(requestedHeights, [90]);
      expect(refresh.unspentOutputs.single.isCoinbase, isFalse);
      state.applyRefresh(refresh);
      expect(state.coinSet.spendableZatoshis, 125000);

      // Three thousand blocks later the output was spent, at block 1500.
      // The blocks since the last refresh are read a range at a time until
      // its spend is found, and only the ones the refresh is built from are
      // kept.
      CompactBlock later(int height) => CompactBlock()
        ..height = Int64(height)
        ..hash = _bytes(height % 251);
      final spending = later(1500)
        ..time = 1700000000
        ..vtx.add(
          CompactTx()
            ..index = Int64.ONE
            ..txid = _bytes(0x22)
            ..fee = 1000
            ..vin.add(
              CompactTxIn()
                ..prevoutTxid = _bytes(0x11)
                ..prevoutIndex = 0,
            ),
        );
      final ranges = <(int, int)>[];

      // When the history of its address already holds that spend, no block
      // between is read.
      requestedHeights.clear();
      final known = await fetchTransparentRefresh(
        state: state,
        latestBlock: () async => BlockID()..height = Int64(3090),
        fetchUtxos: (_) async => const [],
        fetchBlockAtHeight: (height) async {
          requestedHeights.add(height);
          return height == 90 ? block : later(height);
        },
        fetchRange: (start, end) async {
          ranges.add((start, end));
          return [
            for (var height = start; height <= end; height++) later(height),
          ];
        },
        knownSpentOutpoints: {'${'11' * 32}:0'},
      );
      expect(ranges, isEmpty);
      expect(requestedHeights, [90, 3090]);
      expect(known.observedSpends, isEmpty);

      requestedHeights.clear();
      final second = await fetchTransparentRefresh(
        state: state,
        latestBlock: () async => BlockID()..height = Int64(3090),
        fetchUtxos: (_) async => const [],
        fetchBlockAtHeight: (height) async {
          requestedHeights.add(height);
          return height == 90 ? block : later(height);
        },
        fetchRange: (start, end) async {
          ranges.add((start, end));
          return [
            for (var height = start; height <= end; height++)
              height == 1500 ? spending : later(height),
          ];
        },
      );

      // The range after the spend is not read: the tip is read alone.
      expect(ranges, [(91, 1090), (1091, 2090)]);
      expect(requestedHeights, [90, 3090]);
      expect(second.chainHeight, 3090);
      final spend = second.observedSpends.single;
      expect(spend.spentHeight, 1500);
      expect(spend.spentOutpoint, '${'11' * 32}:0');
      expect(spend.feeZatoshis, 1000);
      // The hashes of the tip, of the last refresh, and of the spend.
      expect(second.canonicalBlockHashes.keys.toSet(), {90, 1500, 3090});
      state.applyRefresh(second);
      expect(state.coinSet.spendableZatoshis, 0);

      // With no output that the node no longer has, the blocks since the
      // last refresh are not read at all.
      ranges.clear();
      requestedHeights.clear();
      final third = await fetchTransparentRefresh(
        state: state,
        latestBlock: () async => BlockID()..height = Int64(9000),
        fetchUtxos: (_) async => const [],
        fetchBlockAtHeight: (height) async {
          requestedHeights.add(height);
          return later(height);
        },
        fetchRange: (start, end) async {
          ranges.add((start, end));
          return [
            for (var height = start; height <= end; height++) later(height),
          ];
        },
      );
      expect(ranges, isEmpty);
      expect(requestedHeights, [3090, 9000]);
      state.applyRefresh(third);
      expect(state.refreshedThroughHeight, 9000);
    },
  );

  test('extracts exact spend metadata and preserves unknown fields', () {
    final spending = CompactTx()
      ..index = Int64.ONE
      ..txid = _bytes(0x66)
      ..vin.add(
        CompactTxIn()
          ..prevoutTxid = _bytes(0x11)
          ..prevoutIndex = 2,
      );
    final block = CompactBlock()
      ..height = Int64(101)
      ..hash = _bytes(0x55)
      ..vtx.add(spending);

    final refresh = buildTransparentRefreshFromLightwalletd(
      network: ZcashAddressNetwork.regtest,
      accountFingerprint: 'account-fingerprint',
      queriedAddresses: const ['tmDefaultAccountAddress'],
      chainHeight: 101,
      blocks: [block],
      replies: const [],
      trackedOutpoints: {'${'11' * 32}:2'},
    );

    expect(refresh.observedSpends, hasLength(1));
    final spend = refresh.observedSpends.single;
    expect(spend.spentOutpoint, '${'11' * 32}:2');
    expect(spend.spendingProtocolTxid, '66' * 32);
    expect(spend.spentHeight, 101);
    expect(spend.blockHash, '55' * 32);
    expect(spend.blockTime, isNull);
    expect(spend.feeZatoshis, isNull);
  });

  group('fetchAddressUtxosInPages', () {
    GetAddressUtxosReply utxo(int id, int height) => GetAddressUtxosReply()
      ..address = 'tmDefaultAccountAddress'
      ..txid = _bytes(id)
      ..index = 0
      ..script = [0x51]
      ..valueZat = Int64(1000)
      ..height = Int64(height);

    // As lightwalletd answers: from the start height on, in the node's
    // order, at most the entries asked for.
    ({
      Future<List<GetAddressUtxosReply>> Function(
        List<String>, {
        required int startHeight,
        required int maxEntries,
      })
      fetch,
      List<(int, int)> pages,
    })
    server(List<GetAddressUtxosReply> utxos) {
      final pages = <(int, int)>[];
      return (
        pages: pages,
        fetch: (addresses, {required startHeight, required maxEntries}) async {
          pages.add((startHeight, maxEntries));
          return utxos
              .where((reply) => reply.height.toInt() >= startHeight)
              .take(maxEntries)
              .toList();
        },
      );
    }

    test('reads every output across pages, a height cut by a page whole '
        'again, and each output once', () async {
      final utxos = [
        utxo(1, 10),
        utxo(2, 20),
        utxo(3, 20),
        utxo(4, 30),
        utxo(5, 30),
        utxo(6, 40),
      ];
      final node = server(utxos);
      final read = await fetchAddressUtxosInPages(
        addresses: const ['tmDefaultAccountAddress'],
        fetchPage: node.fetch,
        pageSize: 3,
      );
      expect(read.map((reply) => reply.txid.first).toList()..sort(), [
        1,
        2,
        3,
        4,
        5,
        6,
      ]);
      // Each full page ends partway through a height, and the next starts
      // there.
      expect(node.pages, [(0, 3), (20, 3), (30, 3), (40, 3)]);
    });

    test(
      'reads a height with a page of outputs to itself with larger pages',
      () async {
        final utxos = [
          for (var id = 1; id <= 5; id++) utxo(id, 20),
          utxo(9, 30),
        ];
        final node = server(utxos);
        final read = await fetchAddressUtxosInPages(
          addresses: const ['tmDefaultAccountAddress'],
          fetchPage: node.fetch,
          pageSize: 2,
        );
        expect(read, hasLength(6));
        expect(node.pages, [(0, 2), (20, 2), (20, 4), (20, 8)]);
      },
    );

    test('refuses a height it cannot read in its largest page, outputs out '
        'of height order, a page larger than asked for, and more outputs than '
        'its bound', () async {
      Future<void> refused(
        Future<List<GetAddressUtxosReply>> Function() read,
        String message,
      ) => expectLater(
        read,
        throwsA(
          isA<ZcashModelException>().having(
            (e) => e.message,
            'message',
            contains(message),
          ),
        ),
      );

      final crowded = server([for (var id = 1; id <= 5; id++) utxo(id, 20)]);
      await refused(
        () => fetchAddressUtxosInPages(
          addresses: const ['tmDefaultAccountAddress'],
          fetchPage: crowded.fetch,
          pageSize: 2,
          maxPageSize: 4,
        ),
        'more than 4 unspent outputs',
      );

      final unordered = server([utxo(1, 30), utxo(2, 20)]);
      await refused(
        () => fetchAddressUtxosInPages(
          addresses: const ['tmDefaultAccountAddress'],
          fetchPage: unordered.fetch,
          pageSize: 5,
        ),
        'out of the order of their heights',
      );

      await refused(
        () => fetchAddressUtxosInPages(
          addresses: const ['tmDefaultAccountAddress'],
          fetchPage:
              (addresses, {required startHeight, required maxEntries}) async =>
                  [utxo(1, 10), utxo(2, 11), utxo(3, 12)],
          pageSize: 2,
        ),
        'where 2 were asked for',
      );

      final many = server([for (var id = 1; id <= 5; id++) utxo(id, id * 10)]);
      await refused(
        () => fetchAddressUtxosInPages(
          addresses: const ['tmDefaultAccountAddress'],
          fetchPage: many.fetch,
          pageSize: 2,
          maxUtxos: 4,
        ),
        'exceeds the configured limit of 4',
      );
    });

    // A node that answers each page with a full one a height further on.
    // Past 1000 pages it stops, so that a read without end fails the test.
    ({
      Future<List<GetAddressUtxosReply>> Function(
        List<String>, {
        required int startHeight,
        required int maxEntries,
      })
      fetch,
      int Function() pages,
    })
    endless(List<GetAddressUtxosReply> Function(int startHeight) page) {
      var pages = 0;
      return (
        pages: () => pages,
        fetch: (addresses, {required startHeight, required maxEntries}) async {
          if (++pages > 1000) throw StateError('read without end');
          return page(startHeight);
        },
      );
    }

    test('refuses a full page that goes on past its start height with '
        'outputs it had all given before', () async {
      final node = endless(
        (startHeight) => [utxo(1, startHeight), utxo(2, startHeight + 1)],
      );
      await expectLater(
        fetchAddressUtxosInPages(
          addresses: const ['tmDefaultAccountAddress'],
          fetchPage: node.fetch,
          pageSize: 2,
        ),
        throwsA(
          isA<ZcashModelException>().having(
            (e) => e.message,
            'message',
            contains('that it had all returned before'),
          ),
        ),
      );
      expect(node.pages(), 2);
    });

    test('stops at the chain tip, which bounds a node that makes up new '
        'outputs for every page', () async {
      final atTip = server([utxo(1, 10), utxo(2, 40)]);
      expect(
        await fetchAddressUtxosInPages(
          addresses: const ['tmDefaultAccountAddress'],
          fetchPage: atTip.fetch,
          chainHeight: 40,
        ),
        hasLength(2),
      );

      var id = 0;
      final node = endless(
        (startHeight) => [utxo(++id, startHeight), utxo(++id, startHeight + 1)],
      );
      final read = await fetchAddressUtxosInPages(
        addresses: const ['tmDefaultAccountAddress'],
        fetchPage: node.fetch,
        pageSize: 2,
        chainHeight: 100,
      );
      expect(node.pages(), 101);
      expect(read, hasLength(201));
      expect(read.last.height.toInt(), 100);
    });

    test('leaves an output of a block mined after the tip was read to the '
        'next read', () async {
      // An honest node: the tip read first was 40, then block 41 paid the
      // wallet.
      final node = server([utxo(1, 10), utxo(2, 40), utxo(3, 41)]);
      final read = await fetchAddressUtxosInPages(
        addresses: const ['tmDefaultAccountAddress'],
        fetchPage: node.fetch,
        chainHeight: 40,
      );
      expect([for (final reply in read) reply.height.toInt()], [10, 40]);
    });

    test('reads the outputs of a lightwalletd refresh up to the tip it read '
        'first, and leaves those of a block mined since to the next', () async {
      final state = ZcashTransparentState.fromAccount(
        account: ZcashAccountMetadata(
          network: ZcashAddressNetwork.regtest,
          accountIndex: 0,
          ufvk: 'uview-regtest',
          transparentAccountXpub: 'xpub',
          receivers: const ZcashAccountReceiverSet(
            orchard: true,
            sapling: true,
            transparent: true,
            p2pkh: true,
            p2sh: false,
            unknown: 0,
            total: 3,
          ),
          receiverKinds: const [],
        ),
        viewingKeys: const ZcashViewingKeys(
          network: ZcashAddressNetwork.regtest,
          accountIndex: 0,
          transparent: ZcashTransparentViewingKeys(
            available: true,
            defaultExternalAddress: 'tmDefaultAccountAddress',
            defaultExternalIndex: 0,
          ),
          sapling: ZcashSaplingViewingKey(available: true),
          orchard: ZcashOrchardViewingKey(available: true),
        ),
      );
      // The tip read first is 100, and block 101 then paid the wallet.
      CompactBlock block(int height, {List<CompactTx> vtx = const []}) =>
          CompactBlock()
            ..height = Int64(height)
            ..hash = _bytes(height)
            ..vtx.addAll(vtx);
      final client = _UtxoClient(
        tipHeight: 100,
        utxos: [utxo(1, 90), utxo(2, 101)],
        blocks: {
          90: block(
            90,
            vtx: [
              CompactTx()
                ..index = Int64.ZERO
                ..txid = _bytes(1)
                ..vout.add(
                  TxOut()
                    ..value = Int64(1000)
                    ..scriptPubKey = [0x51],
                ),
            ],
          ),
          100: block(100),
        },
      );

      final refresh = await fetchTransparentRefreshFromLightwalletd(
        state: state,
        client: client,
        utxoPageSize: 2,
      );
      expect(refresh.chainHeight, 100);
      expect(
        [for (final output in refresh.unspentOutputs) output.protocolTxid],
        ['01' * 32],
      );
    });
  });
}

/// A lightwalletd server at [tipHeight] with [utxos], in height order, and
/// [blocks].
class _UtxoClient implements LightwalletdClient {
  _UtxoClient({
    required this.tipHeight,
    required this.utxos,
    required this.blocks,
  });

  final int tipHeight;
  final List<GetAddressUtxosReply> utxos;
  final Map<int, CompactBlock> blocks;

  @override
  Future<BlockID> getLatestBlock() async =>
      BlockID()..height = Int64(tipHeight);

  @override
  Future<List<GetAddressUtxosReply>> getAddressUtxos(
    List<String> addresses, {
    int startHeight = 0,
    int maxEntries = 0,
  }) async => utxos
      .where((reply) => reply.height.toInt() >= startHeight)
      .take(maxEntries)
      .toList();

  @override
  Future<CompactBlock> getBlock(BlockID id) async => blocks[id.height.toInt()]!;

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}
