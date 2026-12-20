import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:payments_mobile/core/api/token_store.dart';
import 'package:payments_mobile/core/localization/locale_controller.dart';
import 'package:payments_mobile/core/storage/key_value_store.dart';
import 'package:payments_mobile/features/home_shell.dart';
import 'package:payments_mobile/features/transfer/transfer_tracker.dart';
import 'package:payments_mobile/features/wallet/models.dart';
import 'package:payments_mobile/features/wallet/wallet_registry.dart';

import 'support/fake_gateway.dart';
import 'support/test_harness.dart';

Future<void> _signIn(TestHarness harness) async {
  await TokenStore(harness.store).save(
    AuthTokens(
      accessToken: FakeGateway.accessToken,
      refreshToken: FakeGateway.refreshToken,
      expiresIn: 3600,
      issuedAt: DateTime.now().toUtc(),
    ),
  );
}

Future<void> _seedWallet(
  TestHarness harness,
  String id,
  String currency,
  int balance,
) async {
  harness.gateway.wallets[id] = {
    'id': id,
    'owner_id': FakeGateway.userId,
    'currency': currency,
    'created_at': '2026-12-01T00:00:00Z',
  };
  harness.gateway.balances[id] = balance;
  harness.gateway.entries[id] = [];
  await WalletRegistry(harness.store).add(
    FakeGateway.userId,
    Wallet(
      id: id,
      ownerId: FakeGateway.userId,
      currency: currency,
      createdAt: DateTime.utc(2026, 12, 1),
    ),
  );
}

Future<void> _enterAmount(
  WidgetTester tester,
  Key fieldKey,
  String text,
) async {
  final field = find.descendant(
    of: find.byKey(fieldKey),
    matching: find.byType(TextFormField),
  );
  await tester.enterText(field, text);
}

void main() {
  test('LocaleController follows the system locale and persists a choice',
      () async {
    final store = MemoryKeyValueStore();
    final controller = LocaleController(store);

    expect(controller.resolve(const Locale('zh', 'CN')), const Locale('zh'));
    expect(controller.resolve(const Locale('en', 'US')), const Locale('en'));
    expect(controller.resolve(const Locale('fr', 'FR')), const Locale('en'));

    await controller.setPreference(AppLanguage.en);
    expect(await store.read('app.language.v1'), 'en');

    final reloaded = LocaleController(store);
    await reloaded.load();
    expect(reloaded.preference, AppLanguage.en);
    expect(reloaded.resolve(const Locale('zh', 'CN')), const Locale('en'));

    await reloaded.setPreference(AppLanguage.system);
    expect(await store.read('app.language.v1'), 'system');
    expect(reloaded.resolve(const Locale('zh', 'CN')), const Locale('zh'));
  });

  testWidgets(
      'language picker switches immediately and persists across restarts',
      (tester) async {
    final harness = TestHarness();
    await _signIn(harness);
    await tester.pumpWidget(harness.app);
    await tester.pumpAndSettle();

    expect(find.byType(HomeShell), findsOneWidget);
    expect(find.text('还没有钱包'), findsOneWidget);

    await tester.tap(find.text('我的'));
    await tester.pumpAndSettle();
    expect(find.text('语言'), findsOneWidget);
    await tester.tap(find.byKey(const Key('language-en')));
    await tester.pumpAndSettle();

    expect(find.text('Language'), findsOneWidget);
    expect(find.text('Profile'), findsWidgets);
    expect(find.text('我的'), findsNothing);
    expect(await harness.store.read('app.language.v1'), 'en');
    await tester.scrollUntilVisible(
      find.text('Sign out'),
      200,
      scrollable: find.byType(Scrollable).first,
    );
    expect(find.text('Sign out'), findsOneWidget);

    await tester.tap(find.text('Wallets'));
    await tester.pumpAndSettle();
    expect(find.text('No wallets yet'), findsOneWidget);
    expect(find.text('Open wallet'), findsOneWidget);
    expect(find.text('还没有钱包'), findsNothing);

    await tester.tap(find.text('Open wallet'));
    await tester.pumpAndSettle();
    for (final currency in ['USD', 'EUR', 'GBP', 'JPY']) {
      expect(find.byKey(Key('currency-$currency')), findsOneWidget);
    }
    expect(find.byKey(const Key('currency-KWD')), findsNothing);
    expect(find.text('Choose a currency. One wallet per currency.'),
        findsOneWidget);
    expect(find.text('Open USD wallet'), findsOneWidget);
    await tester.tap(find.byTooltip('Close'));
    await tester.pumpAndSettle();

    final restored = TestHarness(store: harness.store);
    await tester.pumpWidget(restored.app);
    await tester.pumpAndSettle();
    expect(find.byType(HomeShell), findsOneWidget);
    expect(find.text('Wallets'), findsWidgets);
    expect(find.text('No wallets yet'), findsOneWidget);
    expect(find.text('还没有钱包'), findsNothing);
  });

  testWidgets('system preference follows platform locale changes at runtime',
      (tester) async {
    final original = tester.platformDispatcher.locale;
    addTearDown(() {
      tester.platformDispatcher.localeTestValue = original;
    });
    tester.platformDispatcher.localeTestValue = const Locale('zh');

    final harness = TestHarness();
    await tester.pumpWidget(harness.app);
    await tester.pumpAndSettle();
    expect(find.text('欢迎回来'), findsOneWidget);

    tester.platformDispatcher.localeTestValue = const Locale('en');
    await tester.pumpAndSettle();
    expect(find.text('Welcome back'), findsOneWidget);
    expect(find.text('欢迎回来'), findsNothing);
  });

  testWidgets('English UI fits a small screen with large text', (tester) async {
    tester.view.physicalSize = const Size(320, 568);
    tester.view.devicePixelRatio = 1.0;
    tester.platformDispatcher.textScaleFactorTestValue = 1.5;
    addTearDown(() {
      tester.view.resetPhysicalSize();
      tester.view.resetDevicePixelRatio();
      tester.platformDispatcher.clearTextScaleFactorTestValue();
    });

    final harness = TestHarness();
    await harness.services.localeController.setPreference(AppLanguage.en);
    await tester.pumpWidget(harness.app);
    await tester.pumpAndSettle();
    expect(find.text('Welcome back'), findsOneWidget);
    expect(tester.takeException(), isNull, reason: 'English login');

    await tester.ensureVisible(find.byKey(const Key('go-register')));
    await tester.pumpAndSettle();
    await tester.tap(find.byKey(const Key('go-register')));
    await tester.pumpAndSettle();
    expect(find.text('Create account'), findsOneWidget);
    expect(tester.takeException(), isNull, reason: 'English register');
    await tapBackButton(tester);
    await tester.pumpAndSettle();

    await _signIn(harness);
    final signedIn = TestHarness(store: harness.store);
    await tester.pumpWidget(signedIn.app);
    await tester.pumpAndSettle();
    expect(find.byType(HomeShell), findsOneWidget);
    expect(find.text('No wallets yet'), findsOneWidget);
    expect(tester.takeException(), isNull, reason: 'English wallets');

    await tester.tap(find.text('Transfer'));
    await tester.pumpAndSettle();
    await tester.scrollUntilVisible(
      find.text('No transfers yet'),
      200,
      scrollable: find.byType(Scrollable).first,
    );
    expect(find.text('No transfers yet'), findsOneWidget);
    expect(tester.takeException(), isNull, reason: 'English transfers');

    await tester.tap(find.text('Exchange'));
    await tester.pumpAndSettle();
    expect(tester.takeException(), isNull, reason: 'English exchange');

    await tester.tap(find.text('Profile'));
    await tester.pumpAndSettle();
    await tester.scrollUntilVisible(
      find.text('Language'),
      200,
      scrollable: find.byType(Scrollable).first,
    );
    expect(find.text('Language'), findsOneWidget);
    expect(tester.takeException(), isNull, reason: 'English profile');
  });

  testWidgets('English detail pages fit a small screen with large text',
      (tester) async {
    tester.view.physicalSize = const Size(320, 568);
    tester.view.devicePixelRatio = 1.0;
    tester.platformDispatcher.textScaleFactorTestValue = 1.5;
    addTearDown(() {
      tester.view.resetPhysicalSize();
      tester.view.resetDevicePixelRatio();
      tester.platformDispatcher.clearTextScaleFactorTestValue();
    });

    final harness = TestHarness();
    await harness.services.localeController.setPreference(AppLanguage.en);
    await _seedWallet(harness, 'w-usd', 'USD', 100000);
    await _seedWallet(harness, 'w-eur', 'EUR', 5000);
    harness.gateway.entries['w-usd'] = [
      {
        'id': 1,
        'transaction_id': 'tx-deposit-1',
        'direction': 'credit',
        'amount': {'amount': 10000, 'currency': 'USD'},
        'created_at': '2026-12-19T10:00:00Z',
      },
    ];
    harness.gateway.transfers['t-1'] = {
      'id': 't-1',
      'from': 'w-usd',
      'to': FakeGateway.targetWalletId,
      'amount': 500,
      'currency': 'USD',
      'state': 'completed',
      'failure_reason': 'large_amount_requires_manual_review',
      'created_at': '2026-12-19T10:00:00Z',
      'updated_at': '2026-12-19T10:01:00Z',
    };
    await TransferTracker(harness.store).add(FakeGateway.userId, 't-1');
    await _signIn(harness);
    await tester.pumpWidget(harness.app);
    await tester.pumpAndSettle();
    expect(find.textContaining('Hello,'), findsOneWidget);
    expect(tester.takeException(), isNull, reason: 'English wallet list');

    await tester.scrollUntilVisible(
      find.byKey(const Key('wallet-balance-w-usd')),
      200,
      scrollable: find.byType(Scrollable).first,
    );
    await tester.ensureVisible(find.byKey(const Key('wallet-balance-w-usd')));
    await tester.pumpAndSettle();
    await tester.tap(find.byKey(const Key('wallet-balance-w-usd')));
    await tester.pumpAndSettle();
    expect(find.text('Available balance'), findsOneWidget);
    await tester.scrollUntilVisible(
      find.text('Recent entries'),
      200,
      scrollable: find.byType(Scrollable).first,
    );
    expect(find.text('Recent entries'), findsOneWidget);
    expect(tester.takeException(), isNull, reason: 'English wallet detail');

    await tester.ensureVisible(find.text('Deposit').first);
    await tester.pumpAndSettle();
    await tester.tap(find.text('Deposit').first);
    await tester.pumpAndSettle();
    expect(find.text('Deposit amount'), findsOneWidget);
    expect(tester.takeException(), isNull, reason: 'English deposit sheet');
    await tester.tap(find.byTooltip('Close'));
    await tester.pumpAndSettle();

    await tester.ensureVisible(find.text('Statement'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Statement'));
    await tester.pumpAndSettle();
    expect(find.text('Export statement'), findsOneWidget);
    expect(find.text('Last 30 days'), findsOneWidget);
    expect(tester.takeException(), isNull, reason: 'English statement sheet');
    await tester.tap(find.byTooltip('Close'));
    await tester.pumpAndSettle();

    await tapBackButton(tester);
    await tester.pumpAndSettle();
    await tester.tap(find.text('Transfer'));
    await tester.pumpAndSettle();
    await tester.scrollUntilVisible(
      find.text(r'$5.00'),
      200,
      scrollable: find.byType(Scrollable).first,
    );
    await tester.ensureVisible(find.text(r'$5.00'));
    await tester.pumpAndSettle();
    await tester.tap(find.text(r'$5.00'));
    await tester.pumpAndSettle();
    expect(find.text('Transfer details'), findsOneWidget);
    expect(find.text('Failure reason'), findsOneWidget);
    expect(tester.takeException(), isNull, reason: 'English transfer detail');
    await tapBackButton(tester);
    await tester.pumpAndSettle();

    await tester.tap(find.text('Exchange'));
    await tester.pumpAndSettle();
    await tester.scrollUntilVisible(
      find.byKey(const Key('fx-amount')),
      200,
      scrollable: find.byType(Scrollable).first,
    );
    await _enterAmount(tester, const Key('fx-amount'), '100');
    await tester.ensureVisible(find.byKey(const Key('fx-quote-submit')));
    await tester.pumpAndSettle();
    await tester.tap(find.byKey(const Key('fx-quote-submit')));
    await tester.pumpAndSettle();
    expect(find.text('Quote details'), findsOneWidget);
    expect(tester.takeException(), isNull, reason: 'English quote card');
    await tester.scrollUntilVisible(
      find.byKey(const Key('fx-convert-submit')),
      200,
      scrollable: find.byType(Scrollable).first,
    );
    await tester.ensureVisible(find.byKey(const Key('fx-convert-submit')));
    await tester.pumpAndSettle();
    await tester.tap(find.byKey(const Key('fx-convert-submit')));
    await tester.pumpAndSettle();
    expect(tester.takeException(), isNull, reason: 'English exchange result');
    await tester.scrollUntilVisible(
      find.text('Exchange history'),
      200,
      scrollable: find.byType(Scrollable).first,
    );
    expect(tester.takeException(), isNull, reason: 'English exchange history');

    await tester.tap(find.text('Profile'));
    await tester.pumpAndSettle();
    await tester.scrollUntilVisible(
      find.text('Language'),
      200,
      scrollable: find.byType(Scrollable).first,
    );
    expect(tester.takeException(), isNull, reason: 'English profile');
  });
}
