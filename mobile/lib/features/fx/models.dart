import '../../core/json_helpers.dart';
import '../../core/localization/app_strings.dart';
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

enum FxConversionStatus {
  pending('pending', '处理中', 'Pending'),
  completed('completed', '已完成', 'Completed'),
  failed('failed', '失败', 'Failed'),
  unknown('unknown', '未知状态', 'Unknown');

  const FxConversionStatus(this.wireValue, this._zhLabel, this._enLabel);

  final String wireValue;
  final String _zhLabel;
  final String _enLabel;

  String get label => AppStrings.current.t(_zhLabel, _enLabel);

  static FxConversionStatus parse(Object? value) {
    if (value is! String) return FxConversionStatus.unknown;
    for (final status in FxConversionStatus.values) {
      if (status.wireValue == value) return status;
    }
    return FxConversionStatus.unknown;
  }
}

class FxConversion {
  const FxConversion({
    required this.id,
    required this.sell,
    required this.buy,
    required this.fee,
    required this.rate,
    required this.status,
    required this.createdAt,
  });

  final String id;
  final Money sell;
  final Money buy;
  final Money fee;
  final String rate;
  final FxConversionStatus status;
  final DateTime createdAt;

  factory FxConversion.fromJson(Map<String, dynamic> json) => FxConversion(
        id: requireString(json, 'id'),
        sell: Money.fromJson(json['sell']),
        buy: Money.fromJson(json['buy']),
        fee: Money.fromJson(json['fee']),
        rate: requireString(json, 'rate'),
        status: FxConversionStatus.parse(json['status']),
        createdAt: requireTimestamp(json, 'created_at'),
      );

  Map<String, dynamic> toJson() => {
        'id': id,
        'sell': sell.toJson(),
        'buy': buy.toJson(),
        'fee': fee.toJson(),
        'rate': rate,
        'status': status.wireValue,
        'created_at': createdAt.toUtc().toIso8601String(),
      };
}

class FxConversionPage {
  const FxConversionPage({
    required this.conversions,
    required this.nextCursor,
  });

  final List<FxConversion> conversions;
  final String nextCursor;

  factory FxConversionPage.fromJson(Map<String, dynamic> json) {
    final raw = json['conversions'];
    if (raw is! List) {
      throw const FormatException('conversions must be a list');
    }
    return FxConversionPage(
      conversions: [
        for (final item in raw)
          FxConversion.fromJson(requireObject(item, 'conversion')),
      ],
      nextCursor: optionalString(json, 'next_cursor'),
    );
  }
}
