import 'dart:convert';

import 'package:http/http.dart' as http;
import 'package:http/testing.dart';
import 'package:payments_mobile/core/api/api_exception.dart';
import 'package:payments_mobile/core/json_helpers.dart';

class FakeGateway {
  FakeGateway() {
    wallets[targetWalletId] = {
      'id': targetWalletId,
      'owner_id': 'user-2',
      'currency': 'USD',
      'created_at': '2026-12-01T00:00:00Z',
    };
    balances[targetWalletId] = 0;
    entries[targetWalletId] = [];
  }

  static const String targetWalletId = '00000000-0000-4000-8000-000000000002';
  static const String accessToken = 'access-token-1';
  static const String refreshToken = 'refresh-token-1';
  static const String userId = 'user-1';
  static const String userCreatedAt = '2026-01-02T03:04:05Z';

  String email = 'alice@example.com';
  String password = 'correct-horse-battery';
  bool registered = true;

  final Map<String, Map<String, dynamic>> wallets = {};
  final Map<String, int> balances = {};
  final Map<String, List<Map<String, dynamic>>> entries = {};
  final Map<String, Map<String, dynamic>> depositResponses = {};
  final Map<String, Map<String, dynamic>> transfers = {};
  final Map<String, Map<String, dynamic>> transferResponses = {};
  final Map<String, Map<String, dynamic>> quotes = {};
  final Map<String, Map<String, dynamic>> conversionResponses = {};
  final List<Map<String, dynamic>> conversions = [];
  bool failConversionHistory = false;
  final Set<String> failingRequests = {};
  bool emptyStatement = false;
  int entriesPageSize = 100;
  Duration quoteTtl = const Duration(minutes: 5);
  final List<String> requestLog = [];

  int _walletSeq = 0;
  int _entrySeq = 0;
  int _transferSeq = 0;
  int _quoteSeq = 0;

  late final http.Client client = MockClient(_handle);

  void completeTransfer(String id) {
    final transfer = transfers[id];
    if (transfer == null) return;
    transfer['state'] = 'completed';
    transfer['updated_at'] = _now();
  }

  Future<http.Response> _handle(http.Request request) async {
    final method = request.method;
    final path = request.url.path;
    final parts = request.url.pathSegments;
    requestLog.add('$method $path');

    if (failingRequests.contains('$method $path')) {
      return _error(503, ApiErrorCode.upstreamUnavailable, 'injected failure');
    }

    if (method == 'POST' && path == '/v1/auth/login') {
      final body = decodeJsonObject(request.body);
      if (!registered ||
          body['email'] != email ||
          body['password'] != password) {
        return _error(
            401, ApiErrorCode.unauthenticated, 'invalid email or password');
      }
      return _json(200, _tokens());
    }
    if (method == 'POST' && path == '/v1/auth/register') {
      final body = decodeJsonObject(request.body);
      final emailValue = body['email'];
      final passwordValue = body['password'];
      if (emailValue is! String || passwordValue is! String) {
        return _error(422, ApiErrorCode.invalidInput, 'invalid input: email');
      }
      if (registered &&
          emailValue.trim().toLowerCase() == email.toLowerCase()) {
        return _error(
            409, ApiErrorCode.conflict, 'conflict: email already registered');
      }
      email = emailValue.trim();
      password = passwordValue;
      registered = true;
      return _json(
          201, {'id': userId, 'email': email, 'created_at': userCreatedAt});
    }
    if (method == 'POST' && path == '/v1/auth/refresh') {
      final body = decodeJsonObject(request.body);
      if (body['refresh_token'] != refreshToken) {
        return _error(
            401, ApiErrorCode.unauthenticated, 'invalid refresh token');
      }
      return _json(200, _tokens());
    }

    final authorization = _header(request, 'authorization');
    if (authorization != 'Bearer $accessToken') {
      return _error(
          401, ApiErrorCode.unauthenticated, 'missing or invalid bearer token');
    }

    if (method == 'GET' && path == '/v1/auth/me') {
      return _json(
          200, {'id': userId, 'email': email, 'created_at': userCreatedAt});
    }
    if (method == 'POST' && path == '/v1/auth/logout') {
      return http.Response('', 204);
    }

    if (parts.length >= 2 && parts[0] == 'v1' && parts[1] == 'wallets') {
      return _handleWallets(request, method, parts);
    }
    if (parts.length >= 2 && parts[0] == 'v1' && parts[1] == 'transfers') {
      return _handleTransfers(request, method, parts);
    }
    if (parts.length >= 2 && parts[0] == 'v1' && parts[1] == 'fx') {
      return _handleFx(request, method, parts);
    }
    return _error(404, ApiErrorCode.notFound, 'route not found: $method $path');
  }

  http.Response _handleWallets(
      http.Request request, String method, List<String> parts) {
    if (method == 'POST' && parts.length == 2) {
      final body = decodeJsonObject(request.body);
      final currency = body['currency'];
      if (currency is! String || currency.length != 3) {
        return _error(
            422, ApiErrorCode.invalidInput, 'invalid input: currency');
      }
      final exists = wallets.values.any(
        (wallet) =>
            wallet['owner_id'] == userId && wallet['currency'] == currency,
      );
      if (exists) {
        return _error(409, ApiErrorCode.conflict,
            'conflict: owner already has a wallet in $currency');
      }
      final id =
          '00000000-0000-4000-8000-${(++_walletSeq).toString().padLeft(12, '0')}';
      final wallet = {
        'id': id,
        'owner_id': userId,
        'currency': currency,
        'created_at': _now(),
      };
      wallets[id] = wallet;
      balances[id] = 0;
      entries[id] = [];
      return _json(201, wallet);
    }
    if (parts.length < 3) {
      return _error(404, ApiErrorCode.notFound, 'not found');
    }
    final walletId = parts[2];
    final wallet = wallets[walletId];
    if (wallet == null) return _error(404, ApiErrorCode.notFound, 'not found');
    if (method == 'GET' && parts.length == 3) {
      return _json(200, wallet);
    }
    if (method == 'GET' && parts.length == 4 && parts[3] == 'balance') {
      return _json(200, {
        'wallet_id': walletId,
        'balance': {
          'amount': balances[walletId] ?? 0,
          'currency': wallet['currency'],
        },
      });
    }
    if (method == 'POST' && parts.length == 4 && parts[3] == 'deposits') {
      final key = _header(request, 'idempotency-key');
      if (key == null || key.isEmpty) {
        return _error(400, ApiErrorCode.idempotencyKeyRequired,
            'Idempotency-Key is required');
      }
      final cached = depositResponses[key];
      if (cached != null) {
        return _json(201, cached, headers: {'idempotent-replayed': 'true'});
      }
      final body = decodeJsonObject(request.body);
      final amount = body['amount'];
      final currency = body['currency'];
      if (amount is! int || amount <= 0 || currency is! String) {
        return _error(422, ApiErrorCode.invalidInput, 'invalid input: amount');
      }
      if (currency != wallet['currency']) {
        return _error(
            422, ApiErrorCode.failedPrecondition, 'currency mismatch');
      }
      balances[walletId] = (balances[walletId] ?? 0) + amount;
      final entryId = ++_entrySeq;
      final transactionId = 'tx-dep-$entryId';
      entries[walletId]!.insert(0, {
        'id': entryId,
        'transaction_id': transactionId,
        'direction': 'credit',
        'amount': {'amount': amount, 'currency': currency},
        'created_at': _now(),
      });
      final response = {
        'transaction_id': transactionId,
        'wallet_id': walletId,
        'amount': {'amount': amount, 'currency': currency},
        'created_at': _now(),
      };
      depositResponses[key] = response;
      return _json(201, response);
    }
    if (method == 'GET' && parts.length == 4 && parts[3] == 'entries') {
      final all = entries[walletId] ?? const <Map<String, dynamic>>[];
      final query = request.url.queryParameters;
      final requested = int.tryParse(query['limit'] ?? '') ?? entriesPageSize;
      final limit = requested < entriesPageSize ? requested : entriesPageSize;
      final start = int.tryParse(query['cursor'] ?? '') ?? 0;
      final safeStart = start.clamp(0, all.length);
      final end = (safeStart + limit).clamp(safeStart, all.length);
      return _json(200, {
        'entries': all.sublist(safeStart, end),
        'next_cursor': end < all.length ? '$end' : '',
      });
    }
    if (method == 'GET' && parts.length == 4 && parts[3] == 'statement.csv') {
      final csv = StringBuffer()
        ..writeln('date,description,amount,balance,currency,transaction_id');
      if (!emptyStatement) {
        csv.writeln('2026-12-19T10:00:00Z,deposit,10.00,10.00,USD,tx-dep-1');
      }
      return http.Response.bytes(
        utf8.encode(csv.toString()),
        200,
        headers: {'content-type': 'text/csv; charset=utf-8'},
      );
    }
    return _error(404, ApiErrorCode.notFound, 'not found');
  }

  http.Response _handleTransfers(
      http.Request request, String method, List<String> parts) {
    if (method == 'POST' && parts.length == 2) {
      final key = _header(request, 'idempotency-key');
      if (key == null || key.isEmpty) {
        return _error(400, ApiErrorCode.idempotencyKeyRequired,
            'Idempotency-Key is required');
      }
      final cached = transferResponses[key];
      if (cached != null) {
        return _json(202, cached, headers: {'idempotent-replayed': 'true'});
      }
      final body = decodeJsonObject(request.body);
      final from = body['from'];
      final to = body['to'];
      final amount = body['amount'];
      final currency = body['currency'];
      if (from is! String ||
          to is! String ||
          amount is! int ||
          currency is! String) {
        return _error(
            422, ApiErrorCode.invalidInput, 'invalid input: to, amount');
      }
      final fromWallet = wallets[from];
      final toWallet = wallets[to];
      if (fromWallet == null || toWallet == null) {
        return _error(404, ApiErrorCode.notFound, 'wallet not found');
      }
      if (fromWallet['currency'] != currency ||
          toWallet['currency'] != currency) {
        return _error(422, ApiErrorCode.currencyMismatch,
            'wallets have different currencies');
      }
      if ((balances[from] ?? 0) < amount) {
        return _error(
            422, ApiErrorCode.insufficientFunds, 'insufficient funds');
      }
      balances[from] = (balances[from] ?? 0) - amount;
      balances[to] = (balances[to] ?? 0) + amount;
      final id = 't-${++_transferSeq}';
      final now = _now();
      final transfer = {
        'id': id,
        'from': from,
        'to': to,
        'amount': amount,
        'currency': currency,
        'state': 'pending',
        'failure_reason': '',
        'created_at': now,
        'updated_at': now,
      };
      transfers[id] = transfer;
      transferResponses[key] = transfer;
      return _json(202, transfer, headers: {'location': '/v1/transfers/$id'});
    }
    if (method == 'GET' && parts.length == 3) {
      final transfer = transfers[parts[2]];
      if (transfer == null) {
        return _error(404, ApiErrorCode.notFound, 'not found');
      }
      return _json(200, transfer);
    }
    return _error(404, ApiErrorCode.notFound, 'not found');
  }

  http.Response _handleFx(
      http.Request request, String method, List<String> parts) {
    if (method == 'GET' && parts.length == 3 && parts[2] == 'conversions') {
      if (failConversionHistory) {
        return _error(503, ApiErrorCode.upstreamUnavailable,
            'conversion history is unavailable');
      }
      final query = request.url.queryParameters;
      final limitText = query['limit'] ?? '';
      final limit = limitText.isEmpty ? 20 : int.tryParse(limitText) ?? 0;
      if (limit < 1 || limit > 100) {
        return _error(422, ApiErrorCode.invalidInput, 'invalid input: limit');
      }
      final cursorText = query['cursor'] ?? '';
      final offset = cursorText.isEmpty ? 0 : int.tryParse(cursorText);
      if (offset == null || offset < 0) {
        return _error(422, ApiErrorCode.invalidInput, 'invalid input: cursor');
      }
      final start = offset.clamp(0, conversions.length);
      final end = (start + limit).clamp(start, conversions.length);
      return _json(200, {
        'conversions': conversions.sublist(start, end),
        'next_cursor': end < conversions.length ? '$end' : '',
      });
    }
    if (method == 'POST' && parts.length == 3 && parts[2] == 'quotes') {
      final body = decodeJsonObject(request.body);
      final from = body['from'];
      final to = body['to'];
      final sellAmount = body['sell_amount'];
      final buyAmount = body['buy_amount'];
      if (from is! String ||
          to is! String ||
          sellAmount is! int ||
          buyAmount is! int) {
        return _error(
            422, ApiErrorCode.invalidInput, 'invalid input: from, to');
      }
      if (from == to) {
        return _error(422, ApiErrorCode.invalidInput, 'invalid input: to');
      }
      const rate = '0.9215';
      final int sellMinor;
      final int buyMinor;
      if (sellAmount > 0) {
        sellMinor = sellAmount;
        buyMinor = (sellAmount * 9215) ~/ 10000;
      } else {
        buyMinor = buyAmount;
        sellMinor = (buyAmount * 10000 + 9214) ~/ 9215;
      }
      final id = 'q-${++_quoteSeq}';
      final quote = <String, dynamic>{
        'id': id,
        'sell': {'amount': sellMinor, 'currency': from},
        'buy': {'amount': buyMinor, 'currency': to},
        'fee': {'amount': sellMinor ~/ 100, 'currency': from},
        'rate': rate,
        'expires_at': DateTime.now().toUtc().add(quoteTtl).toIso8601String(),
      };
      quotes[id] = quote;
      return _json(201, quote);
    }
    if (method == 'POST' && parts.length == 3 && parts[2] == 'conversions') {
      final key = _header(request, 'idempotency-key');
      if (key == null || key.isEmpty) {
        return _error(400, ApiErrorCode.idempotencyKeyRequired,
            'Idempotency-Key is required');
      }
      final cached = conversionResponses[key];
      if (cached != null) {
        return _json(201, cached, headers: {'idempotent-replayed': 'true'});
      }
      final body = decodeJsonObject(request.body);
      final quoteId = body['quote_id'];
      if (quoteId is! String) {
        return _error(
            422, ApiErrorCode.invalidInput, 'invalid input: quote_id');
      }
      final quote = quotes[quoteId];
      if (quote == null) {
        return _error(404, ApiErrorCode.notFound, 'quote not found');
      }
      if (quote['transaction_id'] != null) {
        return _error(422, ApiErrorCode.quoteUsed, 'quote was already used');
      }
      final converted = Map<String, dynamic>.from(quote)
        ..['transaction_id'] = 'fx-tx-$quoteId';
      quotes[quoteId] = converted;
      conversionResponses[key] = converted;
      conversions.insert(0, {
        'id': converted['transaction_id'],
        'quote_id': converted['id'],
        'sell': converted['sell'],
        'buy': converted['buy'],
        'fee': converted['fee'],
        'rate': converted['rate'],
        'status': 'completed',
        'created_at': _now(),
      });
      return _json(201, converted);
    }
    return _error(404, ApiErrorCode.notFound, 'not found');
  }

  Map<String, dynamic> _tokens() => {
        'access_token': accessToken,
        'token_type': 'Bearer',
        'expires_in': 3600,
        'refresh_token': refreshToken,
      };

  String _now() => DateTime.now().toUtc().toIso8601String();

  String? _header(http.BaseRequest request, String name) {
    for (final entry in request.headers.entries) {
      if (entry.key.toLowerCase() == name) return entry.value;
    }
    return null;
  }

  http.Response _json(int status, Object body, {Map<String, String>? headers}) {
    return http.Response.bytes(
      utf8.encode(jsonEncode(body)),
      status,
      headers: {'content-type': 'application/json; charset=utf-8', ...?headers},
    );
  }

  http.Response _error(int status, int code, String message) {
    return _json(status, {
      'error': {'code': code, 'message': message},
    });
  }
}
