import 'package:fixnum/fixnum.dart';

import '../lightwalletd_client.dart';
import 'address.dart';
import 'spend.dart';
import 'transparent_state.dart';

Future<ZcashTransparentRefresh> fetchTransparentRefresh({
  required ZcashTransparentState state,
  required Future<BlockID> Function() latestBlock,
  required Future<List<GetAddressUtxosReply>> Function(List<String> addresses)
  fetchUtxos,
  required Future<CompactBlock> Function(int height) fetchBlockAtHeight,
  required Future<List<CompactBlock>> Function(int start, int end) fetchRange,
  int maxRangeSize = 1000,
  int? maxUtxos = 10000,
  Set<String> knownSpentOutpoints = const {},
}) async {
  if (state.addresses.isEmpty) {
    throw const ZcashModelException(
      'transparent refresh requires at least one discovered receiver',
    );
  }
  if (maxRangeSize < 1) {
    throw ArgumentError.value(maxRangeSize, 'maxRangeSize', 'must be positive');
  }
  if (maxUtxos != null && maxUtxos < 1) {
    throw ArgumentError.value(maxUtxos, 'maxUtxos', 'must be positive');
  }
  final tip = await latestBlock();
  if (!tip.hasHeight()) {
    throw const ZcashModelException(
      'lightwalletd latest block did not include a height',
    );
  }
  final chainHeight = tip.height.toInt();
  final replies = await fetchUtxos(state.addresses);
  if (maxUtxos != null && replies.length > maxUtxos) {
    throw ZcashModelException(
      'transparent UTXO snapshot exceeds the configured limit of $maxUtxos',
    );
  }
  final previousHeight = state.refreshedThroughHeight;
  // The blocks the refresh is built from: the tip, the block of the refresh
  // before this one, and the block of each unspent output. The blocks since
  // that refresh are read only for the spends of the outputs it saw unspent
  // and that the node no longer has, and only until each is found: after a
  // long pause they are many, and with their transparent data they are
  // large. A block read for them is let go, with its hash kept if it holds
  // one. An output that is still unspent was spent in none of them, and
  // one that was received and spent since is in the history the wallet
  // reads by address. That history also holds the spends of most outputs
  // the node no longer has: those in [knownSpentOutpoints] are not looked
  // for, and with all of them known no block between is read.
  final requiredHeights = <int>{
    chainHeight,
    ?previousHeight,
    for (final reply in replies) reply.height.toInt(),
  };
  final trackedOutpoints = {
    for (final output in state.outputs) output.outpoint,
  };
  final unspentAtTip = {
    for (final reply in replies)
      if (reply.txid.length == 32) '${_hex(reply.txid)}:${reply.index}',
  };
  final relevantOutpoints = <String>{
    for (final output in state.outputs)
      if (output.spendState == ZcashTransparentSpendState.unspent &&
          !unspentAtTip.contains(output.outpoint) &&
          !knownSpentOutpoints.contains(output.outpoint))
        output.outpoint,
  };
  final foundSpends = <String>{};
  final blocks = <int, CompactBlock>{};
  final passedSpends = <ZcashTransparentSpendObservation>[];
  final passedHashes = <int, String>{};

  void addBlock(CompactBlock block, {required int expectedHeight}) {
    final height = block.height.toInt();
    if (height != expectedHeight) {
      throw ZcashModelException(
        'lightwalletd returned compact block $height when height '
        '$expectedHeight was requested',
      );
    }
    final previous = blocks[height];
    if (previous != null && !_bytesEqual(previous.hash, block.hash)) {
      throw ZcashModelException(
        'lightwalletd returned two canonical hashes for height $height',
      );
    }
    if (requiredHeights.contains(height)) {
      blocks[height] = block;
      return;
    }
    final spends = _spendsIn(block, relevantOutpoints);
    if (spends.isEmpty) return;
    passedSpends.addAll(spends);
    passedHashes[height] = spends.first.blockHash;
  }

  void noteSpends(CompactBlock block) {
    for (final spend in _spendsIn(block, relevantOutpoints)) {
      foundSpends.add(spend.spentOutpoint);
    }
  }

  if (previousHeight != null &&
      chainHeight > previousHeight &&
      relevantOutpoints.isNotEmpty) {
    for (
      var start = previousHeight + 1;
      start <= chainHeight && foundSpends.length < relevantOutpoints.length;
      start += maxRangeSize
    ) {
      final end = start + maxRangeSize - 1 < chainHeight
          ? start + maxRangeSize - 1
          : chainHeight;
      final range = await fetchRange(start, end);
      final byHeight = {for (final block in range) block.height.toInt(): block};
      for (var height = start; height <= end; height++) {
        final block = byHeight[height];
        if (block == null || byHeight.length != range.length) {
          throw ZcashModelException(
            'lightwalletd omitted or duplicated a compact block in '
            'transparent refresh range $start-$end',
          );
        }
        addBlock(block, expectedHeight: height);
        noteSpends(block);
      }
    }
  }

  for (final height in requiredHeights.toList()..sort()) {
    if (blocks.containsKey(height)) continue;
    addBlock(await fetchBlockAtHeight(height), expectedHeight: height);
  }

  final kept = buildTransparentRefreshFromLightwalletd(
    network: state.network,
    accountFingerprint: state.accountFingerprint,
    queriedAddresses: state.addresses,
    chainHeight: chainHeight,
    blocks: [
      for (final height in (blocks.keys.toList()..sort())) blocks[height]!,
    ],
    replies: replies,
    trackedOutpoints: trackedOutpoints,
  );
  if (passedSpends.isEmpty) return kept;
  return ZcashTransparentRefresh(
    network: kept.network,
    accountFingerprint: kept.accountFingerprint,
    queriedAddresses: kept.queriedAddresses,
    chainHeight: kept.chainHeight,
    chainTipHash: kept.chainTipHash,
    canonicalBlockHashes: {...passedHashes, ...kept.canonicalBlockHashes},
    unspentOutputs: kept.unspentOutputs,
    // In the order of the chain, as when every block was kept.
    observedSpends: [...passedSpends, ...kept.observedSpends]
      ..sort((a, b) => a.spentHeight.compareTo(b.spentHeight)),
  );
}

/// The spends of [relevantOutpoints] in [block].
List<ZcashTransparentSpendObservation> _spendsIn(
  CompactBlock block,
  Set<String> relevantOutpoints,
) {
  final spends = <ZcashTransparentSpendObservation>[];
  final height = block.height.toInt();
  String? blockHash;
  for (final transaction in block.vtx) {
    if (transaction.vin.isEmpty) continue;
    String? spendingTxid;
    for (final input in transaction.vin) {
      final outpoint =
          '${_hex32(input.prevoutTxid, 'transparent prevout txid')}:'
          '${input.prevoutIndex}';
      if (!relevantOutpoints.contains(outpoint)) continue;
      spends.add(
        ZcashTransparentSpendObservation(
          spentOutpoint: outpoint,
          spendingProtocolTxid: spendingTxid ??= _hex32(
            transaction.txid,
            'transparent spending txid',
          ),
          spentHeight: height,
          blockHash: blockHash ??= _hex32(block.hash, 'compact block hash'),
          blockTime: block.hasTime() && block.time > 0 ? block.time : null,
          feeZatoshis: transaction.hasFee() ? transaction.fee : null,
        ),
      );
    }
  }
  return spends;
}

/// Every unspent output of [addresses], read [pageSize] at a time in the
/// order of their heights, which is the order zcashd and Zebra give them in
/// (Zebra pages them itself past a bound). A full page can end partway
/// through the outputs of its last height, so the next page starts at that
/// height and reads it again whole. A height with a page of outputs to
/// itself is read again with a page twice as large, up to [maxPageSize].
/// [maxUtxos], when set, bounds them all, and [chainHeight], when set, is
/// the height of the tip they are read at: the read stops at the first
/// output above it, which a block mined since the tip was read can pay, and
/// leaves it to the next read.
///
/// A full page that goes on past the height it starts at has to give an
/// output the pages before it did not: none of them read past that height.
/// One that gives none is the node repeating itself, and is refused, where
/// following it would read for as long as the node answers.
Future<List<GetAddressUtxosReply>> fetchAddressUtxosInPages({
  required List<String> addresses,
  required Future<List<GetAddressUtxosReply>> Function(
    List<String> addresses, {
    required int startHeight,
    required int maxEntries,
  })
  fetchPage,
  int pageSize = 1000,
  int maxPageSize = 64000,
  int? maxUtxos,
  int? chainHeight,
}) async {
  if (pageSize < 1 || maxPageSize < pageSize) {
    throw ArgumentError(
      'pageSize must be positive and maxPageSize no smaller than it',
    );
  }
  final byOutpoint = <String, GetAddressUtxosReply>{};
  var startHeight = 0;
  var size = pageSize;
  while (true) {
    final page = await fetchPage(
      addresses,
      startHeight: startHeight,
      maxEntries: size,
    );
    if (page.length > size) {
      throw ZcashModelException(
        'lightwalletd returned ${page.length} unspent outputs where $size '
        'were asked for',
      );
    }
    var previous = startHeight;
    var added = 0;
    for (final reply in page) {
      final height = reply.height.toInt();
      if (height < previous) {
        throw const ZcashModelException(
          'lightwalletd returned unspent outputs out of the order of their '
          'heights, so they cannot be read a page at a time',
        );
      }
      if (chainHeight != null && height > chainHeight) {
        return byOutpoint.values.toList(growable: false);
      }
      previous = height;
      final outpoint = '${_hex(reply.txid)}:${reply.index}';
      if (!byOutpoint.containsKey(outpoint)) added++;
      byOutpoint[outpoint] = reply;
      if (maxUtxos != null && byOutpoint.length > maxUtxos) {
        throw ZcashModelException(
          'transparent UTXO snapshot exceeds the configured limit of $maxUtxos',
        );
      }
    }
    if (page.length < size) return byOutpoint.values.toList(growable: false);
    final last = page.last.height.toInt();
    if (last == startHeight) {
      if (size >= maxPageSize) {
        throw ZcashModelException(
          'more than $maxPageSize unspent outputs of these addresses at '
          'height $last',
        );
      }
      size = size * 2 > maxPageSize ? maxPageSize : size * 2;
      continue;
    }
    if (added == 0) {
      throw ZcashModelException(
        'lightwalletd returned a full page of unspent outputs from height '
        '$startHeight to $last that it had all returned before',
      );
    }
    startHeight = last;
    size = pageSize;
  }
}

/// [maxUtxos], when set, bounds the unspent outputs, which are read
/// [utxoPageSize] at a time, up to the height of the tip the refresh reads
/// first: see [fetchAddressUtxosInPages].
Future<ZcashTransparentRefresh> fetchTransparentRefreshFromLightwalletd({
  required ZcashTransparentState state,
  required LightwalletdClient client,
  int maxRangeSize = 1000,
  int? maxUtxos = 10000,
  int utxoPageSize = 1000,
  Set<String> knownSpentOutpoints = const {},
}) {
  // fetchTransparentRefresh reads the tip before the unspent outputs, and a
  // refresh cannot hold an output above its tip, so the pages stop there.
  int? tipHeight;
  return fetchTransparentRefresh(
    state: state,
    latestBlock: () async {
      final tip = await client.getLatestBlock();
      if (tip.hasHeight()) tipHeight = tip.height.toInt();
      return tip;
    },
    fetchUtxos: (addresses) => fetchAddressUtxosInPages(
      addresses: addresses,
      fetchPage: (addresses, {required startHeight, required maxEntries}) =>
          client.getAddressUtxos(
            addresses,
            startHeight: startHeight,
            maxEntries: maxEntries,
          ),
      pageSize: utxoPageSize,
      maxUtxos: maxUtxos,
      chainHeight: tipHeight,
    ),
    fetchBlockAtHeight: (height) =>
        client.getBlock(BlockID()..height = Int64(height)),
    fetchRange: (start, end) => client
        .getBlockRangeByHeight(
          start,
          end,
          poolTypes: const [PoolType.TRANSPARENT],
        )
        .toList(),
    maxRangeSize: maxRangeSize,
    maxUtxos: maxUtxos,
    knownSpentOutpoints: knownSpentOutpoints,
  );
}

Future<void> refreshTransparentStateFromLightwalletd({
  required ZcashTransparentState state,
  required LightwalletdClient client,
  int maxRangeSize = 1000,
  int? maxUtxos = 10000,
  int utxoPageSize = 1000,
}) async {
  final refresh = await fetchTransparentRefreshFromLightwalletd(
    state: state,
    client: client,
    maxRangeSize: maxRangeSize,
    maxUtxos: maxUtxos,
    utxoPageSize: utxoPageSize,
  );
  state.applyRefresh(refresh);
}

ZcashTransparentRefresh buildTransparentRefreshFromLightwalletd({
  required ZcashAddressNetwork network,
  required String accountFingerprint,
  required List<String> queriedAddresses,
  required int chainHeight,
  required List<CompactBlock> blocks,
  required List<GetAddressUtxosReply> replies,
  Set<String> trackedOutpoints = const {},
}) {
  final byHeight = <int, CompactBlock>{};
  final canonicalHashes = <int, String>{};
  for (final block in blocks) {
    final height = block.height.toInt();
    if (height < 0 || byHeight.containsKey(height)) {
      throw const ZcashModelException(
        'transparent refresh has duplicate or invalid compact-block heights',
      );
    }
    final hash = _hex32(block.hash, 'compact block hash');
    byHeight[height] = block;
    canonicalHashes[height] = hash;
  }
  final chainTipHash = canonicalHashes[chainHeight];
  if (chainTipHash == null) {
    throw const ZcashModelException(
      'transparent refresh compact blocks do not include the chain tip',
    );
  }

  final queried = queriedAddresses.toSet();
  final observations = <ZcashTransparentOutputObservation>[];
  final relevantOutpoints = <String>{...trackedOutpoints};
  for (final reply in replies) {
    if (!reply.hasAddress() ||
        !reply.hasTxid() ||
        !reply.hasScript() ||
        !queried.contains(reply.address)) {
      throw const ZcashModelException(
        'lightwalletd returned an incomplete or foreign transparent UTXO',
      );
    }
    final protocolTxid = _hex32(reply.txid, 'transparent UTXO txid');
    final height = reply.height.toInt();
    final block = byHeight[height];
    if (block == null) {
      throw ZcashModelException(
        'transparent UTXO at height $height has no canonical compact block',
      );
    }
    CompactTx? transaction;
    for (final candidate in block.vtx) {
      if (_bytesEqual(candidate.txid, reply.txid)) {
        transaction = candidate;
        break;
      }
    }
    if (transaction == null) {
      throw ZcashModelException(
        'transparent UTXO transaction $protocolTxid is absent from its '
        'canonical compact block; coinbase maturity cannot be determined',
      );
    }
    if (reply.index < 0 || reply.valueZat.isNegative) {
      throw const ZcashModelException(
        'lightwalletd returned a negative transparent UTXO field',
      );
    }
    if (transaction.vout.isNotEmpty) {
      if (reply.index >= transaction.vout.length) {
        throw const ZcashModelException(
          'lightwalletd UTXO index is outside its compact transaction outputs',
        );
      }
      final servedOutput = transaction.vout[reply.index];
      if (servedOutput.value != reply.valueZat ||
          !_bytesEqual(servedOutput.scriptPubKey, reply.script)) {
        throw const ZcashModelException(
          'lightwalletd UTXO disagrees with its compact transaction output',
        );
      }
    }
    final observation = ZcashTransparentOutputObservation(
      address: reply.address,
      protocolTxid: protocolTxid,
      outputIndex: reply.index,
      scriptHex: _hex(reply.script),
      valueZatoshis: reply.valueZat.toInt(),
      minedHeight: height,
      blockHash: canonicalHashes[height]!,
      blockTime: block.hasTime() && block.time > 0 ? block.time : null,
      creationFeeZatoshis: transaction.hasFee() ? transaction.fee : null,
      isCoinbase: transaction.index.toInt() == 0,
    );
    observations.add(observation);
    relevantOutpoints.add(observation.outpoint);
  }

  final spends = <ZcashTransparentSpendObservation>[
    for (final block in blocks) ..._spendsIn(block, relevantOutpoints),
  ];

  return ZcashTransparentRefresh(
    network: network,
    accountFingerprint: accountFingerprint,
    queriedAddresses: queriedAddresses,
    chainHeight: chainHeight,
    chainTipHash: chainTipHash,
    canonicalBlockHashes: canonicalHashes,
    unspentOutputs: observations,
    observedSpends: spends,
  );
}

String _hex32(List<int> bytes, String field) {
  if (bytes.length != 32) {
    throw ZcashModelException('$field must contain 32 bytes');
  }
  return _hex(bytes);
}

String _hex(List<int> bytes) =>
    [for (final byte in bytes) byte.toRadixString(16).padLeft(2, '0')].join();

bool _bytesEqual(List<int> a, List<int> b) {
  if (a.length != b.length) return false;
  for (var i = 0; i < a.length; i++) {
    if (a[i] != b[i]) return false;
  }
  return true;
}
