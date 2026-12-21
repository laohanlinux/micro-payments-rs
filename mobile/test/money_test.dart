import 'dart:convert';
import 'dart:io';

import 'package:flutter_test/flutter_test.dart';
import 'package:payments_mobile/core/currency_contract.g.dart';
import 'package:payments_mobile/core/money.dart';

void main() {
  group('Money formatting', () {
    test('formats two-decimal currencies with grouping', () {
      expect(formatMoney(const Money(amountMinor: 1050, currency: 'USD')),
          r'$10.50');
      expect(formatMoney(const Money(amountMinor: -5, currency: 'USD')),
          r'-$0.05');
      expect(formatMoney(const Money(amountMinor: 123456789, currency: 'EUR')),
          '€1,234,567.89');
      expect(
        formatMoney(const Money(amountMinor: 100, currency: 'GBP'),
            showCurrencyCode: true),
        '£1.00 GBP',
      );
    });

    test('formats zero-decimal and three-decimal currencies', () {
      expect(formatMoney(const Money(amountMinor: 1500, currency: 'JPY')),
          '¥1,500');
      expect(formatMoney(const Money(amountMinor: 1234567, currency: 'KWD')),
          'KD 1,234.567');
    });

    test('formats signed ledger entries', () {
      expect(
        formatSignedMoney(const Money(amountMinor: 500, currency: 'USD'),
            incoming: true),
        r'+$5.00',
      );
      expect(
        formatSignedMoney(const Money(amountMinor: 500, currency: 'USD'),
            incoming: false),
        r'-$5.00',
      );
    });
  });

  group('Money parsing', () {
    test('parses decimal input exactly without floating point', () {
      expect(parseMoneyInput('10.5', 'USD'),
          const Money(amountMinor: 1050, currency: 'USD'));
      expect(
        parseMoneyInput(' 1,000.00 ', 'USD'),
        const Money(amountMinor: 100000, currency: 'USD'),
      );
      expect(parseMoneyInput('.5', 'EUR'),
          const Money(amountMinor: 50, currency: 'EUR'));
      expect(parseMoneyInput('1500', 'JPY'),
          const Money(amountMinor: 1500, currency: 'JPY'));
      expect(parseMoneyInput('1.234', 'KWD'),
          const Money(amountMinor: 1234, currency: 'KWD'));
    });

    test('rejects malformed and over-precise input', () {
      expect(() => parseMoneyInput('', 'USD'), throwsFormatException);
      expect(() => parseMoneyInput('abc', 'USD'), throwsFormatException);
      expect(() => parseMoneyInput('1.234', 'USD'), throwsFormatException);
      expect(() => parseMoneyInput('10.5', 'JPY'), throwsFormatException);
      expect(() => parseMoneyInput('1.2.3', 'USD'), throwsFormatException);
      expect(() => parseMoneyInput('-5', 'USD'), throwsFormatException);
    });

    test('validates positivity and server limits', () {
      expect(validateAmountText('', 'USD'), '请输入金额');
      expect(validateAmountText('0', 'USD'), '金额必须大于 0');
      expect(validateAmountText('1000000.01', 'USD'), '单笔金额超过上限');
      expect(validateAmountText('1000000.00', 'USD'), isNull);
      expect(validateAmountText('10.50', 'USD'), isNull);
    });
  });

  group('Money JSON', () {
    test('round-trips the API shape', () {
      final money = Money.fromJson(const {'amount': 1050, 'currency': 'USD'});
      expect(money, const Money(amountMinor: 1050, currency: 'USD'));
      expect(money.toJson(), const {'amount': 1050, 'currency': 'USD'});
    });

    test('rejects malformed shapes at the boundary', () {
      expect(
        () => Money.fromJson(const {'amount': '1050', 'currency': 'USD'}),
        throwsFormatException,
      );
      expect(() => Money.fromJson(null), throwsFormatException);
    });
  });

  group('Currency contract', () {
    test('generated constants match contracts/currencies.json', () {
      final decoded = jsonDecode(_contractFile().readAsStringSync());
      final expected = (decoded as Map<String, dynamic>).map(
        (key, value) => MapEntry(key, value as int),
      );
      expect(currencyMinorExponents, expected);
    });

    test('rejects currencies outside the contract', () {
      expect(() => minorExponentFor('CAD'), throwsFormatException);
      expect(
        () => formatMoney(const Money(amountMinor: 100, currency: 'CAD')),
        throwsFormatException,
      );
      expect(
        () => parseMoneyInput('10.00', 'CAD'),
        throwsFormatException,
      );
    });
  });
}

File _contractFile() {
  var current = Directory.current.absolute;
  while (true) {
    final candidate = File('${current.path}/contracts/currencies.json');
    if (candidate.existsSync()) {
      return candidate;
    }
    if (current.parent.path == current.path) {
      throw StateError('Could not find contracts/currencies.json');
    }
    current = current.parent;
  }
}
