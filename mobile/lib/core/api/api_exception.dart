import 'dart:convert';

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
        code: 'timeout',
        message: 'request timed out',
        kind: ApiErrorKind.timeout,
      );

  factory ApiException.network(Object error) => ApiException(
        statusCode: 0,
        code: 'network_error',
        message: error.toString(),
        kind: ApiErrorKind.network,
      );

  factory ApiException.invalidResponse(int statusCode) => ApiException(
        statusCode: statusCode,
        code: 'invalid_response',
        message: 'response was not valid JSON',
        kind: ApiErrorKind.invalidResponse,
      );

  factory ApiException.sessionExpired() => const ApiException(
        statusCode: 401,
        code: 'unauthenticated',
        message: 'session expired',
      );

  factory ApiException.fromHttp(
    int statusCode,
    String body, {
    Map<String, String>? headers,
  }) {
    var code = 'http_$statusCode';
    var message = 'request failed with status $statusCode';
    String? requestId;
    var fields = const <String, String>{};
    try {
      final decoded = jsonDecode(body);
      if (decoded is Map<String, dynamic>) {
        final error = decoded['error'];
        if (error is Map<String, dynamic>) {
          final rawCode = error['code'];
          if (rawCode is String && rawCode.isNotEmpty) code = rawCode;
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
  final String code;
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
    switch (field) {
      case 'email':
        return '邮箱';
      case 'password':
        return '密码';
      case 'amount':
        return '金额';
      case 'currency':
        return '币种';
      case 'to':
        return '收款钱包';
      case 'from':
        return '付款钱包';
      case 'sell_amount':
        return '卖出金额';
      case 'buy_amount':
        return '买入金额';
      case 'limit':
        return '分页数量';
      case 'cursor':
        return '分页游标';
      default:
        return field;
    }
  }

  String get displayMessage {
    switch (kind) {
      case ApiErrorKind.timeout:
        return '请求超时，请检查网络后重试';
      case ApiErrorKind.network:
        return '无法连接服务器，请检查网络';
      case ApiErrorKind.invalidResponse:
        return '服务器返回了无法识别的数据';
      case ApiErrorKind.http:
        break;
    }
    switch (code) {
      case 'unauthenticated':
        if (message.toLowerCase().contains('invalid email')) {
          return '邮箱或密码不正确';
        }
        return '登录已失效，请重新登录';
      case 'insufficient_funds':
        return '余额不足';
      case 'wallet_frozen':
        return '钱包已冻结，无法操作';
      case 'currency_mismatch':
        return '钱包币种不一致';
      case 'wallet_required':
        return '缺少对应币种的钱包，请先开通';
      case 'quote_expired':
        return '报价已过期，请重新询价';
      case 'quote_used':
        return '该报价已被使用';
      case 'idempotency_key_required':
        return '缺少幂等键，请重试';
      case 'idempotency_key_reused':
        return '相同幂等键被用于不同请求，请重新提交';
      case 'request_in_progress':
        return '请求仍在处理中，请稍后重试';
      case 'rate_limited':
        return '操作过于频繁，请稍后再试';
      case 'upstream_timeout':
        return '服务响应超时，请重试';
      case 'upstream_unavailable':
        return '服务暂时不可用，请稍后重试';
      case 'not_found':
        return '未找到对应记录';
      case 'forbidden':
        return '没有权限执行此操作';
      case 'invalid_input':
        if (fields.isNotEmpty) {
          return '请检查输入：${fields.keys.map(_fieldLabel).join('、')}';
        }
        return message.replaceFirst('invalid input: ', '输入有误：');
      case 'conflict':
        if (message.contains('email already registered')) return '该邮箱已注册';
        if (message.contains('already has a wallet')) return '该币种钱包已存在';
        return '数据已存在或冲突';
      case 'bad_request':
        return message.replaceFirst('bad_request: ', '请求有误：');
      default:
        if (statusCode >= 500) return '服务暂时不可用，请稍后重试';
        if (message.isNotEmpty && !message.startsWith('http_')) return message;
        return '请求失败（$statusCode）';
    }
  }

  @override
  String toString() => 'ApiException($statusCode $code): $message';
}
