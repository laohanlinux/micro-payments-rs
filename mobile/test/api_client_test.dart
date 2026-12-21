import 'dart:convert';

import 'package:flutter_test/flutter_test.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';
import 'package:payments_mobile/core/api/api_client.dart';
import 'package:payments_mobile/core/api/api_exception.dart';
import 'package:payments_mobile/core/api/token_store.dart';
import 'package:payments_mobile/core/storage/key_value_store.dart';

Future<TokenStore> _storeWithTokens({
  String access = 'access-token-1',
  String refresh = 'refresh-token-1',
  int expiresIn = 3600,
}) async {
  final store = TokenStore(MemoryKeyValueStore());
  await store.save(
    AuthTokens(
      accessToken: access,
      refreshToken: refresh,
      expiresIn: expiresIn,
      issuedAt: DateTime.now().toUtc(),
    ),
  );
  return store;
}

http.Response _jsonResponse(int status, Object body,
    {Map<String, String>? headers}) {
  return http.Response.bytes(
    utf8.encode(jsonEncode(body)),
    status,
    headers: {'content-type': 'application/json; charset=utf-8', ...?headers},
  );
}

void main() {
  test('attaches auth, idempotency, and parses JSON responses', () async {
    final tokenStore = await _storeWithTokens();
    late http.Request captured;
    final client = MockClient((request) async {
      captured = request;
      return _jsonResponse(
        201,
        {
          'transaction_id': 'tx-1',
          'wallet_id': 'w-1',
          'amount': {'amount': 1250, 'currency': 'USD'},
          'created_at': '2026-12-19T10:00:00Z',
        },
        headers: {'idempotent-replayed': 'true'},
      );
    });
    final api = ApiClient(
      baseUrl: Uri.parse('http://gateway.test:8080'),
      httpClient: client,
      tokenStore: tokenStore,
    );
    final json = await api.postJson(
      '/v1/wallets/w-1/deposits',
      body: {'amount': 1250, 'currency': 'USD'},
      idempotencyKey: 'key-1',
    );
    expect(json['transaction_id'], 'tx-1');
    expect(captured.method, 'POST');
    expect(captured.url.toString(),
        'http://gateway.test:8080/v1/wallets/w-1/deposits');
    expect(captured.headers['Authorization'], 'Bearer access-token-1');
    expect(captured.headers['Idempotency-Key'], 'key-1');
    expect(jsonDecode(captured.body), {'amount': 1250, 'currency': 'USD'});
  });

  test('omits empty query parameters and sends non-empty ones', () async {
    final tokenStore = await _storeWithTokens();
    late Uri captured;
    final client = MockClient((request) async {
      captured = request.url;
      return _jsonResponse(200, {
        'entries': <Object>[],
        'next_cursor': '',
      });
    });
    final api = ApiClient(
      baseUrl: Uri.parse('http://gateway.test:8080/'),
      httpClient: client,
      tokenStore: tokenStore,
    );
    await api.getJson(
      '/v1/wallets/w-1/entries',
      query: {'cursor': '', 'limit': '20'},
    );
    expect(captured.path, '/v1/wallets/w-1/entries');
    expect(captured.queryParameters, {'limit': '20'});
  });

  test('single-flights refresh across concurrent 401 responses and retries',
      () async {
    final tokenStore = await _storeWithTokens();
    var refreshCalls = 0;
    var balanceCalls = 0;
    final client = MockClient((request) async {
      if (request.url.path == '/v1/auth/refresh') {
        refreshCalls++;
        await Future<void>.delayed(const Duration(milliseconds: 20));
        expect(jsonDecode(request.body), {'refresh_token': 'refresh-token-1'});
        return _jsonResponse(200, {
          'access_token': 'access-2',
          'refresh_token': 'refresh-2',
          'token_type': 'Bearer',
          'expires_in': 3600,
        });
      }
      if (request.url.path == '/v1/wallets/w-1/balance') {
        balanceCalls++;
        if (request.headers['Authorization'] == 'Bearer access-token-1') {
          return _jsonResponse(401, {
            'error': {
              'code': ApiErrorCode.unauthenticated,
              'message': 'expired token'
            },
          });
        }
        if (request.headers['Authorization'] == 'Bearer access-2') {
          return _jsonResponse(200, {
            'wallet_id': 'w-1',
            'balance': {'amount': 500, 'currency': 'USD'},
          });
        }
      }
      return _jsonResponse(404, {
        'error': {'code': ApiErrorCode.notFound, 'message': 'not found'},
      });
    });
    final api = ApiClient(
      baseUrl: Uri.parse('http://gateway.test:8080'),
      httpClient: client,
      tokenStore: tokenStore,
    );

    final results = await Future.wait([
      api.getJson('/v1/wallets/w-1/balance'),
      api.getJson('/v1/wallets/w-1/balance'),
    ]);

    expect(refreshCalls, 1);
    expect(balanceCalls, 4);
    expect((results[0]['balance'] as Map<String, dynamic>)['amount'], 500);
    expect((results[1]['balance'] as Map<String, dynamic>)['amount'], 500);
    final saved = await tokenStore.load();
    expect(saved!.accessToken, 'access-2');
    expect(saved.refreshToken, 'refresh-2');
  });

  test('proactively refreshes an access token that is about to expire',
      () async {
    final tokenStore = await _storeWithTokens(expiresIn: 5);
    var refreshCalls = 0;
    final client = MockClient((request) async {
      if (request.url.path == '/v1/auth/refresh') {
        refreshCalls++;
        return _jsonResponse(200, {
          'access_token': 'fresh-access',
          'refresh_token': 'fresh-refresh',
          'token_type': 'Bearer',
          'expires_in': 3600,
        });
      }
      expect(request.headers['Authorization'], 'Bearer fresh-access');
      return _jsonResponse(200, {'id': 'user-1', 'email': 'alice@example.com'});
    });
    final api = ApiClient(
      baseUrl: Uri.parse('http://gateway.test:8080'),
      httpClient: client,
      tokenStore: tokenStore,
    );
    final user = await api.getJson('/v1/auth/me');
    expect(user['id'], 'user-1');
    expect(refreshCalls, 1);
  });

  test('clears session and notifies when refresh fails', () async {
    final tokenStore = await _storeWithTokens();
    var expiredCallbacks = 0;
    final client = MockClient((request) async {
      if (request.url.path == '/v1/auth/refresh') {
        return _jsonResponse(401, {
          'error': {
            'code': ApiErrorCode.unauthenticated,
            'message': 'invalid refresh token'
          },
        });
      }
      return _jsonResponse(401, {
        'error': {'code': ApiErrorCode.unauthenticated, 'message': 'expired'},
      });
    });
    final api = ApiClient(
      baseUrl: Uri.parse('http://gateway.test:8080'),
      httpClient: client,
      tokenStore: tokenStore,
      onSessionExpired: () async => expiredCallbacks++,
    );
    await expectLater(
      api.getJson('/v1/wallets/w-1/balance'),
      throwsA(isA<ApiException>()
          .having((error) => error.statusCode, 'status', 401)),
    );
    expect(expiredCallbacks, 1);
    expect(await tokenStore.load(), isNull);
  });

  test('maps error envelopes with code, fields, and request id', () async {
    final tokenStore = await _storeWithTokens();
    final client = MockClient((request) async {
      return _jsonResponse(422, {
        'error': {
          'code': ApiErrorCode.invalidInput,
          'message': 'invalid input: email, amount',
          'request_id': 'req-42',
          'fields': {'email': 'is invalid', 'amount': 'is invalid'},
        },
      });
    });
    final api = ApiClient(
      baseUrl: Uri.parse('http://gateway.test:8080'),
      httpClient: client,
      tokenStore: tokenStore,
    );
    try {
      await api.getJson('/v1/wallets/w-1/balance');
      fail('expected ApiException');
    } on ApiException catch (error) {
      expect(error.statusCode, 422);
      expect(error.code, ApiErrorCode.invalidInput);
      expect(error.requestId, 'req-42');
      expect(error.fields.keys, containsAll(['email', 'amount']));
      expect(error.displayMessage, contains('邮箱'));
      expect(error.displayMessage, contains('金额'));
    }
  });

  test('maps known rule errors to friendly Chinese messages', () {
    expect(
      ApiException.fromHttp(
        422,
        jsonEncode({
          'error': {
            'code': ApiErrorCode.insufficientFunds,
            'message': 'insufficient funds'
          },
        }),
      ).displayMessage,
      '余额不足',
    );
    expect(
      ApiException.fromHttp(
        409,
        jsonEncode({
          'error': {
            'code': ApiErrorCode.conflict,
            'message': 'conflict: email already registered',
          },
        }),
      ).displayMessage,
      '该邮箱已注册',
    );
    expect(
      ApiException.fromHttp(
        401,
        jsonEncode({
          'error': {
            'code': ApiErrorCode.unauthenticated,
            'message': 'invalid email or password'
          },
        }),
      ).displayMessage,
      '邮箱或密码不正确',
    );
  });

  test('surfaces timeouts as ApiException with timeout kind', () async {
    final tokenStore = await _storeWithTokens();
    final client = MockClient((request) async {
      await Future<void>.delayed(const Duration(milliseconds: 100));
      return _jsonResponse(200, {'id': 'user-1'});
    });
    final api = ApiClient(
      baseUrl: Uri.parse('http://gateway.test:8080'),
      httpClient: client,
      tokenStore: tokenStore,
      defaultTimeout: const Duration(milliseconds: 10),
    );
    try {
      await api.getJson('/v1/auth/me');
      fail('expected ApiException');
    } on ApiException catch (error) {
      expect(error.kind, ApiErrorKind.timeout);
    }
  });
}
