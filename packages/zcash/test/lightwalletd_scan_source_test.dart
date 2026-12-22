import 'package:fixnum/fixnum.dart';
import 'package:test/test.dart';
import 'package:zcash/lightwalletd_protos.dart' as lwd show TreeState;
import 'package:zcash/zcash.dart';

void main() {
  test('the hash of the last block is in the byte order of the protocol', () {
    final bytes = [for (var i = 0; i < 32; i++) i];
    final source = ZcashLightwalletdScanSource([
      CompactBlock()..hash = List.filled(32, 9),
      CompactBlock()..hash = bytes,
    ]);
    expect(source.lastBlockHash, startsWith('000102'));
    expect(source.lastBlockHash, hasLength(64));
    expect(const ZcashLightwalletdScanSource([]).lastBlockHash, isNull);
    expect(ZcashLightwalletdScanSource([CompactBlock()]).lastBlockHash, isNull);
  });

  test('a served tree state keeps its height, hash and trees', () {
    final state = treeStateFromLightwalletd(
      lwd.TreeState()
        ..height = Int64(210)
        ..hash = 'displayed-hash'
        ..saplingTree = 'sapling-tree'
        ..orchardTree = 'orchard-tree'
        ..ironwoodTree = 'ironwood-tree',
    );
    expect(state.height, 210);
    expect(state.hash, 'displayed-hash');
    expect(state.sapling?.finalState, 'sapling-tree');
    expect(state.orchard?.finalState, 'orchard-tree');
    expect(state.ironwood?.finalState, 'ironwood-tree');
  });
}
