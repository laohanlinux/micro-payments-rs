import 'dart:convert';

String requireString(Map<String, dynamic> json, String key) {
  final value = json[key];
  if (value is! String) {
    throw FormatException('$key must be a string');
  }
  return value;
}

String? optionalNullableString(Map<String, dynamic> json, String key) {
  final value = json[key];
  if (value == null) return null;
  if (value is! String) {
    throw FormatException('$key must be a string');
  }
  return value;
}

String optionalString(Map<String, dynamic> json, String key) =>
    optionalNullableString(json, key) ?? '';

int requireInt(Map<String, dynamic> json, String key) {
  final value = json[key];
  if (value is! int) {
    throw FormatException('$key must be an integer');
  }
  return value;
}

DateTime requireTimestamp(Map<String, dynamic> json, String key) {
  final raw = requireString(json, key);
  final parsed = DateTime.tryParse(raw);
  if (parsed == null) {
    throw FormatException('$key must be an RFC 3339 timestamp');
  }
  return parsed.toUtc();
}

Map<String, dynamic> requireObject(Object? value, String field) {
  if (value is! Map<String, dynamic>) {
    throw FormatException('$field must be a JSON object');
  }
  return value;
}

Map<String, dynamic> decodeJsonObject(String source) {
  final decoded = jsonDecode(source);
  if (decoded is! Map<String, dynamic>) {
    throw const FormatException('expected a JSON object');
  }
  return decoded;
}
