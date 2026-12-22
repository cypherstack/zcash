import 'account_balance.dart';
import 'address.dart';
import 'note_store.dart';
import 'spend.dart';
import 'transaction_history.dart';
import 'transparent_coins.dart';
import 'transparent_state.dart';

class ZcashWalletSyncState {
  ZcashWalletSyncState({
    required this.nextHeight,
    this.priorBlockHash,
    required this.network,
    required this.accountFingerprint,
    required this.sapling,
    required this.orchard,
    required this.ironwood,
    this.minedHistory,
    ZcashTransparentState? transparent,
  }) : transparent =
           transparent ??
           ZcashTransparentState.empty(
             network: network,
             accountFingerprint: accountFingerprint,
           ) {
    _checkPositions();
  }

  factory ZcashWalletSyncState.atBirthday({
    required int nextHeight,
    String? priorBlockHash,
    required ZcashAddressNetwork network,
    required String accountFingerprint,
    ZcashTransparentState? transparent,
  }) => ZcashWalletSyncState(
    nextHeight: nextHeight,
    priorBlockHash: priorBlockHash,
    network: network,
    accountFingerprint: accountFingerprint,
    sapling: SaplingNoteStore(),
    orchard: OrchardNoteStore(),
    ironwood: IronwoodNoteStore(),
    transparent: transparent,
  );

  final ZcashAddressNetwork network;

  final String accountFingerprint;

  final ZcashTransactionHistory? minedHistory;
  final SaplingNoteStore sapling;
  final OrchardNoteStore orchard;
  final IronwoodNoteStore ironwood;
  final ZcashTransparentState transparent;

  /// The block after the last one the wallet database has scanned.
  final int nextHeight;

  /// The hash of the block before [nextHeight], in the byte order of the
  /// protocol. Null before the database knows the wallet's birthday.
  final String? priorBlockHash;

  ZcashAccountBalance balance({TransparentCoinSet? transparent}) =>
      ZcashAccountBalance.fromStores(
        sapling: sapling,
        orchard: orchard,
        ironwood: ironwood,
        transparent: transparent ?? this.transparent.coinSet,
      );

  ZcashTransactionHistory history() =>
      minedHistory ??
      ZcashTransactionHistory.fromStores(
        sapling: sapling,
        orchard: orchard,
        ironwood: ironwood,
        transparent: transparent,
      );

  void _checkPositions() {
    final frontierHeight = nextHeight - 1;
    final covered = <String, int?>{
      'Sapling': sapling.coveredThrough,
      'Orchard': orchard.coveredThrough,
      'Ironwood': ironwood.coveredThrough,
    };
    final begun = <String, int?>{
      'Sapling': sapling.coveredFrom,
      'Orchard': orchard.coveredFrom,
      'Ironwood': ironwood.coveredFrom,
    };

    final positions = covered.values.toSet();
    if (positions.length > 1) {
      throw ZcashModelException(
        'these three stores have read the chain to different heights '
        '(${covered.entries.map((e) => '${e.key} ${e.value ?? 'nothing'}').join(', ')}). '
        'A sync applies every range to all three, whether or not the range held '
        'a note of that pool, so one wallet\'s stores share a position. A set '
        'that does not answers a balance which is a whole pool short of the '
        'chain, and says nothing about it until the pool that is behind refuses '
        'a scan. An empty store beside a covered one is the same problem and '
        'not a lesser one — that pool has never been read at all, which a '
        'rescan fixes and a restore does not.',
      );
    }

    if (begun.values.toSet().length > 1) {
      throw ZcashModelException(
        'these three stores begin at different heights '
        '(${begun.entries.map((e) => '${e.key} ${e.value ?? 'nothing'}').join(', ')}). '
        'They end together, so the one that begins latest has a range of chain '
        'below it that nobody read for that pool, and its balance is short by '
        'whatever was in it. Nothing later closes that: a store\'s coverage '
        'only refuses a gap it can see between its own two ends.',
      );
    }

    final through = positions.single;
    if (through != null && through != frontierHeight) {
      throw ZcashModelException(
        'these stores cover through height $through and this wallet\'s '
        'position was taken at height $frontierHeight. '
        '${through < frontierHeight ? 'The stores are behind the wallet: the next scan begins at $nextHeight, so blocks ${through + 1}-$frontierHeight would sit inside their coverage having been read by nobody, and every step from here refuses with a gap the loop cannot fetch.' : 'The stores are ahead of the wallet: they hold notes from blocks this position never accepted, and nothing in a later scan removes them.'} '
        'The position and the stores were written down at different moments; '
        'restore the set that was written together, or rescan from the earlier '
        'position.',
      );
    }

    for (final entry in <String, String?>{
      'Sapling': sapling.accountFingerprint,
      'Orchard': orchard.accountFingerprint,
      'Ironwood': ironwood.accountFingerprint,
    }.entries) {
      final held = entry.value;
      if (held == null || held == accountFingerprint) continue;
      throw ZcashModelException(
        'the ${entry.key} store has been accumulating a different account than '
        'this wallet names',
      );
    }
    if (transparent.network != network) {
      throw ZcashModelException(
        'the transparent state belongs to ${transparent.network.name}, not '
        'this wallet\'s ${network.name} network',
      );
    }
    if (transparent.accountFingerprint != accountFingerprint) {
      throw const ZcashModelException(
        'the transparent state has been accumulating a different account than '
        'this wallet names',
      );
    }
  }
}
