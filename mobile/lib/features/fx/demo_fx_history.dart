import '../../core/money.dart';
import 'models.dart';

/// Sample conversions shown on the FX page until the first sync with
/// `GET /v1/fx/conversions` succeeds, by `FxHistoryTracker`.
///
/// Once the gateway answers, the page shows the server's history; this seed
/// only remains as the offline fallback for a device that never synced.
final List<FxConversion> demoFxHistory = [
  FxConversion(
    id: 'fx-tx-demo-001',
    sell: const Money(amountMinor: 10000, currency: 'USD'),
    buy: const Money(amountMinor: 9215, currency: 'EUR'),
    fee: const Money(amountMinor: 100, currency: 'USD'),
    rate: '0.9215',
    status: FxConversionStatus.completed,
    createdAt: DateTime.utc(2026, 12, 19, 16, 42),
  ),
  FxConversion(
    id: 'fx-tx-demo-002',
    sell: const Money(amountMinor: 5000, currency: 'EUR'),
    buy: const Money(amountMinor: 4230, currency: 'GBP'),
    fee: const Money(amountMinor: 50, currency: 'EUR'),
    rate: '0.8460',
    status: FxConversionStatus.completed,
    createdAt: DateTime.utc(2026, 12, 18, 9, 15),
  ),
  FxConversion(
    id: 'fx-tx-demo-003',
    sell: const Money(amountMinor: 20000, currency: 'USD'),
    buy: const Money(amountMinor: 30000, currency: 'JPY'),
    fee: const Money(amountMinor: 200, currency: 'USD'),
    rate: '150.0000',
    status: FxConversionStatus.completed,
    createdAt: DateTime.utc(2026, 12, 16, 14, 5),
  ),
];
