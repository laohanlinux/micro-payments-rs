import 'dart:convert';

import '../json_helpers.dart';
import '../storage/key_value_store.dart';

class AuthTokens {
  const AuthTokens({
    required this.accessToken,
    required this.refreshToken,
    required this.expiresIn,
    required this.issuedAt,
  });

  final String accessToken;
  final String refreshToken;
  final int expiresIn;
  final DateTime issuedAt;

  factory AuthTokens.fromApiJson(Map<String, dynamic> json) {
    final tokenType = json['token_type'];
    if (tokenType != null && tokenType != 'Bearer') {
      throw const FormatException('token_type must be Bearer');
    }
    final expires = json['expires_in'];
    if (expires is! int) {
      throw const FormatException('expires_in must be an integer');
    }
    return AuthTokens(
      accessToken: requireString(json, 'access_token'),
      refreshToken: requireString(json, 'refresh_token'),
      expiresIn: expires,
      issuedAt: DateTime.now().toUtc(),
    );
  }

  factory AuthTokens.fromStoredJson(Map<String, dynamic> json) {
    final issuedAtMillis = requireInt(json, 'issued_at');
    return AuthTokens(
      accessToken: requireString(json, 'access_token'),
      refreshToken: requireString(json, 'refresh_token'),
      expiresIn: requireInt(json, 'expires_in'),
      issuedAt:
          DateTime.fromMillisecondsSinceEpoch(issuedAtMillis, isUtc: true),
    );
  }

  Map<String, dynamic> toStoredJson() => {
        'access_token': accessToken,
        'refresh_token': refreshToken,
        'expires_in': expiresIn,
        'issued_at': issuedAt.millisecondsSinceEpoch,
      };

  DateTime get expiresAt => issuedAt.add(Duration(seconds: expiresIn));

  bool get isAccessExpiring {
    final deadline = expiresAt.subtract(const Duration(seconds: 30));
    return !DateTime.now().toUtc().isBefore(deadline);
  }
}

class TokenStore {
  TokenStore(this._store);

  final KeyValueStore _store;
  static const String _storageKey = 'session.tokens.v1';

  AuthTokens? _cache;
  bool _loaded = false;

  Future<AuthTokens?> load() async {
    if (_loaded) return _cache;
    final raw = await _store.read(_storageKey);
    if (raw != null && raw.isNotEmpty) {
      try {
        _cache = AuthTokens.fromStoredJson(decodeJsonObject(raw));
      } on FormatException {
        _cache = null;
      }
    }
    _loaded = true;
    return _cache;
  }

  Future<void> save(AuthTokens tokens) async {
    _cache = tokens;
    _loaded = true;
    await _store.write(_storageKey, jsonEncode(tokens.toStoredJson()));
  }

  Future<void> clear() async {
    _cache = null;
    _loaded = true;
    await _store.delete(_storageKey);
  }

  Future<String?> accessToken() async => (await load())?.accessToken;

  Future<String?> refreshToken() async => (await load())?.refreshToken;
}
