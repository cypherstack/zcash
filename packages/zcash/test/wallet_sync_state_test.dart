import 'package:test/test.dart';
import 'package:zcash/zcash.dart';

const _fingerprint = 'wallet-sync-state-test';

List<int> _hashBytes(int height) {
  final bytes = List<int>.filled(32, 0);
  bytes[1] = height & 0xff;
  bytes[2] = (height >> 8) & 0xff;
  return bytes;
}

String _hashHex(int height) => [
  for (final b in _hashBytes(height)) b.toRadixString(16).padLeft(2, '0'),
].join();

ZcashScanResult _coverage(int start, int end) => ZcashScanResult(
  scannedBlocks: end - start + 1,
  discoveredNotes: 0,
  totalValue: 0,
  scannedHeightRange: CompactBlockScanRange(start: start, end: end),
  notes: const [],
);

SaplingNoteStore _saplingCovering(int start, int end) =>
    SaplingNoteStore()
      ..apply(_coverage(start, end), accountFingerprint: _fingerprint);

OrchardNoteStore _orchardCovering(int start, int end) =>
    OrchardNoteStore()
      ..apply(_coverage(start, end), accountFingerprint: _fingerprint);

IronwoodNoteStore _ironwoodCovering(int start, int end) =>
    IronwoodNoteStore()
      ..apply(_coverage(start, end), accountFingerprint: _fingerprint);

ZcashWalletSyncState _walletCovering(int start, int end) =>
    ZcashWalletSyncState(
      network: ZcashAddressNetwork.regtest,
      cursor: ZcashLightwalletdSyncCursor(
        nextHeight: end + 1,
        priorIronwoodFrontier: 'tree-$end',
        priorBlockHash: _hashHex(end),
        trail: ZcashChainTrail(
          checkpoints: [
            ZcashChainCheckpoint(height: end, blockHash: _hashHex(end)),
          ],
        ),
      ),
      accountFingerprint: _fingerprint,
      sapling: _saplingCovering(start, end),
      orchard: _orchardCovering(start, end),
      ironwood: _ironwoodCovering(start, end),
    );

void main() {
  group('ZcashWalletSyncState', () {
    test('a wallet at its birthday holds three empty stores', () {
      final wallet = ZcashWalletSyncState.atBirthday(
        network: ZcashAddressNetwork.regtest,
        cursor: ZcashLightwalletdSyncCursor.origin(height: 11),
        accountFingerprint: _fingerprint,
      );

      expect(wallet.cursor.nextHeight, 11);
      expect(wallet.balance().totalZatoshis, 0);
      expect(wallet.sapling.coveredThrough, isNull);
      expect(wallet.orchard.coveredThrough, isNull);
      expect(wallet.ironwood.coveredThrough, isNull);
      expect(wallet.transparent.network, ZcashAddressNetwork.regtest);
      expect(wallet.transparent.accountFingerprint, _fingerprint);
      expect(wallet.transparent.outputs, isEmpty);
    });
  });

  group('a wallet whose four documents were written at different moments', () {
    test('refuses stores behind the cursor, naming the wedge', () {
      expect(
        () => ZcashWalletSyncState(
          network: ZcashAddressNetwork.regtest,
          cursor: ZcashLightwalletdSyncCursor.origin(height: 201),
          accountFingerprint: _fingerprint,
          sapling: _saplingCovering(11, 150),
          orchard: _orchardCovering(11, 150),
          ironwood: _ironwoodCovering(11, 150),
        ),
        throwsA(
          isA<ZcashModelException>().having(
            (e) => e.message,
            'message',
            allOf(
              contains('behind the cursor'),
              contains('151-200'),
              contains('a cursor does not go backwards'),
            ),
          ),
        ),
      );
    });

    test('refuses stores ahead of the cursor, which nothing else catches', () {
      expect(
        () => ZcashWalletSyncState(
          network: ZcashAddressNetwork.regtest,
          cursor: ZcashLightwalletdSyncCursor.origin(height: 151),
          accountFingerprint: _fingerprint,
          sapling: _saplingCovering(11, 200),
          orchard: _orchardCovering(11, 200),
          ironwood: _ironwoodCovering(11, 200),
        ),
        throwsA(
          isA<ZcashModelException>().having(
            (e) => e.message,
            'message',
            contains('ahead of the cursor'),
          ),
        ),
      );
    });

    test('refuses three stores at three positions', () {
      expect(
        () => ZcashWalletSyncState(
          network: ZcashAddressNetwork.regtest,
          cursor: ZcashLightwalletdSyncCursor.origin(height: 201),
          accountFingerprint: _fingerprint,
          sapling: _saplingCovering(11, 200),
          orchard: _orchardCovering(11, 200),
          ironwood: _ironwoodCovering(11, 150),
        ),
        throwsA(
          isA<ZcashModelException>().having(
            (e) => e.message,
            'message',
            allOf(contains('different heights'), contains('Ironwood 150')),
          ),
        ),
      );
    });

    test('refuses an empty store beside covered ones', () {
      expect(
        () => ZcashWalletSyncState(
          network: ZcashAddressNetwork.regtest,
          cursor: ZcashLightwalletdSyncCursor.origin(height: 201),
          accountFingerprint: _fingerprint,
          sapling: SaplingNoteStore(),
          orchard: OrchardNoteStore(),
          ironwood: _ironwoodCovering(11, 200),
        ),
        throwsA(
          isA<ZcashModelException>().having(
            (e) => e.message,
            'message',
            allOf(
              contains('different heights'),
              contains('never been read at all'),
            ),
          ),
        ),
      );
    });

    test('refuses stores that end together and begin apart', () {
      expect(
        () => ZcashWalletSyncState(
          network: ZcashAddressNetwork.regtest,
          cursor: ZcashLightwalletdSyncCursor.origin(height: 201),
          accountFingerprint: _fingerprint,
          sapling: _saplingCovering(11, 200),
          orchard: _orchardCovering(11, 200),
          ironwood: _ironwoodCovering(130, 200),
        ),
        throwsA(
          isA<ZcashModelException>().having(
            (e) => e.message,
            'message',
            contains('begin at different heights'),
          ),
        ),
      );
    });

    test('refuses a store accumulating another account', () {
      expect(
        () => ZcashWalletSyncState(
          network: ZcashAddressNetwork.regtest,
          cursor: ZcashLightwalletdSyncCursor.origin(height: 201),
          accountFingerprint: _fingerprint,
          sapling: _saplingCovering(11, 200),
          orchard: _orchardCovering(11, 200),
          ironwood: IronwoodNoteStore()
            ..apply(_coverage(11, 200), accountFingerprint: 'another-wallet'),
        ),
        throwsA(
          isA<ZcashModelException>().having(
            (e) => e.message,
            'message',
            allOf(
              contains('different account'),
              isNot(contains('another-wallet')),
            ),
          ),
        ),
      );
    });
  });

  group('the document', () {
    test(
      'migrates a version 2 wallet to empty account-bound transparent state',
      () {
        final old = _walletCovering(11, 200).toJson()
          ..['wallet_sync_version'] = 2
          ..remove('transparent');

        final restored = ZcashWalletSyncState.fromJson(old);

        expect(restored.transparent.network, ZcashAddressNetwork.regtest);
        expect(restored.transparent.accountFingerprint, _fingerprint);
        expect(restored.transparent.outputs, isEmpty);
        expect(restored.toJson()['wallet_sync_version'], 3);
        expect(restored.toJson()['transparent'], isA<Map<String, Object?>>());
      },
    );

    test('refuses an absent or unknown version', () {
      final document = _walletCovering(11, 200).toJson();

      expect(
        () => ZcashWalletSyncState.fromJson(
          {...document}..remove('wallet_sync_version'),
        ),
        throwsA(isA<ZcashModelException>()),
      );
      expect(
        () => ZcashWalletSyncState.fromJson({
          ...document,
          'wallet_sync_version': 999,
        }),
        throwsA(
          isA<ZcashModelException>().having(
            (e) => e.message,
            'message',
            contains('half understands'),
          ),
        ),
      );
    });

    test('refuses an absent or unknown network', () {
      final document = _walletCovering(11, 200).toJson();

      expect(
        () => ZcashWalletSyncState.fromJson({...document}..remove('network')),
        throwsA(isA<ZcashModelException>()),
      );
      expect(
        () => ZcashWalletSyncState.fromJson({
          ...document,
          'network': 'another-chain',
        }),
        throwsA(isA<ZcashModelException>()),
      );
    });

    test('refuses transparent state bound to another network or account', () {
      final document = _walletCovering(11, 200).toJson();
      final transparent = (document['transparent']! as Map)
          .cast<String, Object?>();

      expect(
        () => ZcashWalletSyncState.fromJson({
          ...document,
          'transparent': {...transparent, 'network': 'mainnet'},
        }),
        throwsA(isA<ZcashModelException>()),
      );
      expect(
        () => ZcashWalletSyncState.fromJson({
          ...document,
          'transparent': {
            ...transparent,
            'account_fingerprint': 'another-account',
          },
        }),
        throwsA(isA<ZcashModelException>()),
      );
    });

    test('refuses one that names no account', () {
      final document = _walletCovering(11, 200).toJson()
        ..remove('account_fingerprint');

      expect(
        () => ZcashWalletSyncState.fromJson(document),
        throwsA(
          isA<ZcashModelException>().having(
            (e) => e.message,
            'message',
            contains('names the account it belongs to'),
          ),
        ),
      );
    });

    test('refuses a store document filed under the wrong pool', () {
      final document = _walletCovering(11, 200).toJson();

      expect(
        () => ZcashWalletSyncState.fromJson({
          ...document,
          'sapling': document['orchard'],
        }),
        throwsA(
          isA<NoteStoreException>().having(
            (e) => e.refusal,
            'refusal',
            NoteStoreRefusal.wrongPool,
          ),
        ),
      );
    });

    test('a document of an earlier version may name no pending send only', () {
      final document = _walletCovering(11, 200).toJson();
      expect(document, isNot(contains('pending_ironwood_sends')));
      ZcashWalletSyncState read(List<Object?> records) =>
          ZcashWalletSyncState.fromJson({
            ...document,
            'pending_ironwood_sends': {
              'pending_send_state_version': 2,
              'records': records,
            },
          });

      expect(read(const []).toJson(), document);
      expect(
        () => read([
          {'txid': '11' * 32},
        ]),
        throwsA(isA<ZcashModelException>()),
      );
    });

    test('the cursor refusals still run on the way in', () {
      final document = _walletCovering(11, 200).toJson();
      final cursor = (document['cursor']! as Map<String, Object?>);

      expect(
        () => ZcashWalletSyncState.fromJson({
          ...document,
          'cursor': {...cursor, 'frontier_height': 150},
        }),
        throwsA(isA<ZcashModelException>()),
      );
    });

    test('refuses to write a set it would refuse to read', () {
      final wallet = _walletCovering(11, 200);
      wallet.ironwood.apply(
        _coverage(201, 210),
        accountFingerprint: _fingerprint,
      );

      expect(() => wallet.toJson(), throwsA(isA<ZcashModelException>()));
    });
  });

  group('one sync at a time', () {});
}
