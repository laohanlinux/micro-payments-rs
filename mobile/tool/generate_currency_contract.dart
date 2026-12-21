import 'dart:convert';
import 'dart:io';

void main() {
  final root = _repoRoot();
  final source = File('${root.path}/contracts/currencies.json');
  final decoded = jsonDecode(source.readAsStringSync());
  if (decoded is! Map<String, dynamic>) {
    throw FormatException('${source.path} must contain a JSON object');
  }

  final entries = <MapEntry<String, int>>[];
  for (final entry in decoded.entries) {
    final code = entry.key;
    final exponent = entry.value;
    if (!RegExp(r'^[A-Z]{3}$').hasMatch(code) ||
        exponent is! int ||
        exponent < 0) {
      throw FormatException(
        'Invalid currency contract entry: $code -> $exponent',
      );
    }
    entries.add(MapEntry(code, exponent));
  }
  entries.sort((left, right) => left.key.compareTo(right.key));

  final output = StringBuffer()
    ..writeln('// GENERATED CODE - DO NOT MODIFY BY HAND.')
    ..writeln('// Source: contracts/currencies.json')
    ..writeln('// Run: dart run tool/generate_currency_contract.dart')
    ..writeln()
    ..writeln('const Map<String, int> currencyMinorExponents = {');
  for (final entry in entries) {
    output.writeln("  '${entry.key}': ${entry.value},");
  }
  output.writeln('};');

  final target = File('${root.path}/mobile/lib/core/currency_contract.g.dart');
  target.writeAsStringSync(output.toString());
  stdout.writeln('Wrote ${target.path}');
}

Directory _repoRoot() {
  var current = Directory.current.absolute;
  while (true) {
    if (File('${current.path}/contracts/currencies.json').existsSync()) {
      return current;
    }
    if (current.parent.path == current.path) {
      throw StateError(
        'Could not find contracts/currencies.json above ${Directory.current.path}',
      );
    }
    current = current.parent;
  }
}
