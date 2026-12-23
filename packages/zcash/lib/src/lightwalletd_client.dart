import 'dart:typed_data';

import 'package:fixnum/fixnum.dart';
import 'package:grpc/grpc.dart';

import 'grpc/service.pbgrpc.dart' hide Duration;
import 'grpc/compact_formats.pb.dart';
import 'socks5_transport.dart';

export 'grpc/compact_formats.pb.dart';
export 'grpc/compact_formats.pbenum.dart';
export 'grpc/service.pb.dart' hide TreeState, Duration;
export 'grpc/service.pbenum.dart';
export 'socks5_transport.dart' show Socks5Exception, Socks5Proxy;

class LightwalletdClientException implements Exception {
  final String message;
  final String method;
  final String? range;
  final Object? cause;

  const LightwalletdClientException(
    this.message, {
    required this.method,
    this.range,
    this.cause,
  });

  @override
  String toString() {
    final parts = <String>[
      'LightwalletdClientException: $message',
      'method=$method',
    ];
    if (range != null) parts.add('range=$range');
    if (cause != null) parts.add('cause=$cause');
    return parts.join('\n');
  }
}

/// Whether [info] is of a server that a wallet can sync with.
///
/// [LightwalletdClient.getBlockRangeByHeight] takes version 0.5.0 of the
/// lightwallet protocol. A server of an older one leaves the transparent data
/// out of its blocks and does not say so. lightwalletd names the version since
/// its release 0.5.4, and Zaino does too.
bool servesWalletBlocks(LightdInfo info) {
  final version = RegExp(
    r'^v?(\d+)\.(\d+)\.',
  ).firstMatch(info.lightwalletProtocolVersion);
  return version != null &&
      (int.parse(version[1]!) > 0 || int.parse(version[2]!) >= 5);
}

class LightwalletdClient {
  final Future<void> Function()? _shutdown;
  final CompactTxStreamerClient _stub;
  final Duration rpcTimeout;
  var _servesWalletBlocks = false;

  LightwalletdClient._({
    Future<void> Function()? shutdown,
    required CompactTxStreamerClient stub,
    required this.rpcTimeout,
  }) : _shutdown = shutdown,
       _stub = stub;

  /// With [socksProxy], the connection is made through that SOCKS5 proxy,
  /// which also resolves [host]: Tor's, for instance.
  factory LightwalletdClient({
    String host = 'localhost',
    int port = 9067,
    bool useTls = true,
    ChannelCredentials? credentials,
    Duration rpcTimeout = const Duration(seconds: 30),
    Socks5Proxy? socksProxy,
  }) {
    if (rpcTimeout <= Duration.zero) {
      throw ArgumentError.value(rpcTimeout, 'rpcTimeout', 'must be positive');
    }
    final creds =
        credentials ??
        (useTls
            ? const ChannelCredentials.secure()
            : const ChannelCredentials.insecure());
    final options = ChannelOptions(credentials: creds);
    final channel = socksProxy == null
        ? ClientChannel(host, port: port, options: options)
        : ClientTransportConnectorChannel(
            Socks5TransportConnector(
              proxy: socksProxy,
              host: host,
              port: port,
              options: options,
            ),
            options: options,
          );
    return LightwalletdClient._(
      shutdown: channel.shutdown,
      stub: CompactTxStreamerClient(channel),
      rpcTimeout: rpcTimeout,
    );
  }

  factory LightwalletdClient.fromStub(
    CompactTxStreamerClient stub, {
    Duration rpcTimeout = const Duration(seconds: 30),
  }) {
    if (rpcTimeout <= Duration.zero) {
      throw ArgumentError.value(rpcTimeout, 'rpcTimeout', 'must be positive');
    }
    return LightwalletdClient._(stub: stub, rpcTimeout: rpcTimeout);
  }

  CallOptions get _callOptions => CallOptions(timeout: rpcTimeout);

  Future<LightdInfo> getInfo() =>
      _stub.getLightdInfo(Empty(), options: _callOptions);

  Future<BlockID> getLatestBlock() =>
      _stub.getLatestBlock(ChainSpec(), options: _callOptions);

  /// The blocks of [range]. One with pool types takes a server that
  /// [servesWalletBlocks].
  Stream<CompactBlock> getBlockRange(BlockRange range) {
    final rangeLabel = _validateHeightRange(range, method: 'GetBlockRange');
    return _getBlockRange(range, rangeLabel);
  }

  Stream<CompactBlock> _getBlockRange(
    BlockRange range,
    String rangeLabel,
  ) async* {
    if (range.poolTypes.isNotEmpty && !_servesWalletBlocks) {
      _servesWalletBlocks = servesWalletBlocks(await getInfo());
      if (!_servesWalletBlocks) {
        throw LightwalletdClientException(
          'the server does not support version 0.5.0 of the lightwallet '
          'protocol, and may leave out a pool that it is asked for',
          method: 'GetBlockRange',
          range: rangeLabel,
        );
      }
    }
    try {
      // A range is as long as its blocks are big, so the deadline is on the
      // wait for each block, not on the whole stream: a range of full blocks
      // over a slow link or Tor takes longer than any one deadline, and would
      // fail the same way each time it was asked for again. Leaving the loop
      // cancels the call.
      await for (final block
          in _stub.getBlockRange(range).timeout(rpcTimeout)) {
        yield block;
      }
    } on Object catch (error) {
      throw LightwalletdClientException(
        'gRPC stream failed',
        method: 'GetBlockRange',
        range: rangeLabel,
        cause: error,
      );
    }
  }

  /// The blocks from [start] through [end] with what the wallet database scans
  /// of them: the notes of every shielded pool, and the transparent coins,
  /// which a server leaves out unless it is asked for them. The wallet finds
  /// its coins there and never has to name its addresses to the server.
  ///
  /// Fails when the server is too old for that (see [servesWalletBlocks]), and
  /// at the first block that is incomplete or not the next one of the range.
  Stream<CompactBlock> getBlockRangeByHeight(int start, int end) async* {
    final range = BlockRange()
      ..start = (BlockID()..height = Int64(start))
      ..end = (BlockID()..height = Int64(end))
      ..poolTypes.addAll([
        PoolType.TRANSPARENT,
        PoolType.SAPLING,
        PoolType.ORCHARD,
        PoolType.IRONWOOD,
      ]);
    Never refuse(String message) => throw LightwalletdClientException(
      message,
      method: 'GetBlockRange',
      range: _rangeLabel(range),
    );
    var next = start;
    await for (final block in getBlockRange(range)) {
      if (block.height != Int64(next) || next > end) {
        refuse('the server sent block ${block.height} out of turn');
      }
      next++;
      // Every block has a coinbase transaction, which pays into some pool.
      if (block.vtx.every((tx) => tx.index != Int64.ZERO)) {
        refuse(
          'the server left the coinbase transaction out of block '
          '${block.height}, so other transparent transactions may be missing',
        );
      }
      yield block;
    }
  }

  Future<TreeState> getTreeStateAtHeight(int height) =>
      getTreeState(BlockID()..height = Int64(height));

  Future<int> getTipHeight() async => (await getLatestBlock()).height.toInt();

  Future<RawTransaction> getTransaction(TxFilter filter) =>
      _stub.getTransaction(filter);

  Future<SendResponse> sendTransaction(Uint8List txBytes) {
    final raw = RawTransaction()..data = txBytes;
    return _stub.sendTransaction(raw);
  }

  Future<TreeState> getTreeState(BlockID id) => _stub.getTreeState(id);

  Future<void> close() async => _shutdown?.call();
}

String _validateHeightRange(BlockRange range, {required String method}) {
  if (!range.hasStart() || !range.hasEnd()) {
    throw LightwalletdClientException(
      'block range must include start and end heights',
      method: method,
      range: _rangeLabel(range),
    );
  }
  if (!range.start.hasHeight() || !range.end.hasHeight()) {
    throw LightwalletdClientException(
      'block range must use heights, not hashes',
      method: method,
      range: _rangeLabel(range),
    );
  }
  final start = range.start.height;
  final end = range.end.height;
  if (end < start) {
    throw LightwalletdClientException(
      'block range end must be greater than or equal to start',
      method: method,
      range: _rangeLabel(range),
    );
  }
  return _rangeLabel(range);
}

String _rangeLabel(BlockRange range) {
  String idLabel(BlockID id, bool hasId) {
    if (!hasId) return 'missing';
    if (id.hasHeight()) return id.height.toString();
    if (id.hasHash()) return 'hash:${id.hash.length}bytes';
    return 'unset';
  }

  return '${idLabel(range.start, range.hasStart())}..'
      '${idLabel(range.end, range.hasEnd())}';
}
