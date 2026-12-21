@TestOn('vm')
library;

import 'dart:typed_data';

import 'package:test/test.dart';
import 'package:zcash_flutter/zcash_flutter.dart';

void main() {
  test('opening or creating a database requires a complete key', () async {
    for (final op in ['create', 'open']) {
      for (final key in [null, Uint8List(31), Uint8List(33)]) {
        await expectLater(
          () => accessWalletDatabase({'op': op}, key),
          throwsArgumentError,
        );
      }
    }
  });
}
