import '../grpc/compact_formats.pb.dart';
import '../grpc/service.pb.dart' as lwd;
import 'tree_state.dart';

class ZcashLightwalletdScanSource {
  final List<CompactBlock> blocks;

  const ZcashLightwalletdScanSource(this.blocks);

  String? get lastBlockHash =>
      blocks.isEmpty ? null : _hashHexOrNull(blocks.last.hash);
}

TreeState treeStateFromLightwalletd(lwd.TreeState served) => TreeState(
  hash: served.hash,
  height: served.height.toInt(),
  time: served.time,
  sapling: ShieldedTree(finalState: served.saplingTree),
  orchard: ShieldedTree(finalState: served.orchardTree),
  ironwood: ShieldedTree(finalState: served.ironwoodTree),
);

String? _hashHexOrNull(List<int> bytes) {
  if (bytes.isEmpty) return null;
  final buffer = StringBuffer();
  for (final byte in bytes) {
    buffer.write(byte.toRadixString(16).padLeft(2, '0'));
  }
  return buffer.toString();
}
