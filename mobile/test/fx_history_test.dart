import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:payments_mobile/core/money.dart';
import 'package:payments_mobile/core/storage/key_value_store.dart';
import 'package:payments_mobile/features/fx/demo_fx_history.dart';
import 'package:payments_mobile/features/fx/fx_history_list.dart';
import 'package:payments_mobile/features/fx/fx_history_tracker.dart';
import 'package:payments_mobile/features/fx/models.dart';

Widget _wrap(Widget child) => MaterialApp(
      home: Scaffold(
        body: SingleChildScrollView(child: child),
      ),
    );

void main() {
  test('FxHistoryTracker seeds demo records and persists new conversions',
      () async {
    final store = MemoryKeyValueStore();
    final tracker = FxHistoryTracker(store);
    final initial = await tracker.historyFor('user-1');
    expect(initial, hasLength(demoFxHistory.length));
    expect(initial.first.id, demoFxHistory.first.id);

    final record = FxConversion(
      id: 'fx-tx-new',
      sell: const Money(amountMinor: 10000, currency: 'USD'),
      buy: const Money(amountMinor: 9215, currency: 'EUR'),
      fee: const Money(amountMinor: 100, currency: 'USD'),
      rate: '0.9215',
      status: FxConversionStatus.completed,
      createdAt: DateTime.utc(2026, 12, 20, 8),
    );
    await tracker.add('user-1', record);

    final updated = await tracker.historyFor('user-1');
    expect(updated.first.id, 'fx-tx-new');
    expect(updated, hasLength(demoFxHistory.length + 1));

    final restored = await FxHistoryTracker(store).historyFor('user-1');
    expect(restored.first.id, 'fx-tx-new');
    expect(restored, hasLength(demoFxHistory.length + 1));
  });

  test('FxHistoryTracker caches server history instead of the demo seed',
      () async {
    final store = MemoryKeyValueStore();
    final tracker = FxHistoryTracker(store);
    final serverRecord = FxConversion(
      id: 'fx-tx-server',
      sell: const Money(amountMinor: 8000, currency: 'USD'),
      buy: const Money(amountMinor: 7372, currency: 'EUR'),
      fee: const Money(amountMinor: 40, currency: 'USD'),
      rate: '0.9215',
      status: FxConversionStatus.completed,
      createdAt: DateTime.utc(2026, 12, 20, 8),
    );

    await tracker.cache('user-1', [serverRecord]);

    final cached = await tracker.historyFor('user-1');
    expect(cached, hasLength(1));
    expect(cached.first.id, 'fx-tx-server');
    final restored = await FxHistoryTracker(store).historyFor('user-1');
    expect(restored, hasLength(1));
    expect(restored.first.id, 'fx-tx-server');

    await tracker.add(
      'user-1',
      FxConversion(
        id: 'fx-tx-local',
        sell: const Money(amountMinor: 10000, currency: 'USD'),
        buy: const Money(amountMinor: 9215, currency: 'EUR'),
        fee: const Money(amountMinor: 50, currency: 'USD'),
        rate: '0.9215',
        status: FxConversionStatus.completed,
        createdAt: DateTime.utc(2026, 12, 20, 9),
      ),
    );
    final merged = await tracker.historyFor('user-1');
    expect(merged.map((record) => record.id), ['fx-tx-local', 'fx-tx-server']);
    expect(await tracker.historyFor('user-2'), demoFxHistory);
  });

  testWidgets('FxHistoryList shows loading state', (tester) async {
    await tester.pumpWidget(_wrap(FxHistoryList(
      records: const [],
      loading: true,
      error: '',
      onRetry: () {},
    )));
    expect(find.text('兑换历史'), findsOneWidget);
    expect(find.byType(CircularProgressIndicator), findsWidgets);
  });

  testWidgets('FxHistoryList shows empty state', (tester) async {
    await tester.pumpWidget(_wrap(FxHistoryList(
      records: const [],
      loading: false,
      error: '',
      onRetry: () {},
    )));
    expect(find.text('还没有兑换记录'), findsOneWidget);
  });

  testWidgets('FxHistoryList shows error state and retries', (tester) async {
    var retried = false;
    await tester.pumpWidget(_wrap(FxHistoryList(
      records: const [],
      loading: false,
      error: '兑换历史加载失败，请稍后重试',
      onRetry: () => retried = true,
    )));
    expect(find.text('兑换历史加载失败，请稍后重试'), findsOneWidget);
    await tester.tap(find.byKey(const Key('fx-history-retry')));
    expect(retried, isTrue);
  });

  testWidgets('FxHistoryList renders conversion details', (tester) async {
    await tester.pumpWidget(_wrap(FxHistoryList(
      records: demoFxHistory,
      loading: false,
      error: '',
      onRetry: () {},
    )));
    expect(
      find.byKey(Key('fx-history-${demoFxHistory.first.id}')),
      findsOneWidget,
    );
    expect(find.text(r'$100.00 USD → €92.15 EUR'), findsOneWidget);
    expect(find.text('汇率 1 USD = 0.9215 EUR'), findsOneWidget);
    expect(find.text(r'手续费 $1.00 USD'), findsOneWidget);
    expect(find.text('已完成'), findsWidgets);
    expect(find.textContaining('交易号 fx-tx-…-001'), findsOneWidget);
  });
}
