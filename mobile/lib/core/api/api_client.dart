import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:http/http.dart' as http;

import 'api_exception.dart';
import 'token_store.dart';

class ApiClient {
  ApiClient({
    required this.baseUrl,
    required http.Client httpClient,
    required this.tokenStore,
    this.onSessionExpired,
    this.defaultTimeout = const Duration(seconds: 12),
  }) : _http = httpClient;

  final Uri baseUrl;
  final http.Client _http;
  final TokenStore tokenStore;
  final Duration defaultTimeout;

  Future<void> Function()? onSessionExpired;

  Future<AuthTokens?>? _refreshInFlight;

  Future<Map<String, dynamic>> getJson(
    String path, {
    Map<String, String?>? query,
    bool authenticated = true,
    Duration? timeout,
  }) async {
    final response = await _send(
      method: 'GET',
      path: path,
      query: query,
      authenticated: authenticated,
      timeout: timeout,
    );
    return _decodeJsonResponse(response);
  }

  Future<Map<String, dynamic>> postJson(
    String path, {
    Object? body,
    bool authenticated = true,
    String? idempotencyKey,
    Duration? timeout,
  }) async {
    final response = await _send(
      method: 'POST',
      path: path,
      body: body,
      authenticated: authenticated,
      idempotencyKey: idempotencyKey,
      timeout: timeout,
    );
    return _decodeJsonResponse(response);
  }

  Future<void> postNoContent(
    String path, {
    Object? body,
    bool authenticated = true,
    String? idempotencyKey,
    Duration? timeout,
  }) async {
    final response = await _send(
      method: 'POST',
      path: path,
      body: body,
      authenticated: authenticated,
      idempotencyKey: idempotencyKey,
      timeout: timeout,
    );
    if (!_isSuccess(response.statusCode)) {
      throw ApiException.fromHttp(
        response.statusCode,
        _text(response),
        headers: response.headers,
      );
    }
  }

  Future<String> getText(
    String path, {
    Map<String, String?>? query,
    bool authenticated = true,
    Duration? timeout,
    String accept = 'text/csv',
  }) async {
    final response = await _send(
      method: 'GET',
      path: path,
      query: query,
      authenticated: authenticated,
      timeout: timeout,
      accept: accept,
    );
    if (!_isSuccess(response.statusCode)) {
      throw ApiException.fromHttp(
        response.statusCode,
        _text(response),
        headers: response.headers,
      );
    }
    return _text(response);
  }

  Future<http.Response> _send({
    required String method,
    required String path,
    Map<String, String?>? query,
    Object? body,
    bool authenticated = true,
    String? idempotencyKey,
    Duration? timeout,
    String accept = 'application/json',
    bool allowRefresh = true,
  }) async {
    if (authenticated) {
      final tokens = await tokenStore.load();
      if (tokens == null) {
        await _expireSession();
        throw ApiException.sessionExpired();
      }
      if (tokens.isAccessExpiring && allowRefresh) {
        final refreshed = await _refreshTokens();
        if (refreshed == null) {
          throw ApiException.sessionExpired();
        }
      }
    }

    var response = await _execute(
      method: method,
      path: path,
      query: query,
      body: body,
      authenticated: authenticated,
      idempotencyKey: idempotencyKey,
      timeout: timeout,
      accept: accept,
    );

    if (response.statusCode == 401 && authenticated && allowRefresh) {
      final refreshed = await _refreshTokens();
      if (refreshed == null) {
        throw ApiException.sessionExpired();
      }
      response = await _execute(
        method: method,
        path: path,
        query: query,
        body: body,
        authenticated: authenticated,
        idempotencyKey: idempotencyKey,
        timeout: timeout,
        accept: accept,
      );
      if (response.statusCode == 401) {
        await _expireSession();
      }
    }

    return response;
  }

  Future<http.Response> _execute({
    required String method,
    required String path,
    Map<String, String?>? query,
    Object? body,
    required bool authenticated,
    String? idempotencyKey,
    Duration? timeout,
    required String accept,
  }) async {
    final request = http.Request(method, _resolve(path, query));
    request.headers['Accept'] = accept;
    if (body != null) {
      request.headers['Content-Type'] = 'application/json';
      request.body = jsonEncode(body);
    }
    if (idempotencyKey != null && idempotencyKey.isNotEmpty) {
      request.headers['Idempotency-Key'] = idempotencyKey;
    }
    if (authenticated) {
      final token = await tokenStore.accessToken();
      if (token != null && token.isNotEmpty) {
        request.headers['Authorization'] = 'Bearer $token';
      }
    }
    try {
      final streamed =
          await _http.send(request).timeout(timeout ?? defaultTimeout);
      return await http.Response.fromStream(streamed);
    } on TimeoutException {
      throw ApiException.timeout();
    } on SocketException catch (error) {
      throw ApiException.network(error);
    } on http.ClientException catch (error) {
      throw ApiException.network(error);
    }
  }

  Future<AuthTokens?> _refreshTokens() {
    final existing = _refreshInFlight;
    if (existing != null) return existing;
    late final Future<AuthTokens?> future;
    future = _performRefresh().whenComplete(() {
      if (identical(_refreshInFlight, future)) {
        _refreshInFlight = null;
      }
    });
    _refreshInFlight = future;
    return future;
  }

  Future<AuthTokens?> _performRefresh() async {
    final current = await tokenStore.load();
    if (current == null || current.refreshToken.isEmpty) {
      await _expireSession();
      return null;
    }
    final response = await _execute(
      method: 'POST',
      path: '/v1/auth/refresh',
      body: {'refresh_token': current.refreshToken},
      authenticated: false,
      accept: 'application/json',
    );
    if (!_isSuccess(response.statusCode)) {
      await _expireSession();
      return null;
    }
    final tokens = AuthTokens.fromApiJson(_decodeJsonResponse(response));
    await tokenStore.save(tokens);
    return tokens;
  }

  Future<void> _expireSession() async {
    await tokenStore.clear();
    final callback = onSessionExpired;
    if (callback != null) {
      await callback();
    }
  }

  Map<String, dynamic> _decodeJsonResponse(http.Response response) {
    final text = _text(response);
    if (!_isSuccess(response.statusCode)) {
      throw ApiException.fromHttp(
        response.statusCode,
        text,
        headers: response.headers,
      );
    }
    if (text.trim().isEmpty) return const {};
    try {
      final decoded = jsonDecode(text);
      if (decoded is Map<String, dynamic>) return decoded;
    } on FormatException {
      // Thrown below as an invalid response.
    }
    throw ApiException.invalidResponse(response.statusCode);
  }

  bool _isSuccess(int statusCode) => statusCode >= 200 && statusCode < 300;

  String _text(http.Response response) => utf8.decode(response.bodyBytes);

  Uri _resolve(String path, Map<String, String?>? query) {
    final base = baseUrl.toString().replaceFirst(RegExp(r'/$'), '');
    final suffix = path.startsWith('/') ? path : '/$path';
    final uri = Uri.parse('$base$suffix');
    if (query == null || query.isEmpty) return uri;
    final params = <String, String>{...uri.queryParameters};
    for (final entry in query.entries) {
      final value = entry.value;
      if (value != null && value.isNotEmpty) {
        params[entry.key] = value;
      }
    }
    if (params.isEmpty) return uri;
    return uri.replace(queryParameters: params);
  }
}
