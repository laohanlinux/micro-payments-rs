import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:payments_mobile/core/api/token_store.dart';
import 'package:payments_mobile/core/money.dart';
import 'package:payments_mobile/features/fx/fx_history_tracker.dart';
import 'package:payments_mobile/features/fx/models.dart';
import 'package:payments_mobile/features/home_shell.dart';
import 'package:payments_mobile/features/transfer/demo_accounts.dart';

import 'support/fake_gateway.dart';
import 'support/test_harness.dart';

Future<void> _login(WidgetTester tester) async {
  await tester.enterText(
      find.byKey(const Key('login-email')), 'alice@example.com');
  await tester.enterText(
    find.byKey(const Key('login-password')),
    'correct-horse-battery',
  );
  await tester.tap(find.byKey(const Key('login-submit')));
  await tester.pumpAndSettle();
}

Future<void> _enterAmount(
    WidgetTester tester, Key fieldKey, String text) async {
  final field = find.descendant(
    of: find.byKey(fieldKey),
    matching: find.byType(TextFormField),
  );
  await tester.enterText(field, text);
}

void main() {
  testWidgets('user can open a wallet, deposit, transfer, and convert FX',
      (tester) async {
    final harness = TestHarness();
    await tester.pumpWidget(harness.app);
    await tester.pumpAndSettle();

    expect(find.text('欢迎回来'), findsOneWidget);
    await _login(tester);
    expect(find.byType(HomeShell), findsOneWidget);
    expect(find.text('还没有钱包'), findsOneWidget);

    // Open a USD wallet.
    await tester.tap(find.text('开通钱包'));
    await tester.pumpAndSettle();
    expect(find.byKey(const Key('create-wallet-submit')), findsOneWidget);
    await tester.tap(find.byKey(const Key('create-wallet-submit')));
    await tester.pumpAndSettle();
    expect(find.text(r'$0.00'), findsOneWidget);
    final walletId = harness.gateway.wallets.keys
        .firstWhere((id) => id != FakeGateway.targetWalletId);

    // Open wallet detail and deposit.
    await tester.tap(find.byKey(Key('wallet-balance-$walletId')));
    await tester.pumpAndSettle();
    expect(find.text('USD 钱包'), findsOneWidget);
    expect(find.byKey(const Key('wallet-detail-balance')), findsOneWidget);

    await tester.tap(find.text('充值'));
    await tester.pumpAndSettle();
    await _enterAmount(tester, const Key('deposit-amount'), '12.50');
    await tester.tap(find.byKey(const Key('deposit-submit')));
    await tester.pumpAndSettle();
    expect(find.text(r'$12.50'), findsWidgets);
    expect(find.text('入账'), findsOneWidget);

    // Back to the wallet list.
    await tapBackButton(tester);
    await tester.pumpAndSettle();
    expect(find.text(r'$12.50'), findsOneWidget);

    // Transfer to another wallet.
    await tester.tap(find.text('转账'));
    await tester.pumpAndSettle();
    expect(find.text('还没有转账记录'), findsOneWidget);
    expect(find.text('账号列表'), findsOneWidget);
    expect(find.text('Bob'), findsWidgets);
    await tester.tap(find.text('发起转账').first);
    await tester.pumpAndSettle();
    expect(find.text('账号列表'), findsOneWidget);
    await tester.tap(find.byKey(const Key('transfer-account-selector')));
    await tester.pumpAndSettle();
    await tester.tap(find
        .byKey(Key('transfer-account-${demoTransferAccounts.first.walletId}')));
    await tester.pumpAndSettle();
    expect(find.text(demoTransferAccounts.first.walletId), findsOneWidget);
    await tester.enterText(
        find.byKey(const Key('transfer-to')), FakeGateway.targetWalletId);
    await _enterAmount(tester, const Key('transfer-amount'), '5.00');
    await tester.ensureVisible(find.byKey(const Key('transfer-submit')));
    await tester.pumpAndSettle();
    await tester.tap(find.byKey(const Key('transfer-submit')));
    await tester.pumpAndSettle();

    expect(find.text('转账详情'), findsOneWidget);
    expect(find.text('等待处理'), findsOneWidget);
    expect(find.text(r'$5.00'), findsOneWidget);
    expect(harness.gateway.balances[walletId], 750);

    harness.gateway.completeTransfer('t-1');
    await tester.pump(const Duration(seconds: 4));
    await tester.pumpAndSettle();
    expect(find.text('已完成'), findsOneWidget);

    await tapBackButton(tester);
    await tester.pumpAndSettle();
    await tester.pump(const Duration(seconds: 6));
    await tester.pumpAndSettle();
    await tester.scrollUntilVisible(find.text('已完成'), 200);
    expect(find.text('已完成'), findsOneWidget);

    // Open a EUR wallet so the FX page has both sell and buy wallets.
    await tester.tap(find.text('钱包'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('开通新币种钱包'));
    await tester.pumpAndSettle();
    await tester.tap(find.byKey(const Key('currency-EUR')));
    await tester.pump();
    await tester.tap(find.byKey(const Key('create-wallet-submit')));
    await tester.pumpAndSettle();
    await tester.pump(const Duration(seconds: 5));
    await tester.pumpAndSettle();

    // FX quote and conversion.
    await tester.tap(find.text('兑换'));
    await tester.pumpAndSettle();
    await _enterAmount(tester, const Key('fx-amount'), '100');
    await tester.tap(find.byKey(const Key('fx-quote-submit')));
    await tester.pumpAndSettle();
    expect(find.text('报价详情'), findsOneWidget);
    expect(find.textContaining('剩余'), findsOneWidget);
    await tester.ensureVisible(find.byKey(const Key('fx-convert-submit')));
    await tester.pumpAndSettle();
    await tester.tap(find.byKey(const Key('fx-convert-submit')));
    await tester.pumpAndSettle();
    expect(find.textContaining('兑换成功'), findsWidgets);
    expect(
        harness.gateway.requestLog
            .where((entry) => entry == 'POST /v1/fx/conversions')
            .length,
        1);

    // The FX page reloads history from the server after the conversion.
    expect(
      harness.gateway.requestLog
          .where((entry) => entry == 'GET /v1/fx/conversions')
          .length,
      greaterThanOrEqualTo(2),
    );
    await tester.scrollUntilVisible(
      find.byKey(const Key('fx-history-fx-tx-q-1')),
      250,
      scrollable: find.byType(Scrollable).first,
    );
    expect(find.text('兑换历史'), findsOneWidget);
    expect(find.byKey(const Key('fx-history-fx-tx-q-1')), findsOneWidget);
    expect(find.text('1 笔'), findsOneWidget);
  });

  testWidgets('shows cached FX history when the history request fails',
      (tester) async {
    final harness = TestHarness();
    final cached = FxConversion(
      id: 'fx-tx-cached',
      sell: const Money(amountMinor: 5000, currency: 'USD'),
      buy: const Money(amountMinor: 4607, currency: 'EUR'),
      fee: const Money(amountMinor: 25, currency: 'USD'),
      rate: '0.9215',
      status: FxConversionStatus.completed,
      createdAt: DateTime.utc(2026, 12, 18, 9),
    );
    await FxHistoryTracker(harness.store).cache(FakeGateway.userId, [cached]);
    harness.gateway.failConversionHistory = true;
    await tester.pumpWidget(harness.app);
    await tester.pumpAndSettle();
    await _login(tester);
    await tester.tap(find.text('兑换'));
    await tester.pumpAndSettle();

    await tester.scrollUntilVisible(
      find.byKey(const Key('fx-history-fx-tx-cached')),
      250,
      scrollable: find.byType(Scrollable).first,
    );
    expect(find.byKey(const Key('fx-history-fx-tx-cached')), findsOneWidget);
    expect(find.text('兑换历史加载失败，已显示本地记录'), findsOneWidget);

    harness.gateway.failConversionHistory = false;
    harness.gateway.conversions.add({
      'id': 'fx-tx-server',
      'sell': {'amount': 8000, 'currency': 'USD'},
      'buy': {'amount': 7372, 'currency': 'EUR'},
      'fee': {'amount': 40, 'currency': 'USD'},
      'rate': '0.9215',
      'status': 'completed',
      'created_at': '2026-12-20T08:00:00Z',
    });
    await tester.ensureVisible(find.byKey(const Key('fx-history-retry')));
    await tester.pumpAndSettle();
    await tester.tap(find.byKey(const Key('fx-history-retry')));
    await tester.pumpAndSettle();
    await tester.scrollUntilVisible(
      find.byKey(const Key('fx-history-fx-tx-server')),
      250,
      scrollable: find.byType(Scrollable).first,
    );
    expect(find.byKey(const Key('fx-history-fx-tx-server')), findsOneWidget);
    expect(find.byKey(const Key('fx-history-fx-tx-cached')), findsNothing);
  });

  testWidgets(
      'register validates input, signs in, and logout clears the session',
      (tester) async {
    final harness = TestHarness();
    harness.gateway.registered = false;
    await tester.pumpWidget(harness.app);
    await tester.pumpAndSettle();

    await tester.tap(find.byKey(const Key('go-register')));
    await tester.pumpAndSettle();
    expect(find.text('注册账户'), findsOneWidget);

    await tester.enterText(
        find.byKey(const Key('register-email')), 'bob@example.com');
    await tester.enterText(find.byKey(const Key('register-password')), 'short');
    await tester.enterText(find.byKey(const Key('register-confirm')), 'short');
    await tester.tap(find.byKey(const Key('register-submit')));
    await tester.pump();
    expect(find.text('密码长度需为 12–128 个字符'), findsOneWidget);

    await tester.enterText(
      find.byKey(const Key('register-password')),
      'long-enough-password',
    );
    await tester.enterText(
        find.byKey(const Key('register-confirm')), 'different-password');
    await tester.tap(find.byKey(const Key('register-submit')));
    await tester.pump();
    expect(find.text('两次输入的密码不一致'), findsOneWidget);

    await tester.enterText(
        find.byKey(const Key('register-confirm')), 'long-enough-password');
    await tester.tap(find.byKey(const Key('register-submit')));
    await tester.pumpAndSettle();
    expect(find.byType(HomeShell), findsOneWidget);

    await tester.tap(find.text('我的'));
    await tester.pumpAndSettle();
    expect(find.text('bob@example.com'), findsOneWidget);
    await tester.tap(find.byKey(const Key('logout-button')));
    await tester.pumpAndSettle();
    await tester.tap(find.byKey(const Key('logout-confirm')));
    await tester.pumpAndSettle();
    expect(find.text('欢迎回来'), findsOneWidget);
    expect(harness.gateway.requestLog, contains('POST /v1/auth/logout'));
  });

  testWidgets('restores an existing session from local storage',
      (tester) async {
    final harness = TestHarness();
    final tokenStore = TokenStore(harness.store);
    await tokenStore.save(
      AuthTokens(
        accessToken: FakeGateway.accessToken,
        refreshToken: FakeGateway.refreshToken,
        expiresIn: 3600,
        issuedAt: DateTime.now().toUtc(),
      ),
    );
    await tester.pumpWidget(harness.app);
    await tester.pumpAndSettle();
    expect(find.byType(HomeShell), findsOneWidget);
    expect(harness.gateway.requestLog, contains('GET /v1/auth/me'));
  });
}
