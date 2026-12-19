import 'package:flutter_test/flutter_test.dart';
import 'package:payments_mobile/core/api/token_store.dart';
import 'package:payments_mobile/core/money.dart';
import 'package:payments_mobile/features/fx/models.dart';
import 'package:payments_mobile/features/transfer/models.dart';
import 'package:payments_mobile/features/wallet/models.dart';

void main() {
  test('Wallet parses and round-trips the API shape', () {
    final wallet = Wallet.fromJson(const {
      'id': 'wallet-1',
      'owner_id': 'user-1',
      'currency': 'USD',
      'created_at': '2026-12-19T10:00:00Z',
    });
    expect(wallet.id, 'wallet-1');
    expect(wallet.ownerId, 'user-1');
    expect(wallet.currency, 'USD');
    expect(wallet.createdAt.isUtc, isTrue);
    final restored = Wallet.fromJson(wallet.toJson());
    expect(restored.id, wallet.id);
    expect(restored.createdAt, wallet.createdAt);
  });

  test('WalletEntry exposes credit semantics', () {
    final entry = WalletEntry.fromJson(const {
      'id': 7,
      'transaction_id': 'tx-1',
      'direction': 'credit',
      'amount': {'amount': 1250, 'currency': 'USD'},
      'created_at': '2026-12-19T10:00:00Z',
    });
    expect(entry.id, 7);
    expect(entry.isCredit, isTrue);
    expect(entry.amount, const Money(amountMinor: 1250, currency: 'USD'));
  });

  test('Transfer state map covers all server states', () {
    const wireStates = {
      'pending': TransferState.pending,
      'in_review': TransferState.inReview,
      'funds_held': TransferState.fundsHeld,
      'completed': TransferState.completed,
      'compensating': TransferState.compensating,
      'failed': TransferState.failed,
      'reversed': TransferState.reversed,
    };
    for (final entry in wireStates.entries) {
      expect(TransferState.parse(entry.key), entry.value);
      expect(entry.value.wireValue, entry.key);
    }
    expect(TransferState.parse('something_new'), TransferState.unknown);
    expect(TransferState.pending.isFinal, isFalse);
    expect(TransferState.inReview.isFinal, isFalse);
    expect(TransferState.completed.isFinal, isTrue);
    expect(TransferState.failed.isFinal, isTrue);
    expect(TransferState.reversed.isFinal, isTrue);
  });

  test('Transfer parses failure reason and amount', () {
    final transfer = Transfer.fromJson(const {
      'id': 'transfer-1',
      'from': 'wallet-1',
      'to': 'wallet-2',
      'amount': 2500,
      'currency': 'USD',
      'state': 'in_review',
      'failure_reason': 'large_amount',
      'created_at': '2026-12-19T10:00:00Z',
      'updated_at': '2026-12-19T10:01:00Z',
    });
    expect(transfer.state, TransferState.inReview);
    expect(transfer.failureReason, 'large_amount');
    expect(transfer.money, const Money(amountMinor: 2500, currency: 'USD'));
  });

  test('FxQuote parses converted and expiry semantics', () {
    final quote = FxQuote.fromJson({
      'id': 'quote-1',
      'sell': {'amount': 10000, 'currency': 'USD'},
      'buy': {'amount': 9215, 'currency': 'EUR'},
      'fee': {'amount': 100, 'currency': 'USD'},
      'rate': '0.9215',
      'expires_at': '2026-12-19T10:00:30Z',
      'transaction_id': 'fx-tx-1',
    });
    expect(quote.sell.currency, 'USD');
    expect(quote.buy, const Money(amountMinor: 9215, currency: 'EUR'));
    expect(quote.isConverted, isTrue);
    expect(quote.isExpiredAt(DateTime.utc(2026, 12, 19, 10, 0, 29)), isFalse);
    expect(quote.isExpiredAt(DateTime.utc(2026, 12, 19, 10, 0, 30)), isTrue);
  });

  test('AuthTokens tracks expiry and strips unknown fields when stored', () {
    final issuedAt = DateTime.utc(2026, 12, 19, 10);
    final tokens = AuthTokens(
      accessToken: 'access',
      refreshToken: 'refresh',
      expiresIn: 900,
      issuedAt: issuedAt,
    );
    final restored = AuthTokens.fromStoredJson(tokens.toStoredJson());
    expect(restored.accessToken, 'access');
    expect(restored.refreshToken, 'refresh');
    expect(restored.expiresAt, issuedAt.add(const Duration(seconds: 900)));
  });

  test('FxConversion round-trips JSON and tolerates unknown status', () {
    final conversion = FxConversion.fromJson(const {
      'id': 'fx-tx-1',
      'sell': {'amount': 10000, 'currency': 'USD'},
      'buy': {'amount': 9215, 'currency': 'EUR'},
      'fee': {'amount': 100, 'currency': 'USD'},
      'rate': '0.9215',
      'status': 'completed',
      'created_at': '2026-12-19T10:00:00Z',
    });
    expect(conversion.status, FxConversionStatus.completed);
    expect(conversion.sell, const Money(amountMinor: 10000, currency: 'USD'));
    expect(conversion.buy, const Money(amountMinor: 9215, currency: 'EUR'));
    expect(conversion.createdAt, DateTime.utc(2026, 12, 19, 10));
    final restored = FxConversion.fromJson(conversion.toJson());
    expect(restored.id, 'fx-tx-1');
    expect(restored.status, FxConversionStatus.completed);
    expect(
        FxConversionStatus.parse('something_new'), FxConversionStatus.unknown);
  });

  test('FxConversionPage parses conversions and next cursor', () {
    final page = FxConversionPage.fromJson(const {
      'conversions': [
        {
          'id': 'fx-tx-1',
          'sell': {'amount': 10000, 'currency': 'USD'},
          'buy': {'amount': 9215, 'currency': 'EUR'},
          'fee': {'amount': 50, 'currency': 'USD'},
          'rate': '0.9215',
          'status': 'completed',
          'created_at': '2026-12-19T10:00:00Z',
        },
      ],
      'next_cursor': 'cursor-2',
    });
    expect(page.conversions, hasLength(1));
    expect(page.conversions.first.id, 'fx-tx-1');
    expect(page.conversions.first.status, FxConversionStatus.completed);
    expect(page.nextCursor, 'cursor-2');

    final empty = FxConversionPage.fromJson(const {'conversions': []});
    expect(empty.conversions, isEmpty);
    expect(empty.nextCursor, '');
    expect(
      () => FxConversionPage.fromJson(const {'conversions': 'nope'}),
      throwsFormatException,
    );
  });
}
