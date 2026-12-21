import 'dart:convert';

import '../localization/app_strings.dart';

abstract final class ApiErrorCode {
  static const int badRequest = 40000;
  static const int idempotencyKeyRequired = 40001;
  static const int unauthenticated = 40100;
  static const int forbidden = 40300;
  static const int notFound = 40400;
  static const int conflict = 40900;
  static const int requestInProgress = 40901;
  static const int bodyTooLarge = 41300;
  static const int invalidInput = 42200;
  static const int failedPrecondition = 42201;
  static const int idempotencyKeyReused = 42202;
  static const int insufficientFunds = 42203;
  static const int walletFrozen = 42204;
  static const int holdSettled = 42205;
  static const int currencyMismatch = 42206;
  static const int walletRequired = 42207;
  static const int quoteExpired = 42208;
  static const int quoteUsed = 42209;
  static const int stale = 42210;
  static const int rejected = 42211;
  static const int permanent = 42212;
  static const int undecodable = 42213;
  static const int webhook = 42214;
  static const int rateLimited = 42900;
  static const int internal = 50000;
  static const int upstreamUnavailable = 50200;
  static const int transient = 50300;
  static const int unavailable = 50301;
  static const int upstreamTimeout = 50400;
}

enum ApiErrorKind { http, network, timeout, invalidResponse }

class ApiException implements Exception {
  const ApiException({
    required this.statusCode,
    required this.code,
    required this.message,
    this.requestId,
    this.fields = const {},
    this.kind = ApiErrorKind.http,
  });

  factory ApiException.timeout() => const ApiException(
        statusCode: 0,
        code: 0,
        message: 'request timed out',
        kind: ApiErrorKind.timeout,
      );

  factory ApiException.network(Object error) => ApiException(
        statusCode: 0,
        code: 0,
        message: error.toString(),
        kind: ApiErrorKind.network,
      );

  factory ApiException.invalidResponse(int statusCode) => ApiException(
        statusCode: statusCode,
        code: 0,
        message: 'response was not valid JSON',
        kind: ApiErrorKind.invalidResponse,
      );

  factory ApiException.sessionExpired() => const ApiException(
        statusCode: 401,
        code: ApiErrorCode.unauthenticated,
        message: 'session expired',
      );

  factory ApiException.fromHttp(
    int statusCode,
    String body, {
    Map<String, String>? headers,
  }) {
    var code = 0;
    var message = 'request failed with status $statusCode';
    String? requestId;
    var fields = const <String, String>{};
    try {
      final decoded = jsonDecode(body);
      if (decoded is Map<String, dynamic>) {
        final error = decoded['error'];
        if (error is Map<String, dynamic>) {
          final rawCode = error['code'];
          if (rawCode is num) code = rawCode.toInt();
          final rawMessage = error['message'];
          if (rawMessage is String && rawMessage.isNotEmpty) {
            message = rawMessage;
          }
          final rawRequestId = error['request_id'];
          if (rawRequestId is String && rawRequestId.isNotEmpty) {
            requestId = rawRequestId;
          }
          final rawFields = error['fields'];
          if (rawFields is Map<String, dynamic>) {
            final parsed = <String, String>{};
            for (final entry in rawFields.entries) {
              final value = entry.value;
              if (value is String) parsed[entry.key] = value;
            }
            fields = parsed;
          }
        }
      }
    } on FormatException {
      // Non-JSON error bodies keep the status-based fallback.
    }
    requestId ??= _headerValue(headers, 'x-request-id');
    return ApiException(
      statusCode: statusCode,
      code: code,
      message: message,
      requestId: requestId,
      fields: fields,
    );
  }

  final int statusCode;
  final int code;
  final String message;
  final String? requestId;
  final Map<String, String> fields;
  final ApiErrorKind kind;

  static String? _headerValue(Map<String, String>? headers, String name) {
    if (headers == null) return null;
    for (final entry in headers.entries) {
      if (entry.key.toLowerCase() == name) return entry.value;
    }
    return null;
  }

  static String _fieldLabel(String field) {
    final strings = AppStrings.current;
    switch (field) {
      case 'email':
        return strings.t('邮箱', 'Email');
      case 'password':
        return strings.t('密码', 'Password');
      case 'amount':
        return strings.t('金额', 'Amount');
      case 'currency':
        return strings.t('币种', 'Currency');
      case 'to':
        return strings.t('收款钱包', 'Recipient wallet');
      case 'from':
        return strings.t('付款钱包', 'Payer wallet');
      case 'sell_amount':
        return strings.t('卖出金额', 'Sell amount');
      case 'buy_amount':
        return strings.t('买入金额', 'Buy amount');
      case 'limit':
        return strings.t('分页数量', 'Page size');
      case 'cursor':
        return strings.t('分页游标', 'Cursor');
      default:
        return field;
    }
  }

  String get displayMessage {
    final strings = AppStrings.current;
    switch (kind) {
      case ApiErrorKind.timeout:
        return strings.t('请求超时，请检查网络后重试',
            'Request timed out; check your connection and retry');
      case ApiErrorKind.network:
        return strings.t(
            '无法连接服务器，请检查网络', 'Cannot reach the server; check your connection');
      case ApiErrorKind.invalidResponse:
        return strings.t(
            '服务器返回了无法识别的数据', 'The server returned unrecognized data');
      case ApiErrorKind.http:
        break;
    }
    switch (code) {
      case ApiErrorCode.unauthenticated:
        if (message.toLowerCase().contains('invalid email')) {
          return strings.t('邮箱或密码不正确', 'Incorrect email or password');
        }
        return strings.t(
            '登录已失效，请重新登录', 'Session expired; please sign in again');
      case ApiErrorCode.insufficientFunds:
        return strings.t('余额不足', 'Insufficient funds');
      case ApiErrorCode.walletFrozen:
        return strings.t('钱包已冻结，无法操作', 'Wallet is frozen');
      case ApiErrorCode.currencyMismatch:
        return strings.t('钱包币种不一致', 'Wallet currencies do not match');
      case ApiErrorCode.walletRequired:
        return strings.t(
            '缺少对应币种的钱包，请先开通', 'Open a wallet in that currency first');
      case ApiErrorCode.quoteExpired:
        return strings.t('报价已过期，请重新询价', 'Quote expired; request a new one');
      case ApiErrorCode.quoteUsed:
        return strings.t('该报价已被使用', 'This quote has already been used');
      case ApiErrorCode.idempotencyKeyRequired:
        return strings.t('缺少幂等键，请重试', 'Missing idempotency key; retry');
      case ApiErrorCode.idempotencyKeyReused:
        return strings.t('相同幂等键被用于不同请求，请重新提交',
            'The idempotency key was reused for a different request; submit again');
      case ApiErrorCode.requestInProgress:
        return strings.t('请求仍在处理中，请稍后重试',
            'The request is still in progress; try again later');
      case ApiErrorCode.rateLimited:
        return strings.t('操作过于频繁，请稍后再试', 'Too many requests; try again later');
      case ApiErrorCode.upstreamTimeout:
        return strings.t('服务响应超时，请重试', 'Service timed out; please retry');
      case ApiErrorCode.upstreamUnavailable:
        return strings.t('服务暂时不可用，请稍后重试',
            'Service temporarily unavailable; try again later');
      case ApiErrorCode.notFound:
        return strings.t('未找到对应记录', 'Record not found');
      case ApiErrorCode.forbidden:
        return strings.t('没有权限执行此操作', 'You do not have permission to do that');
      case ApiErrorCode.invalidInput:
        if (fields.isNotEmpty) {
          return strings.t('请检查输入：${fields.keys.map(_fieldLabel).join('、')}',
              'Check these fields: ${fields.keys.map(_fieldLabel).join(', ')}');
        }
        return message.replaceFirst(
            'invalid input: ', strings.t('输入有误：', 'Invalid input: '));
      case ApiErrorCode.conflict:
        if (message.contains('email already registered')) {
          return strings.t('该邮箱已注册', 'This email is already registered');
        }
        if (message.contains('already has a wallet')) {
          return strings.t(
              '该币种钱包已存在', 'A wallet in this currency already exists');
        }
        return strings.t('数据已存在或冲突', 'Data already exists or conflicts');
      case ApiErrorCode.badRequest:
        return message.replaceFirst(
            'bad_request: ', strings.t('请求有误：', 'Bad request: '));
      default:
        if (statusCode >= 500) {
          return strings.t('服务暂时不可用，请稍后重试',
              'Service temporarily unavailable; try again later');
        }
        if (message.isNotEmpty && !message.startsWith('http_')) return message;
        return strings.t('请求失败（$statusCode）', 'Request failed ($statusCode)');
    }
  }

  @override
  String toString() => 'ApiException($statusCode $code): $message';
}
