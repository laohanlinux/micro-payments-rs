String _two(int value) => value.toString().padLeft(2, '0');

String formatDate(DateTime value) {
  final local = value.toLocal();
  return '${local.year}-${_two(local.month)}-${_two(local.day)}';
}

String formatDateTime(DateTime value) {
  final local = value.toLocal();
  return '${formatDate(local)} ${_two(local.hour)}:${_two(local.minute)}';
}

String shortId(String id) {
  if (id.length <= 10) return id;
  return '${id.substring(0, 6)}…${id.substring(id.length - 4)}';
}

String formatCountdown(Duration remaining) {
  final safe = remaining.isNegative ? Duration.zero : remaining;
  final totalSeconds = safe.inSeconds;
  return '${_two(totalSeconds ~/ 60)}:${_two(totalSeconds % 60)}';
}
