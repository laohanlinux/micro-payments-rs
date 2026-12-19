import '../../core/json_helpers.dart';
import '../../core/money.dart';

enum TransferState {
  pending('pending', '等待处理'),
  inReview('in_review', '人工审核中'),
  fundsHeld('funds_held', '资金已冻结'),
  completed('completed', '已完成'),
  compensating('compensating', '处理异常'),
  failed('failed', '失败'),
  reversed('reversed', '已退回'),
  unknown('unknown', '未知状态');

  const TransferState(this.wireValue, this.label);

  final String wireValue;
  final String label;

  bool get isFinal =>
      this == TransferState.completed ||
      this == TransferState.failed ||
      this == TransferState.reversed;

  bool get isActive => !isFinal;

  String get description {
    switch (this) {
      case TransferState.pending:
        return '转账已受理，正在排队处理';
      case TransferState.inReview:
        return '风控要求人工审核，审核通过后自动入账';
      case TransferState.fundsHeld:
        return '资金已冻结，等待转入收款钱包';
      case TransferState.completed:
        return '资金已到达收款钱包';
      case TransferState.compensating:
        return '转账处理异常，正在自动退回资金';
      case TransferState.failed:
        return '转账失败，资金未转出';
      case TransferState.reversed:
        return '转账已被拒绝或撤销，资金已退回付款钱包';
      case TransferState.unknown:
        return '暂时无法识别当前状态';
    }
  }

  static TransferState parse(Object? value) {
    if (value is! String) return TransferState.unknown;
    for (final state in TransferState.values) {
      if (state.wireValue == value) return state;
    }
    return TransferState.unknown;
  }
}

class Transfer {
  const Transfer({
    required this.id,
    required this.fromWalletId,
    required this.toWalletId,
    required this.amount,
    required this.currency,
    required this.state,
    required this.failureReason,
    required this.createdAt,
    required this.updatedAt,
  });

  final String id;
  final String fromWalletId;
  final String toWalletId;
  final int amount;
  final String currency;
  final TransferState state;
  final String failureReason;
  final DateTime createdAt;
  final DateTime updatedAt;

  factory Transfer.fromJson(Map<String, dynamic> json) => Transfer(
        id: requireString(json, 'id'),
        fromWalletId: requireString(json, 'from'),
        toWalletId: requireString(json, 'to'),
        amount: requireInt(json, 'amount'),
        currency: requireString(json, 'currency'),
        state: TransferState.parse(json['state']),
        failureReason: optionalString(json, 'failure_reason'),
        createdAt: requireTimestamp(json, 'created_at'),
        updatedAt: requireTimestamp(json, 'updated_at'),
      );

  Money get money => Money(amountMinor: amount, currency: currency);
}
