import 'package:test/test.dart';
import 'package:zcash/zcash.dart';

const _fingerprint = 'wallet-sync-state-test';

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

void main() {
  group('ZcashWalletSyncState', () {
    test('a wallet at its birthday holds three empty stores', () {
      final wallet = ZcashWalletSyncState.atBirthday(
        network: ZcashAddressNetwork.regtest,
        nextHeight: 11,
        accountFingerprint: _fingerprint,
      );

      expect(wallet.nextHeight, 11);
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
    test('refuses stores behind the wallet, naming the wedge', () {
      expect(
        () => ZcashWalletSyncState(
          network: ZcashAddressNetwork.regtest,
          nextHeight: 201,
          accountFingerprint: _fingerprint,
          sapling: _saplingCovering(11, 150),
          orchard: _orchardCovering(11, 150),
          ironwood: _ironwoodCovering(11, 150),
        ),
        throwsA(
          isA<ZcashModelException>().having(
            (e) => e.message,
            'message',
            allOf(contains('behind the wallet'), contains('151-200')),
          ),
        ),
      );
    });

    test('refuses stores ahead of the wallet, which nothing else catches', () {
      expect(
        () => ZcashWalletSyncState(
          network: ZcashAddressNetwork.regtest,
          nextHeight: 151,
          accountFingerprint: _fingerprint,
          sapling: _saplingCovering(11, 200),
          orchard: _orchardCovering(11, 200),
          ironwood: _ironwoodCovering(11, 200),
        ),
        throwsA(
          isA<ZcashModelException>().having(
            (e) => e.message,
            'message',
            contains('ahead of the wallet'),
          ),
        ),
      );
    });

    test('refuses three stores at three positions', () {
      expect(
        () => ZcashWalletSyncState(
          network: ZcashAddressNetwork.regtest,
          nextHeight: 201,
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
          nextHeight: 201,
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
          nextHeight: 201,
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
          nextHeight: 201,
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
}
