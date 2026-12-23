import 'dart:async';
import 'dart:io';
import 'dart:typed_data';

import 'package:fixnum/fixnum.dart';
import 'package:grpc/grpc.dart';
import 'package:test/test.dart';
import 'package:zcash/zcash.dart' hide TreeState;
import 'package:zcash/lightwalletd_protos.dart' as lwd show TreeState, Duration;
import 'package:zcash/lightwalletd_protos.dart'
    show
        CompactTxStreamerServiceBase,
        LightdInfo,
        BlockID,
        ChainSpec,
        BlockRange,
        RawTransaction,
        TxFilter,
        SendResponse,
        TransparentAddressBlockFilter,
        Balance,
        AddressList,
        Address,
        GetMempoolTxRequest,
        Empty,
        SubtreeRoot,
        GetSubtreeRootsArg,
        GetAddressUtxosReplyList,
        GetAddressUtxosArg,
        GetAddressUtxosReply,
        PoolType,
        PingResponse;

Server? _server;
LightwalletdClient? _client;

Future<void> _startServer(_FakeStreamer fake) async {
  _server = Server.create(services: [fake]);
  await _server!.serve(address: InternetAddress.loopbackIPv4, port: 0);
  _client = LightwalletdClient(
    host: 'localhost',
    port: _server!.port!,
    useTls: false,
  );
}

Future<void> _stopServer() async {
  await _client?.close();
  await _server?.shutdown();
}

void main() {
  group('LightwalletdClient.getInfo', () {
    setUp(
      () => _startServer(
        _FakeStreamer(
          lightdInfo: LightdInfo()
            ..version = '0.4.1'
            ..vendor = 'ECC LightWalletD'
            ..chainName = 'main'
            ..blockHeight = Int64(2500000)
            ..saplingActivationHeight = Int64(419200),
        ),
      ),
    );

    tearDown(_stopServer);

    test('deserialises LightdInfo fields', () async {
      final info = await _client!.getInfo();
      expect(info.version, '0.4.1');
      expect(info.vendor, 'ECC LightWalletD');
      expect(info.chainName, 'main');
      expect(info.blockHeight, Int64(2500000));
      expect(info.saplingActivationHeight, Int64(419200));
    });
  });

  group('LightwalletdClient through a SOCKS5 proxy', () {
    late Server server;
    late _FakeSocks5 proxy;
    LightwalletdClient? client;

    setUp(() async {
      server = Server.create(
        services: [
          _FakeStreamer(
            lightdInfo: LightdInfo()..chainName = 'main',
            blocks: [
              for (var height = 1; height <= 3; height++)
                CompactBlock()..height = Int64(height),
            ],
          ),
        ],
      );
      await server.serve(address: InternetAddress.loopbackIPv4, port: 0);
    });

    tearDown(() async {
      await client?.close();
      await proxy.close();
      await server.shutdown();
    });

    LightwalletdClient through(_FakeSocks5 started) =>
        client = LightwalletdClient(
          // A name only the proxy can resolve.
          host: 'lightwalletd.invalid',
          port: 9067,
          useTls: false,
          socksProxy: Socks5Proxy(
            host: InternetAddress.loopbackIPv4,
            port: started.port,
          ),
        );

    LightwalletdClient withCredentials(_FakeSocks5 started) =>
        client = LightwalletdClient(
          host: 'lightwalletd.invalid',
          port: 9067,
          useTls: false,
          socksProxy: Socks5Proxy(
            host: InternetAddress.loopbackIPv4,
            port: started.port,
            username: 'migration',
            password: 'f00d',
          ),
        );

    test('asks the proxy for the host by name and talks through it', () async {
      proxy = await _FakeSocks5.start(target: server.port!);
      final client = through(proxy);

      expect((await client.getInfo()).chainName, 'main');
      final range = BlockRange()
        ..start = (BlockID()..height = Int64(1))
        ..end = (BlockID()..height = Int64(3));
      expect(
        [
          await for (final block in client.getBlockRange(range))
            block.height.toInt(),
        ],
        [1, 2, 3],
      );
      expect(proxy.requests, [('lightwalletd.invalid', 9067)]);
    });

    test('fails the call when the proxy refuses the connection', () async {
      proxy = await _FakeSocks5.start(target: server.port!, reply: 5);
      final client = through(proxy);

      await expectLater(
        client.getInfo(),
        throwsA(
          isA<GrpcError>().having(
            (error) => error.message,
            'message',
            contains('connection refused'),
          ),
        ),
      );
      expect(proxy.requests, isNotEmpty);
    });

    test('fails the call when the proxy wants authentication', () async {
      proxy = await _FakeSocks5.start(target: server.port!, method: 2);
      final client = through(proxy);

      await expectLater(
        client.getInfo(),
        throwsA(
          isA<GrpcError>().having(
            (error) => error.message,
            'message',
            contains('without authentication'),
          ),
        ),
      );
      expect(proxy.requests, isEmpty);
    });

    test('authenticates with the credentials it is given', () async {
      proxy = await _FakeSocks5.start(target: server.port!, method: 2);
      final client = withCredentials(proxy);

      expect((await client.getInfo()).chainName, 'main');
      expect(proxy.offered, [2]);
      expect(proxy.credentials, [('migration', 'f00d')]);
      expect(proxy.requests, [('lightwalletd.invalid', 9067)]);
    });

    test('fails the call when the proxy refuses the credentials', () async {
      proxy = await _FakeSocks5.start(
        target: server.port!,
        method: 2,
        authStatus: 1,
      );
      final client = withCredentials(proxy);

      await expectLater(
        client.getInfo(),
        throwsA(
          isA<GrpcError>().having(
            (error) => error.message,
            'message',
            contains('refused the credentials'),
          ),
        ),
      );
      expect(proxy.requests, isEmpty);
    });
  });

  group('LightwalletdClient Orchard parsed-only fields', () {
    setUp(
      () => _startServer(
        _FakeStreamer(
          treeState: lwd.TreeState()
            ..height = Int64(123)
            ..hash = 'tree-hash'
            ..saplingTree = 'sapling-tree'
            ..orchardTree = 'orchard-tree',
        ),
      ),
    );

    tearDown(_stopServer);

    test('getTreeState returns Orchard tree data', () async {
      final state = await _client!.getTreeState(BlockID()..height = Int64(123));

      expect(state.orchardTree, 'orchard-tree');
    });

    test('getBlockRange preserves Orchard actions and metadata', () async {
      await _stopServer();
      await _startServer(
        _FakeStreamer(
          blocks: [
            CompactBlock()
              ..height = Int64(200)
              ..chainMetadata = (ChainMetadata()
                ..orchardCommitmentTreeSize = 88)
              ..vtx.add(
                CompactTx()
                  ..actions.add(
                    CompactOrchardAction()
                      ..nullifier = [9]
                      ..cmx = [10]
                      ..ephemeralKey = [11]
                      ..ciphertext = [12],
                  ),
              ),
          ],
        ),
      );
      final range = BlockRange()
        ..start = (BlockID()..height = Int64(200))
        ..end = (BlockID()..height = Int64(200));

      final blocks = await _client!.getBlockRange(range).toList();

      expect(blocks.single.height, Int64(200));
      expect(blocks.single.vtx.single.actions, hasLength(1));
      expect(blocks.single.chainMetadata.orchardCommitmentTreeSize, 88);
    });
  });

  group('LightwalletdClient Ironwood (NU6.3) wire fields', () {
    setUp(
      () => _startServer(
        _FakeStreamer(
          treeState: lwd.TreeState()
            ..height = Int64(3428143)
            ..hash = 'ironwood-activation-hash'
            ..saplingTree = 'sapling-tree'
            ..orchardTree = 'orchard-tree'
            ..ironwoodTree = 'ironwood-tree',
        ),
      ),
    );

    tearDown(_stopServer);

    test('getTreeState carries the Ironwood tree over the wire', () async {
      final state = await _client!.getTreeState(
        BlockID()..height = Int64(3428143),
      );
      expect(state.ironwoodTree, 'ironwood-tree');
      expect(state.hasIronwoodTree(), isTrue);
      expect(state.orchardTree, 'orchard-tree');
      expect(state.orchardTree, isNot(state.ironwoodTree));
    });

    test('a server that omits the Ironwood tree reports absence', () async {
      await _stopServer();
      await _startServer(
        _FakeStreamer(
          treeState: lwd.TreeState()
            ..height = Int64(3428142)
            ..orchardTree = 'orchard-tree',
        ),
      );
      // Empty is the proto3 default, not an empty-tree anchor.
      final state = await _client!.getTreeStateAtHeight(3428142);
      expect(state.hasIronwoodTree(), isFalse);
      expect(state.ironwoodTree, isEmpty);
    });

    test('compact blocks carry Ironwood actions in their own field', () async {
      await _stopServer();
      await _startServer(
        _FakeStreamer(
          blocks: [
            CompactBlock()
              ..height = Int64(3428144)
              ..chainMetadata = (ChainMetadata()
                ..orchardCommitmentTreeSize = 88
                ..ironwoodCommitmentTreeSize = 5)
              ..vtx.add(
                CompactTx()
                  ..actions.add(
                    CompactOrchardAction()
                      ..nullifier = [1]
                      ..cmx = [2]
                      ..ephemeralKey = [3]
                      ..ciphertext = [4],
                  )
                  ..ironwoodActions.add(
                    CompactOrchardAction()
                      ..nullifier = [5]
                      ..cmx = [6]
                      ..ephemeralKey = [7]
                      ..ciphertext = [8],
                  ),
              ),
          ],
        ),
      );
      final range = BlockRange()
        ..start = (BlockID()..height = Int64(3428144))
        ..end = (BlockID()..height = Int64(3428144));

      final blocks = await _client!.getBlockRange(range).toList();
      final tx = blocks.single.vtx.single;

      expect(tx.actions, hasLength(1));
      expect(tx.ironwoodActions, hasLength(1));
      expect(tx.actions.single.nullifier, [1]);
      expect(tx.ironwoodActions.single.nullifier, [5]);
      expect(blocks.single.chainMetadata.orchardCommitmentTreeSize, 88);
      expect(blocks.single.chainMetadata.ironwoodCommitmentTreeSize, 5);
    });
  });

  group('LightwalletdClient.getBlockRange', () {
    setUp(() {
      final blocks = List.generate(
        5,
        (i) => CompactBlock()
          ..height = Int64(100 + i)
          ..protoVersion = 1,
      );
      return _startServer(_FakeStreamer(blocks: blocks));
    });

    tearDown(_stopServer);

    test(
      'takes a range longer than the deadline while blocks keep coming',
      () async {
        final server = Server.create(
          services: [
            _FakeStreamer(
              blocks: [
                for (var height = 1; height <= 6; height++)
                  CompactBlock()..height = Int64(height),
              ],
              blockDelay: const Duration(milliseconds: 150),
            ),
          ],
        );
        await server.serve(address: InternetAddress.loopbackIPv4, port: 0);
        final client = LightwalletdClient(
          host: 'localhost',
          port: server.port!,
          useTls: false,
          rpcTimeout: const Duration(milliseconds: 500),
        );
        addTearDown(() async {
          await client.close();
          await server.shutdown();
        });
        final range = BlockRange()
          ..start = (BlockID()..height = Int64(1))
          ..end = (BlockID()..height = Int64(6));

        final blocks = await client.getBlockRange(range).toList();

        expect(blocks.map((b) => b.height.toInt()), [1, 2, 3, 4, 5, 6]);
      },
    );

    test('fails a range whose next block does not come in time', () async {
      final server = Server.create(
        services: [
          _FakeStreamer(
            blocks: [CompactBlock()..height = Int64(1)],
            blockDelay: const Duration(seconds: 2),
          ),
        ],
      );
      await server.serve(address: InternetAddress.loopbackIPv4, port: 0);
      final client = LightwalletdClient(
        host: 'localhost',
        port: server.port!,
        useTls: false,
        rpcTimeout: const Duration(milliseconds: 300),
      );
      addTearDown(() async {
        await client.close();
        await server.shutdown();
      });
      final range = BlockRange()
        ..start = (BlockID()..height = Int64(1))
        ..end = (BlockID()..height = Int64(1));

      await expectLater(
        client.getBlockRange(range).toList(),
        throwsA(
          isA<LightwalletdClientException>().having(
            (e) => e.cause,
            'cause',
            isA<TimeoutException>(),
          ),
        ),
      );
    });

    test('emits the expected number of CompactBlocks', () async {
      final range = BlockRange()
        ..start = (BlockID()..height = Int64(100))
        ..end = (BlockID()..height = Int64(104));
      final blocks = await _client!.getBlockRange(range).toList();
      expect(blocks, hasLength(5));
      expect(blocks.first.height, Int64(100));
      expect(blocks.last.height, Int64(104));
    });

    test('asks an old server for the blocks but not for pools', () async {
      final range = BlockRange()
        ..start = (BlockID()..height = Int64(100))
        ..end = (BlockID()..height = Int64(104));
      expect(await _client!.getBlockRange(range).toList(), hasLength(5));
      range.poolTypes.add(PoolType.SAPLING);
      await expectLater(
        _client!.getBlockRange(range).toList(),
        throwsA(isA<LightwalletdClientException>()),
      );
    });

    test('allows the inclusive genesis range 0..0', () async {
      await _stopServer();
      await _startServer(
        _FakeStreamer(blocks: [CompactBlock()..height = Int64.ZERO]),
      );
      final range = BlockRange()
        ..start = (BlockID()..height = Int64.ZERO)
        ..end = (BlockID()..height = Int64.ZERO);

      final blocks = await _client!.getBlockRange(range).toList();

      expect(blocks, hasLength(1));
      expect(blocks.single.height, Int64.ZERO);
    });

    test('rejects inverted height ranges with method and range context', () {
      final range = BlockRange()
        ..start = (BlockID()..height = Int64(7))
        ..end = (BlockID()..height = Int64(3));

      expect(
        () => _client!.getBlockRange(range),
        throwsA(
          isA<LightwalletdClientException>()
              .having((e) => e.method, 'method', 'GetBlockRange')
              .having((e) => e.range, 'range', '7..3')
              .having((e) => e.toString(), 'message', contains('7..3')),
        ),
      );
    });

    test('wraps stream failures with method and range context', () async {
      await _stopServer();
      await _startServer(
        _FakeStreamer(rangeError: GrpcError.unavailable('backend offline')),
      );
      final range = BlockRange()
        ..start = (BlockID()..height = Int64(2))
        ..end = (BlockID()..height = Int64(4));

      expect(
        _client!.getBlockRange(range).toList(),
        throwsA(
          isA<LightwalletdClientException>()
              .having((e) => e.method, 'method', 'GetBlockRange')
              .having((e) => e.range, 'range', '2..4')
              .having((e) => e.cause, 'cause', isA<GrpcError>()),
        ),
      );
    });
  });

  group('LightwalletdClient.getBlockRangeByHeight', () {
    CompactBlock block(int height, {int firstIndex = 0}) => CompactBlock()
      ..height = Int64(height)
      ..vtx.add(CompactTx()..index = Int64(firstIndex));

    Future<_FakeStreamer> serve(
      List<CompactBlock> blocks, {
      String version = 'v0.5.0',
    }) async {
      final fake = _FakeStreamer(
        lightdInfo: LightdInfo()..lightwalletProtocolVersion = version,
        blocks: blocks,
      );
      await _startServer(fake);
      return fake;
    }

    tearDown(_stopServer);

    test('asks for every pool, and for the version once', () async {
      final fake = await serve([block(100), block(101)]);
      for (var i = 0; i < 2; i++) {
        final blocks = await _client!.getBlockRangeByHeight(100, 101).toList();
        expect(blocks.map((b) => b.height.toInt()), [100, 101]);
      }
      expect(fake.lastBlockRangeRequest!.start.height.toInt(), 100);
      expect(fake.lastBlockRangeRequest!.end.height.toInt(), 101);
      final pools = fake.lastBlockRangeRequest!.poolTypes;
      expect(pools, [
        PoolType.TRANSPARENT,
        PoolType.SAPLING,
        PoolType.ORCHARD,
        PoolType.IRONWOOD,
      ]);
      expect(pools.map((pool) => pool.value), [1, 2, 3, 4]);
      expect(fake.infoRequests, 1);
    });

    test('takes a server of a later version', () async {
      for (final version in ['v0.6.0', '0.10.2', 'v1.0.0-rc.1']) {
        final fake = await serve([block(100)], version: version);
        expect(servesWalletBlocks(fake.lightdInfo!), isTrue, reason: version);
        final blocks = await _client!.getBlockRangeByHeight(100, 100).toList();
        expect(blocks, hasLength(1), reason: version);
        await _stopServer();
      }
    });

    test('refuses a server that does not know every pool', () async {
      for (final version in ['', 'unknown', 'v0.3.6', 'v0.4.9']) {
        final fake = await serve([block(100)], version: version);
        expect(servesWalletBlocks(fake.lightdInfo!), isFalse, reason: version);
        await expectLater(
          _client!.getBlockRangeByHeight(100, 100).toList(),
          throwsA(
            isA<LightwalletdClientException>().having(
              (error) => error.message,
              'message',
              contains('0.5.0'),
            ),
          ),
          reason: version,
        );
        expect(fake.lastBlockRangeRequest, isNull, reason: version);
        await _stopServer();
      }
    });

    test('refuses a block that is not the next one of the range', () async {
      for (final heights in [
        [101],
        [100, 100],
        [100, 102],
        // More than was asked for.
        [100, 101, 102],
      ]) {
        await serve([for (final height in heights) block(height)]);
        final got = <int>[];
        await expectLater(
          _client!
              .getBlockRangeByHeight(100, 101)
              .map((block) => got.add(block.height.toInt()))
              .toList(),
          throwsA(
            isA<LightwalletdClientException>().having(
              (error) => error.message,
              'message',
              contains('block ${heights.last} out of turn'),
            ),
          ),
          reason: '$heights',
        );
        expect(got, heights.sublist(0, heights.length - 1));
        await _stopServer();
      }
    });

    test('refuses a block without its coinbase transaction', () async {
      final incomplete = [
        block(101, firstIndex: 1),
        CompactBlock()..height = Int64(101),
      ];
      for (final second in incomplete) {
        await serve([block(100), second]);
        await expectLater(
          _client!.getBlockRangeByHeight(100, 101).toList(),
          throwsA(
            isA<LightwalletdClientException>().having(
              (error) => error.message,
              'message',
              contains('coinbase transaction out of block 101'),
            ),
          ),
        );
        await _stopServer();
      }
    });
  });

  group('LightwalletdClient.sendTransaction', () {
    setUp(
      () => _startServer(
        _FakeStreamer(
          sendResponse: SendResponse()
            ..errorCode = 0
            ..errorMessage = '',
        ),
      ),
    );

    tearDown(_stopServer);

    test('returns SendResponse with error code 0 on success', () async {
      final txBytes = Uint8List.fromList([0xde, 0xad, 0xbe, 0xef]);
      final resp = await _client!.sendTransaction(txBytes);
      expect(resp.errorCode, 0);
      expect(resp.errorMessage, isEmpty);
    });

    test('returns non-zero error code on rejection', () async {
      await _stopServer();
      await _startServer(
        _FakeStreamer(
          sendResponse: SendResponse()
            ..errorCode = -1
            ..errorMessage = 'invalid transaction',
        ),
      );
      final resp = await _client!.sendTransaction(Uint8List(0));
      expect(resp.errorCode, -1);
      expect(resp.errorMessage, 'invalid transaction');
    });
  });
}

class _FakeStreamer extends CompactTxStreamerServiceBase {
  final LightdInfo? lightdInfo;
  final List<CompactBlock>? blocks;
  final SendResponse? sendResponse;
  final lwd.TreeState? treeState;
  final Object? rangeError;

  /// How long each block of a range takes to come.
  final Duration? blockDelay;
  BlockRange? lastBlockRangeRequest;
  var infoRequests = 0;

  _FakeStreamer({
    this.lightdInfo,
    this.blocks,
    this.sendResponse,
    this.treeState,
    this.rangeError,
    this.blockDelay,
  });

  @override
  Future<LightdInfo> getLightdInfo(ServiceCall call, Empty request) async {
    infoRequests++;
    return lightdInfo ?? LightdInfo();
  }

  @override
  Future<BlockID> getLatestBlock(ServiceCall call, ChainSpec request) async =>
      BlockID()..height = Int64(0);

  @override
  Future<CompactBlock> getBlock(ServiceCall call, BlockID request) async =>
      CompactBlock();

  @override
  Future<CompactBlock> getBlockNullifiers(
    ServiceCall call,
    BlockID request,
  ) async => CompactBlock();

  @override
  Stream<CompactBlock> getBlockRange(ServiceCall call, BlockRange request) {
    lastBlockRangeRequest = request.deepCopy();
    final error = rangeError;
    if (error != null) return Stream<CompactBlock>.error(error);
    final delay = blockDelay;
    if (delay == null) return Stream.fromIterable(blocks ?? []);
    return Stream.fromIterable(
      blocks ?? [],
    ).asyncMap((block) => Future.delayed(delay, () => block));
  }

  @override
  Stream<CompactBlock> getBlockRangeNullifiers(
    ServiceCall call,
    BlockRange request,
  ) => const Stream.empty();

  @override
  Future<RawTransaction> getTransaction(
    ServiceCall call,
    TxFilter request,
  ) async => RawTransaction();

  @override
  Future<SendResponse> sendTransaction(
    ServiceCall call,
    RawTransaction request,
  ) async => sendResponse ?? SendResponse();

  @override
  Stream<RawTransaction> getTaddressTxids(
    ServiceCall call,
    TransparentAddressBlockFilter request,
  ) => const Stream.empty();

  @override
  Stream<RawTransaction> getTaddressTransactions(
    ServiceCall call,
    TransparentAddressBlockFilter request,
  ) => const Stream.empty();

  @override
  Future<Balance> getTaddressBalance(
    ServiceCall call,
    AddressList request,
  ) async => Balance();

  @override
  Future<Balance> getTaddressBalanceStream(
    ServiceCall call,
    Stream<Address> request,
  ) async => Balance();

  @override
  Stream<CompactTx> getMempoolTx(
    ServiceCall call,
    GetMempoolTxRequest request,
  ) => const Stream.empty();

  @override
  Stream<RawTransaction> getMempoolStream(ServiceCall call, Empty request) =>
      const Stream.empty();

  @override
  Future<lwd.TreeState> getTreeState(ServiceCall call, BlockID request) async =>
      treeState ?? lwd.TreeState();

  @override
  Future<lwd.TreeState> getLatestTreeState(
    ServiceCall call,
    Empty request,
  ) async => lwd.TreeState();

  @override
  Stream<SubtreeRoot> getSubtreeRoots(
    ServiceCall call,
    GetSubtreeRootsArg request,
  ) => const Stream.empty();

  @override
  Future<GetAddressUtxosReplyList> getAddressUtxos(
    ServiceCall call,
    GetAddressUtxosArg request,
  ) async => GetAddressUtxosReplyList();

  @override
  Stream<GetAddressUtxosReply> getAddressUtxosStream(
    ServiceCall call,
    GetAddressUtxosArg request,
  ) => const Stream.empty();

  @override
  Future<PingResponse> ping(ServiceCall call, lwd.Duration request) async =>
      PingResponse();
}

/// A SOCKS5 proxy that forwards every connection to the local port
/// [target], whatever host it is asked for, and records what it was asked.
class _FakeSocks5 {
  _FakeSocks5._(
    this._server,
    this.target,
    this.reply,
    this.method,
    this.authStatus,
  );

  static Future<_FakeSocks5> start({
    required int target,
    int reply = 0,
    int method = 0,
    int authStatus = 0,
  }) async {
    final proxy = _FakeSocks5._(
      await ServerSocket.bind(InternetAddress.loopbackIPv4, 0),
      target,
      reply,
      method,
      authStatus,
    );
    proxy._server.listen(proxy._serve);
    return proxy;
  }

  final ServerSocket _server;
  final int target;

  /// The reply code to a CONNECT: 0 grants it.
  final int reply;

  /// The authentication method chosen: 0 is none, 2 a username and
  /// password.
  final int method;

  /// The answer to a username and password: 0 accepts them.
  final int authStatus;
  final requests = <(String, int)>[];

  /// The authentication method each connection offered.
  final offered = <int>[];

  /// The username and password each authenticated connection gave.
  final credentials = <(String, String)>[];
  final _sockets = <Socket>[];

  int get port => _server.port;

  Future<void> close() async {
    await _server.close();
    for (final socket in _sockets) {
      socket.destroy();
    }
  }

  void _serve(Socket client) {
    _sockets.add(client);
    final buffer = BytesBuilder();
    Socket? upstream;
    var greeted = false;
    var authenticated = false;
    var connecting = false;
    client.listen((data) async {
      if (upstream case final upstream?) {
        upstream.add(data);
        return;
      }
      buffer.add(data);
      if (connecting) return;
      if (!greeted) {
        if (buffer.length < 3) return;
        final greeting = buffer.takeBytes();
        expect(greeting.sublist(0, 2), [5, 1]);
        offered.add(greeting[2]);
        buffer.add(greeting.sublist(3));
        greeted = true;
        client.add([5, method]);
        if (method != 0 && method != 2) return;
        if (method == 0 && greeting[2] != 0) return;
      }
      if (method == 2 && !authenticated) {
        final bytes = buffer.toBytes();
        if (bytes.length < 2 || bytes.length < 3 + bytes[1]) return;
        final userEnd = 2 + bytes[1];
        if (bytes.length < userEnd + 1 + bytes[userEnd]) return;
        final passEnd = userEnd + 1 + bytes[userEnd];
        expect(bytes[0], 1);
        credentials.add((
          String.fromCharCodes(bytes.sublist(2, userEnd)),
          String.fromCharCodes(bytes.sublist(userEnd + 1, passEnd)),
        ));
        buffer.clear();
        buffer.add(bytes.sublist(passEnd));
        authenticated = true;
        client.add([1, authStatus]);
        if (authStatus != 0) {
          await client.close();
          return;
        }
      }
      final bytes = buffer.toBytes();
      if (bytes.length < 5 || bytes.length < 7 + bytes[4]) return;
      expect(bytes.sublist(0, 4), [5, 1, 0, 3]);
      final end = 5 + bytes[4];
      requests.add((
        String.fromCharCodes(bytes.sublist(5, end)),
        bytes[end] << 8 | bytes[end + 1],
      ));
      if (reply != 0) {
        client.add([5, reply, 0, 1, 0, 0, 0, 0, 0, 0]);
        await client.close();
        return;
      }
      connecting = true;
      final connected = await Socket.connect(
        InternetAddress.loopbackIPv4,
        target,
      );
      _sockets.add(connected);
      // The bound address as a host name, sent a byte at a time.
      for (final byte in [5, 0, 0, 3, 5, ...'bound'.codeUnits, 0x12, 0x34]) {
        client.add([byte]);
        await client.flush();
      }
      connected.add(buffer.takeBytes().sublist(end + 2));
      connected.listen(client.add, onDone: client.destroy);
      upstream = connected;
    }, onError: (_) {});
  }
}
