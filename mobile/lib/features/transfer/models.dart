import '../../core/json_helpers.dart';
import '../../core/localization/app_strings.dart';
import '../../core/money.dart';

enum TransferState {
  pending('pending', '等待处理', 'Pending'),
  inReview('in_review', '人工审核中', 'In review'),
  fundsHeld('funds_held', '资金已冻结', 'Funds held'),
  completed('completed', '已完成', 'Completed'),
  compensating('compensating', '处理异常', 'Compensating'),
  failed('failed', '失败', 'Failed'),
  reversed('reversed', '已退回', 'Reversed'),
  unknown('unknown', '未知状态', 'Unknown');

  const TransferState(this.wireValue, this._zhLabel, this._enLabel);

  final String wireValue;
  final String _zhLabel;
  final String _enLabel;

  String get label => AppStrings.current.t(_zhLabel, _enLabel);

  bool get isFinal =>
      this == TransferState.completed ||
      this == TransferState.failed ||
      this == TransferState.reversed;

  bool get isActive => !isFinal;

  String get description {
    final strings = AppStrings.current;
    switch (this) {
      case TransferState.pending:
        return strings.t('转账已受理，正在排队处理', 'Transfer accepted and queued');
      case TransferState.inReview:
        return strings.t('风控要求人工审核，审核通过后自动入账',
            'Risk review required; funds will be credited after approval');
      case TransferState.fundsHeld:
        return strings.t('资金已冻结，等待转入收款钱包', 'Funds held, awaiting payout');
      case TransferState.completed:
        return strings.t('资金已到达收款钱包', 'Funds delivered to recipient');
      case TransferState.compensating:
        return strings.t(
            '转账处理异常，正在自动退回资金', 'Transfer issue; refunding automatically');
      case TransferState.failed:
        return strings.t('转账失败，资金未转出', 'Transfer failed; funds not sent');
      case TransferState.reversed:
        return strings.t('转账已被拒绝或撤销，资金已退回付款钱包',
            'Transfer rejected or reversed; funds returned to payer');
      case TransferState.unknown:
        return strings.t('暂时无法识别当前状态', 'Status unavailable');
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
