import 'json_helpers.dart';
import 'localization/app_strings.dart';

const Map<String, int> _minorExponents = {
  'USD': 2,
  'EUR': 2,
  'GBP': 2,
  'JPY': 0,
  'KWD': 3,
};

const List<String> supportedCurrencies = ['USD', 'EUR', 'GBP', 'JPY'];
const List<String> fxCurrencies = ['USD', 'EUR', 'GBP', 'JPY'];
const int maxAmountMinor = 100000000;

int minorExponentFor(String currency) {
  final exponent = _minorExponents[currency];
  if (exponent == null) {
    throw FormatException(AppStrings.current
        .t('不支持的币种：$currency', 'Unsupported currency: $currency'));
  }
  return exponent;
}

class Money {
  const Money({required this.amountMinor, required this.currency});

  final int amountMinor;
  final String currency;

  factory Money.fromJson(Object? json) {
    final object = requireObject(json, 'money');
    return Money(
      amountMinor: requireInt(object, 'amount'),
      currency: requireString(object, 'currency'),
    );
  }

  Map<String, dynamic> toJson() =>
      {'amount': amountMinor, 'currency': currency};

  @override
  bool operator ==(Object other) =>
      other is Money &&
      other.amountMinor == amountMinor &&
      other.currency == currency;

  @override
  int get hashCode => Object.hash(amountMinor, currency);

  @override
  String toString() => 'Money($amountMinor, $currency)';
}

String _groupThousands(String digits) {
  final buffer = StringBuffer();
  for (var index = 0; index < digits.length; index++) {
    if (index > 0 && (digits.length - index) % 3 == 0) {
      buffer.write(',');
    }
    buffer.write(digits[index]);
  }
  return buffer.toString();
}

String _currencyPrefix(String currency) {
  switch (currency) {
    case 'USD':
      return r'$';
    case 'EUR':
      return '€';
    case 'GBP':
      return '£';
    case 'JPY':
      return '¥';
    case 'KWD':
      return 'KD ';
    default:
      return '$currency ';
  }
}

String formatMoney(Money money, {bool showCurrencyCode = false}) {
  final exponent = _minorExponents[money.currency] ?? 2;
  final negative = money.amountMinor < 0;
  final digits = money.amountMinor.abs().toString().padLeft(exponent + 1, '0');
  final whole = _groupThousands(digits.substring(0, digits.length - exponent));
  final fraction =
      exponent == 0 ? '' : '.${digits.substring(digits.length - exponent)}';
  final body = '${_currencyPrefix(money.currency)}$whole$fraction';
  final signed = negative ? '-$body' : body;
  return showCurrencyCode ? '$signed ${money.currency}' : signed;
}

String formatSignedMoney(Money money, {required bool incoming}) {
  final absolute =
      Money(amountMinor: money.amountMinor.abs(), currency: money.currency);
  return '${incoming ? '+' : '-'}${formatMoney(absolute)}';
}

Money parseMoneyInput(String raw, String currency) {
  final exponent = minorExponentFor(currency);
  final text = raw.trim().replaceAll(',', '').replaceAll('，', '');
  if (text.isEmpty) {
    throw FormatException(AppStrings.current.t('请输入金额', 'Enter an amount'));
  }
  final parts = text.split('.');
  if (parts.length > 2) {
    throw FormatException(
        AppStrings.current.t('金额格式不正确', 'Invalid amount format'));
  }
  final whole = parts[0].isEmpty ? '0' : parts[0];
  final fraction = parts.length == 2 ? parts[1] : '';
  if (!RegExp(r'^\d+$').hasMatch(whole)) {
    throw FormatException(
        AppStrings.current.t('金额格式不正确', 'Invalid amount format'));
  }
  if (fraction.isNotEmpty && !RegExp(r'^\d+$').hasMatch(fraction)) {
    throw FormatException(
        AppStrings.current.t('金额格式不正确', 'Invalid amount format'));
  }
  if (fraction.length > exponent) {
    throw FormatException(exponent == 0
        ? AppStrings.current.t('该币种不支持小数', 'This currency has no decimals')
        : AppStrings.current
            .t('最多 $exponent 位小数', 'Up to $exponent decimal places'));
  }
  if (whole.length > 12) {
    throw FormatException(AppStrings.current.t('金额过大', 'Amount is too large'));
  }
  final padded = fraction.padRight(exponent, '0');
  final minor = int.parse('$whole$padded');
  return Money(amountMinor: minor, currency: currency);
}

String? validateAmountText(String? raw, String currency) {
  if (raw == null || raw.trim().isEmpty) {
    return AppStrings.current.t('请输入金额', 'Enter an amount');
  }
  try {
    final money = parseMoneyInput(raw, currency);
    if (money.amountMinor <= 0) {
      return AppStrings.current.t('金额必须大于 0', 'Amount must be greater than 0');
    }
    if (money.amountMinor > maxAmountMinor) {
      return AppStrings.current.t('单笔金额超过上限', 'Amount exceeds the limit');
    }
    return null;
  } on FormatException catch (error) {
    return error.message.toString();
  }
}
