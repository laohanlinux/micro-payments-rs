import '../../core/json_helpers.dart';
import '../../core/money.dart';

class FxQuote {
  const FxQuote({
    required this.id,
    required this.sell,
    required this.buy,
    required this.fee,
    required this.rate,
    required this.expiresAt,
    required this.transactionId,
  });

  final String id;
  final Money sell;
  final Money buy;
  final Money fee;
  final String rate;
  final DateTime expiresAt;
  final String? transactionId;

  factory FxQuote.fromJson(Map<String, dynamic> json) => FxQuote(
        id: requireString(json, 'id'),
        sell: Money.fromJson(json['sell']),
        buy: Money.fromJson(json['buy']),
        fee: Money.fromJson(json['fee']),
        rate: requireString(json, 'rate'),
        expiresAt: requireTimestamp(json, 'expires_at'),
        transactionId: optionalNullableString(json, 'transaction_id'),
      );

  bool get isConverted => transactionId != null && transactionId!.isNotEmpty;

  bool isExpiredAt(DateTime now) => !now.toUtc().isBefore(expiresAt.toUtc());

  Duration remainingAt(DateTime now) =>
      expiresAt.toUtc().difference(now.toUtc());
}
