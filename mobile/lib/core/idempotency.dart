import 'dart:math';

final Random _random = Random.secure();

/// A fresh 128-bit key, hex encoded, for one logical money-moving operation.
String newIdempotencyKey() {
  final buffer = StringBuffer();
  for (var index = 0; index < 16; index++) {
    buffer.write(_random.nextInt(256).toRadixString(16).padLeft(2, '0'));
  }
  return buffer.toString();
}
