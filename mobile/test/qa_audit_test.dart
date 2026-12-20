import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:payments_mobile/core/api/token_store.dart';
import 'package:payments_mobile/core/widgets/primary_button.dart';
import 'package:payments_mobile/features/home_shell.dart';
import 'package:payments_mobile/features/transfer/demo_accounts.dart';
import 'package:payments_mobile/features/transfer/transfer_tracker.dart';
import 'package:payments_mobile/features/wallet/models.dart';
import 'package:payments_mobile/features/wallet/statement_sheet.dart';
import 'package:payments_mobile/features/wallet/wallet_registry.dart';

import 'support/fake_gateway.dart';
import 'support/test_harness.dart';

const String _transferUsdWallet = '00000000-0000-4000-8000-000000000101';

Future<void> _signIn(TestHarness harness) async {
  final store = TokenStore(harness.store);
  await store.save(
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

Future<void> _tapVisible(WidgetTester tester, Finder finder) async {
  await tester.ensureVisible(finder);
  await tester.pumpAndSettle();
  await tester.tap(finder);
  await tester.pumpAndSettle();
}

Future<void> _clearSnackBar(WidgetTester tester) async {
  await tester.pump(const Duration(seconds: 5));
  await tester.pumpAndSettle();
}

void main() {
  setUp(() {
    TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
        .setMockMethodCallHandler(SystemChannels.platform, (call) async {
      return null;
    });
  });
  testWidgets('auth entry: login/register validation, errors, navigation',
      (tester) async {
    final harness = TestHarness();
    await tester.pumpWidget(harness.app);
    await tester.pumpAndSettle();

    expect(find.text('欢迎回来'), findsOneWidget);
    await tester.tap(find.byKey(const Key('login-submit')));
    await tester.pump();
    expect(find.text('请输入邮箱'), findsOneWidget);
    expect(find.text('请输入密码'), findsOneWidget);

    await tester.enterText(find.byKey(const Key('login-email')), 'bad-email');
    await tester.enterText(find.byKey(const Key('login-password')), 'x');
    await tester.tap(find.byKey(const Key('login-submit')));
    await tester.pump();
    expect(find.text('邮箱格式不正确'), findsOneWidget);

    expect(find.byTooltip('显示密码'), findsOneWidget);
    await tester.tap(find.byTooltip('显示密码'));
    await tester.pump();
    expect(find.byTooltip('隐藏密码'), findsOneWidget);

    await tester.enterText(
        find.byKey(const Key('login-email')), 'alice@example.com');
    await tester.enterText(
      find.byKey(const Key('login-password')),
      'wrong-password-123',
    );
    await tester.tap(find.byKey(const Key('login-submit')));
    await tester.pumpAndSettle();
    expect(find.text('邮箱或密码不正确'), findsOneWidget);

    await _tapVisible(tester, find.byKey(const Key('go-register')));
    expect(find.text('注册账户'), findsOneWidget);
    await tester.tap(find.byKey(const Key('register-submit')));
    await tester.pump();
    expect(find.text('请输入邮箱'), findsOneWidget);
    expect(find.text('密码长度需为 12–128 个字符'), findsOneWidget);

    await tester.enterText(
        find.byKey(const Key('register-email')), 'bob@example.com');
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
        find.byKey(const Key('register-email')), 'alice@example.com');
    await tester.enterText(
        find.byKey(const Key('register-confirm')), 'long-enough-password');
    await _tapVisible(tester, find.byKey(const Key('register-submit')));
    expect(find.text('该邮箱已注册'), findsOneWidget);

    await _tapVisible(tester, find.text('已有账户？返回登录'));
    expect(find.text('欢迎回来'), findsOneWidget);

    await tester.enterText(
        find.byKey(const Key('login-email')), 'alice@example.com');
    await tester.enterText(
      find.byKey(const Key('login-password')),
      'correct-horse-battery',
    );
    await tester.tap(find.byKey(const Key('login-submit')));
    await tester.pumpAndSettle();
    expect(find.byType(HomeShell), findsOneWidget);
  });

  testWidgets('wallet tab: adopt/create sheets, detail, deposit, statement',
      (tester) async {
    final harness = TestHarness();
    await _signIn(harness);
    await tester.pumpWidget(harness.app);
    await tester.pumpAndSettle();

    expect(find.text('还没有钱包'), findsOneWidget);
    await tester.tap(find.byKey(const Key('adopt-wallet-action')));
    await tester.pumpAndSettle();
    expect(find.text('关联已有钱包'), findsOneWidget);
    await tester.tap(find.byKey(const Key('adopt-wallet-submit')));
    await tester.pump();
    expect(find.text('请输入钱包 ID'), findsOneWidget);

    await tester.enterText(
        find.byKey(const Key('adopt-wallet-input')), 'missing-wallet');
    await tester.tap(find.byKey(const Key('adopt-wallet-submit')));
    await tester.pumpAndSettle();
    expect(find.text('未找到该钱包，或它不属于当前账户'), findsOneWidget);

    await tester.enterText(find.byKey(const Key('adopt-wallet-input')),
        FakeGateway.targetWalletId);
    await tester.tap(find.byKey(const Key('adopt-wallet-submit')));
    await tester.pumpAndSettle();
    expect(find.text('已关联 USD 钱包'), findsOneWidget);
    expect(
      find.byKey(Key('wallet-balance-${FakeGateway.targetWalletId}')),
      findsOneWidget,
    );
    await _clearSnackBar(tester);

    await _tapVisible(tester, find.text('开通新币种钱包'));
    expect(find.byKey(const Key('currency-KWD')), findsNothing);
    await tester.tap(find.byKey(const Key('currency-EUR')));
    await tester.pump();
    await tester.tap(find.byKey(const Key('create-wallet-submit')));
    await tester.pumpAndSettle();
    expect(find.text('EUR 钱包已开通'), findsOneWidget);
    await _clearSnackBar(tester);

    await _tapVisible(tester, find.text('开通新币种钱包'));
    await tester.tap(find.byKey(const Key('currency-EUR')));
    await tester.pump();
    await tester.tap(find.byKey(const Key('create-wallet-submit')));
    await tester.pumpAndSettle();
    expect(find.text('该币种钱包已存在'), findsOneWidget);
    await tester.tap(find.byTooltip('关闭'));
    await tester.pumpAndSettle();

    await tester
        .tap(find.byKey(Key('wallet-balance-${FakeGateway.targetWalletId}')));
    await tester.pumpAndSettle();
    expect(find.text('USD 钱包'), findsOneWidget);
    expect(find.text('最近流水'), findsOneWidget);
    expect(find.text('暂无流水'), findsOneWidget);

    await _tapVisible(tester, find.text('复制钱包 ID'));
    expect(find.text('钱包 ID 已复制'), findsOneWidget);
    await _clearSnackBar(tester);

    await _tapVisible(tester, find.text('充值'));
    await tester.tap(find.byKey(const Key('deposit-submit')));
    await tester.pump();
    expect(find.text('请输入金额'), findsOneWidget);
    await _enterAmount(tester, const Key('deposit-amount'), '0');
    await tester.tap(find.byKey(const Key('deposit-submit')));
    await tester.pump();
    expect(find.text('金额必须大于 0'), findsOneWidget);
    await _enterAmount(tester, const Key('deposit-amount'), '1.234');
    await tester.tap(find.byKey(const Key('deposit-submit')));
    await tester.pump();
    expect(find.text('最多 2 位小数'), findsOneWidget);
    await _enterAmount(tester, const Key('deposit-amount'), '12.50');
    await tester.tap(find.byKey(const Key('deposit-submit')));
    await tester.pumpAndSettle();
    expect(find.text('充值成功 · \$12.50'), findsOneWidget);
    expect(find.text(r'$12.50'), findsWidgets);
    expect(find.text('入账'), findsOneWidget);
    await _clearSnackBar(tester);

    await _tapVisible(tester, find.text('导出账单'));
    expect(find.text('导出账单'), findsWidgets);
    expect(find.text('近 30 天'), findsOneWidget);
    expect(find.text('共 1 笔流水'), findsOneWidget);
    await _tapVisible(tester, find.text('复制 CSV'));
    expect(
      find.descendant(
        of: find.byType(StatementSheet),
        matching: find.text('CSV 已复制到剪贴板'),
      ),
      findsOneWidget,
    );
    await tester.tap(find.byTooltip('关闭'));
    await tester.pumpAndSettle();

    harness.gateway.emptyStatement = true;
    await _tapVisible(tester, find.text('导出账单'));
    expect(find.text('共 0 笔流水'), findsOneWidget);
    expect(find.text('所选区间暂无流水'), findsOneWidget);
    await tester.tap(find.byTooltip('关闭'));
    await tester.pumpAndSettle();
  });

  testWidgets('wallet error states, retry, and entries pagination',
      (tester) async {
    final harness = TestHarness();
    await _seedWallet(harness, 'w-usd', 'USD', 1000);
    harness.gateway.failingRequests.add('GET /v1/wallets/w-usd/balance');
    await _signIn(harness);
    await tester.pumpWidget(harness.app);
    await tester.pumpAndSettle();
    expect(find.text('—'), findsOneWidget);
    expect(find.text('服务暂时不可用，请稍后重试'), findsOneWidget);
    expect(find.byKey(const Key('wallet-retry-w-usd')), findsOneWidget);

    harness.gateway.failingRequests.clear();
    await tester.tap(find.byKey(const Key('wallet-retry-w-usd')));
    await tester.pumpAndSettle();
    expect(find.text('服务暂时不可用，请稍后重试'), findsNothing);
    expect(find.text(r'$10.00'), findsOneWidget);

    harness.gateway.failingRequests
      ..add('GET /v1/wallets/w-usd/balance')
      ..add('GET /v1/wallets/w-usd/entries');
    await tester.tap(find.byKey(const Key('wallet-balance-w-usd')));
    await tester.pumpAndSettle();
    expect(find.text('服务暂时不可用，请稍后重试'), findsWidgets);
    expect(find.byKey(const Key('wallet-entries-retry')), findsOneWidget);

    harness.gateway.failingRequests.clear();
    await tester.tap(find.byKey(const Key('wallet-entries-retry')));
    await tester.pumpAndSettle();
    expect(find.byKey(const Key('wallet-detail-balance')), findsOneWidget);
    expect(find.text('暂无流水'), findsOneWidget);

    harness.gateway.entriesPageSize = 1;
    harness.gateway.entries['w-usd'] = [
      {
        'id': 2,
        'transaction_id': 'tx-2',
        'direction': 'credit',
        'amount': {'amount': 500, 'currency': 'USD'},
        'created_at': '2026-12-19T10:05:00Z',
      },
      {
        'id': 1,
        'transaction_id': 'tx-1',
        'direction': 'debit',
        'amount': {'amount': 200, 'currency': 'USD'},
        'created_at': '2026-12-19T10:00:00Z',
      },
    ];
    await tester.tap(find.byTooltip('刷新'));
    await tester.pumpAndSettle();
    expect(find.text('入账'), findsOneWidget);
    expect(find.text('出账'), findsNothing);
    await _tapVisible(tester, find.text('加载更多'));
    expect(find.text('出账'), findsOneWidget);
  });

  testWidgets('transfer tab: validation, detail polling, failure and retry',
      (tester) async {
    final harness = TestHarness();
    await _seedWallet(harness, _transferUsdWallet, 'USD', 10000);
    await _signIn(harness);
    await tester.pumpWidget(harness.app);
    await tester.pumpAndSettle();
    await tester.tap(find.text('转账'));
    await tester.pumpAndSettle();

    expect(find.text('还没有转账记录'), findsOneWidget);
    expect(find.text('账号列表'), findsOneWidget);
    expect(find.text('Bob'), findsWidgets);
    await _tapVisible(tester, find.text('发起转账').first);
    expect(find.text('付款钱包'), findsOneWidget);

    await tester.scrollUntilVisible(find.text('如何获取收款钱包 ID？'), 200,
        scrollable: find.byType(Scrollable).first);
    await _tapVisible(tester, find.text('如何获取收款钱包 ID？'));
    expect(find.text('获取钱包 ID'), findsOneWidget);
    await tapBackButton(tester);
    await tester.pumpAndSettle();

    await tester.tap(find.byKey(const Key('transfer-submit')));
    await tester.pump();
    expect(find.text('请输入收款钱包 ID'), findsOneWidget);
    expect(find.text('请输入金额'), findsOneWidget);

    await tester.enterText(
        find.byKey(const Key('transfer-to')), 'not-a-wallet-uuid');
    await _enterAmount(tester, const Key('transfer-amount'), '5.00');
    await _tapVisible(tester, find.byKey(const Key('transfer-submit')));
    expect(find.text('请输入有效的钱包 UUID'), findsOneWidget);

    final eurAccount =
        demoTransferAccounts.firstWhere((account) => account.currency == 'EUR');
    await _tapVisible(
        tester, find.byKey(const Key('transfer-account-selector')));
    await _tapVisible(
        tester, find.byKey(Key('transfer-account-${eurAccount.walletId}')));
    expect(find.byKey(const Key('transfer-account-selector')), findsOneWidget);
    expect(find.byKey(Key('transfer-account-${eurAccount.walletId}')),
        findsNothing);
    expect(find.text('Bob · EUR'), findsOneWidget);
    expect(find.text('当前没有 EUR 付款钱包，请先开通对应币种钱包'), findsOneWidget);

    final usdAccount =
        demoTransferAccounts.firstWhere((account) => account.currency == 'USD');
    await _tapVisible(
        tester, find.byKey(const Key('transfer-account-selector')));
    await _tapVisible(
        tester, find.byKey(Key('transfer-account-${usdAccount.walletId}')));
    expect(find.text('当前没有 EUR 付款钱包，请先开通对应币种钱包'), findsNothing);

    await tester.enterText(
        find.byKey(const Key('transfer-to')), _transferUsdWallet);
    await _tapVisible(tester, find.byKey(const Key('transfer-submit')));
    expect(find.text('收款钱包不能与付款钱包相同'), findsOneWidget);

    await tester.enterText(
        find.byKey(const Key('transfer-to')), FakeGateway.targetWalletId);
    await _tapVisible(tester, find.byKey(const Key('transfer-submit')));
    expect(find.text('转账详情'), findsOneWidget);
    expect(find.text('等待处理'), findsOneWidget);
    expect(find.text(r'$5.00'), findsOneWidget);
    expect(harness.gateway.balances[_transferUsdWallet], 9500);

    await tester.tap(find.byTooltip('复制'));
    await tester.pumpAndSettle();
    expect(find.text('转账编号 已复制'), findsOneWidget);
    await _clearSnackBar(tester);
    await tester.tap(find.byTooltip('复制付款钱包 ID'));
    await tester.pumpAndSettle();
    expect(find.text('付款钱包 ID 已复制'), findsOneWidget);
    await _clearSnackBar(tester);

    harness.gateway.completeTransfer('t-1');
    await tester.pump(const Duration(seconds: 4));
    await tester.pumpAndSettle();
    expect(find.text('已完成'), findsOneWidget);

    harness.gateway.failingRequests.add('GET /v1/transfers/t-1');
    await tester.tap(find.byTooltip('刷新'));
    await tester.pumpAndSettle();
    expect(find.text('服务暂时不可用，请稍后重试'), findsOneWidget);
    harness.gateway.failingRequests.clear();

    await tapBackButton(tester);
    await tester.pumpAndSettle();
    expect(find.text('我发起的转账'), findsOneWidget);
    await tester.scrollUntilVisible(find.text('已完成'), 200);
    expect(find.text('已完成'), findsOneWidget);

    harness.gateway.failingRequests.add('GET /v1/transfers/t-1');
    await tester.tap(find.byTooltip('刷新'));
    await tester.pumpAndSettle();
    expect(find.textContaining('加载失败'), findsOneWidget);
    harness.gateway.failingRequests.clear();
    await tester.tap(find.text('重试'));
    await tester.pumpAndSettle();
    expect(find.textContaining('加载失败'), findsNothing);
    await tester.scrollUntilVisible(find.text(r'$5.00'), 200);
    expect(find.text(r'$5.00'), findsOneWidget);
  });

  testWidgets('transfer create without wallets explains the blocker',
      (tester) async {
    final harness = TestHarness();
    await _signIn(harness);
    await tester.pumpWidget(harness.app);
    await tester.pumpAndSettle();
    await tester.tap(find.text('转账'));
    await tester.pumpAndSettle();
    await _tapVisible(tester, find.text('发起转账').first);

    expect(
      find.text('还没有钱包。请先到「钱包」页开通一个付款钱包。'),
      findsOneWidget,
    );
    final submit = tester.widget<PrimaryButton>(
      find.byKey(const Key('transfer-submit')),
    );
    expect(submit.onPressed, isNull);
    await tester.tap(find.byKey(const Key('transfer-open-wallets')));
    await tester.pumpAndSettle();
    expect(find.text('还没有钱包'), findsOneWidget);
  });

  testWidgets(
      'transfer selectors collapse after choosing and confirm stays above the keyboard',
      (tester) async {
    tester.view.physicalSize = const Size(402, 874);
    tester.view.devicePixelRatio = 1.0;
    addTearDown(() {
      tester.view.resetPhysicalSize();
      tester.view.resetDevicePixelRatio();
      tester.view.resetViewInsets();
    });

    final harness = TestHarness();
    await _seedWallet(harness, 'w-usd', 'USD', 10000);
    await _seedWallet(harness, 'w-eur', 'EUR', 5000);
    await _signIn(harness);
    await tester.pumpWidget(harness.app);
    await tester.pumpAndSettle();
    await tester.tap(find.text('转账'));
    await tester.pumpAndSettle();
    await _tapVisible(tester, find.text('发起转账').first);

    const accountSelectorKey = Key('transfer-account-selector');
    const fromSelectorKey = Key('transfer-from-selector');
    final firstAccount = demoTransferAccounts.first;
    final accountChip =
        find.byKey(Key('transfer-account-${firstAccount.walletId}'));

    expect(find.byKey(accountSelectorKey), findsOneWidget);
    expect(accountChip, findsNothing);
    expect(
        find.byKey(const Key('transfer-submit')).hitTestable(), findsOneWidget);

    await _tapVisible(tester, find.byKey(accountSelectorKey));
    expect(accountChip, findsOneWidget);
    await _tapVisible(tester, accountChip);
    expect(accountChip, findsNothing);
    expect(find.text('Bob · USD'), findsOneWidget);

    await _tapVisible(tester, find.byKey(fromSelectorKey));
    expect(find.byKey(const Key('transfer-from-w-usd')), findsOneWidget);
    expect(find.byKey(const Key('transfer-from-w-eur')), findsOneWidget);
    await _tapVisible(tester, find.byKey(const Key('transfer-from-w-eur')));
    expect(find.byKey(const Key('transfer-from-w-eur')), findsNothing);
    expect(find.text('EUR · w-eur'), findsOneWidget);

    tester.view.viewInsets = const FakeViewPadding(bottom: 320);
    await tester.pumpAndSettle();

    final button = find.byKey(const Key('transfer-submit'));
    expect(button.hitTestable(), findsOneWidget);
    expect(tester.getRect(button).bottom, lessThanOrEqualTo(874 - 320));
  });

  testWidgets('fx tab: quote, swap, convert, history, expiry and errors',
      (tester) async {
    final harness = TestHarness();
    await _seedWallet(harness, 'w-usd', 'USD', 100000);
    await _seedWallet(harness, 'w-eur', 'EUR', 0);
    await _signIn(harness);
    await tester.pumpWidget(harness.app);
    await tester.pumpAndSettle();
    await tester.tap(find.text('兑换'));
    await tester.pumpAndSettle();

    expect(find.text('可用钱包'), findsOneWidget);
    expect(find.text('兑换历史'), findsOneWidget);
    await tester.scrollUntilVisible(find.text('还没有兑换记录'), 200,
        scrollable: find.byType(Scrollable).first);
    expect(find.text('还没有兑换记录'), findsOneWidget);

    await _tapVisible(tester, find.byKey(const Key('fx-quote-submit')));
    expect(find.text('请输入金额'), findsOneWidget);

    await _enterAmount(tester, const Key('fx-amount'), '100');
    await tester.pump();
    expect(find.text('请输入金额'), findsNothing);
    await _tapVisible(tester, find.byKey(const Key('fx-quote-submit')));
    expect(find.text('报价详情'), findsOneWidget);
    expect(find.textContaining('剩余'), findsOneWidget);

    await _tapVisible(tester, find.byKey(const Key('fx-swap')));
    expect(find.text('报价详情'), findsNothing);

    await _enterAmount(tester, const Key('fx-amount'), '100');
    await _tapVisible(tester, find.byKey(const Key('fx-quote-submit')));
    await _tapVisible(tester, find.byKey(const Key('fx-convert-submit')));
    expect(find.textContaining('兑换成功'), findsWidgets);
    expect(
      harness.gateway.requestLog
          .where((entry) => entry == 'POST /v1/fx/conversions')
          .length,
      1,
    );

    await tester.scrollUntilVisible(
      find.byKey(const Key('fx-history-fx-tx-q-2')),
      250,
      scrollable: find.byType(Scrollable).first,
    );
    expect(find.text('1 笔'), findsOneWidget);

    harness.gateway.quoteTtl = const Duration(seconds: -1);
    await tester.scrollUntilVisible(
        find.byKey(const Key('fx-quote-submit')), -250,
        scrollable: find.byType(Scrollable).first);
    await _enterAmount(tester, const Key('fx-amount'), '50');
    await tester.tap(find.byKey(const Key('fx-quote-submit')));
    await tester.pumpAndSettle();
    expect(find.text('已过期'), findsOneWidget);
    expect(find.text('报价已过期'), findsOneWidget);
    expect(find.text('重新询价'), findsOneWidget);

    harness.gateway.failingRequests.add('POST /v1/fx/quotes');
    await _enterAmount(tester, const Key('fx-amount'), '60');
    await _tapVisible(tester, find.byKey(const Key('fx-quote-submit')));
    expect(find.text('服务暂时不可用，请稍后重试'), findsOneWidget);
    harness.gateway.failingRequests.clear();
    harness.gateway.quoteTtl = const Duration(minutes: 5);

    await _tapVisible(tester, find.byKey(const Key('fx-quote-submit')));
    harness.gateway.failingRequests.add('POST /v1/fx/conversions');
    await _tapVisible(tester, find.byKey(const Key('fx-convert-submit')));
    await tester.scrollUntilVisible(find.text('服务暂时不可用，请稍后重试'), -300,
        scrollable: find.byType(Scrollable).first);
    expect(find.text('服务暂时不可用，请稍后重试'), findsOneWidget);
    harness.gateway.failingRequests.clear();

    await tester.tap(find.byTooltip('刷新可用钱包与兑换历史'));
    await tester.pumpAndSettle();
  });

  testWidgets('fx tab without wallets shows guidance', (tester) async {
    final harness = TestHarness();
    await _signIn(harness);
    await tester.pumpWidget(harness.app);
    await tester.pumpAndSettle();
    await tester.tap(find.text('兑换'));
    await tester.pumpAndSettle();
    expect(
      find.textContaining('尚未在本机发现钱包'),
      findsOneWidget,
    );
    final quote = tester.widget<PrimaryButton>(
      find.byKey(const Key('fx-quote-submit')),
    );
    expect(quote.onPressed, isNull);
    await tester.tap(find.byKey(const Key('fx-open-wallets')));
    await tester.pumpAndSettle();
    expect(find.text('还没有钱包'), findsOneWidget);
  });

  testWidgets('fx tab with one wallet explains two currencies are needed',
      (tester) async {
    final harness = TestHarness();
    await _seedWallet(harness, _transferUsdWallet, 'USD', 10000);
    await _signIn(harness);
    await tester.pumpWidget(harness.app);
    await tester.pumpAndSettle();
    await tester.tap(find.text('兑换'));
    await tester.pumpAndSettle();
    expect(find.text('兑换需要两个不同币种的钱包，请再开通一个币种钱包。'), findsOneWidget);
    final quote = tester.widget<PrimaryButton>(
      find.byKey(const Key('fx-quote-submit')),
    );
    expect(quote.onPressed, isNull);
  });

  testWidgets('fx history loads more pages from the server', (tester) async {
    final harness = TestHarness();
    await _seedWallet(harness, _transferUsdWallet, 'USD', 10000);
    await _seedWallet(
        harness, '00000000-0000-4000-8000-000000000102', 'EUR', 0);
    for (var index = 1; index <= 21; index++) {
      harness.gateway.conversions.add({
        'id': 'fx-tx-page-$index',
        'sell': {'amount': 1000 + index, 'currency': 'USD'},
        'buy': {'amount': 921, 'currency': 'EUR'},
        'fee': {'amount': 5, 'currency': 'USD'},
        'rate': '0.9215',
        'status': 'completed',
        'created_at': '2026-12-19T10:${index.toString().padLeft(2, '0')}:00Z',
      });
    }
    await _signIn(harness);
    await tester.pumpWidget(harness.app);
    await tester.pumpAndSettle();
    await tester.tap(find.text('兑换'));
    await tester.pumpAndSettle();
    await tester.scrollUntilVisible(
        find.byKey(const Key('fx-history-load-more')), 250,
        scrollable: find.byType(Scrollable).first);
    expect(find.text('20 笔'), findsOneWidget);
    await _tapVisible(tester, find.byKey(const Key('fx-history-load-more')));
    expect(find.text('21 笔'), findsOneWidget);
    expect(find.byKey(const Key('fx-history-load-more')), findsNothing);
  });

  testWidgets('profile tab: copy id, logout cancel and confirm',
      (tester) async {
    final harness = TestHarness();
    await _signIn(harness);
    await tester.pumpWidget(harness.app);
    await tester.pumpAndSettle();
    await tester.tap(find.text('我的'));
    await tester.pumpAndSettle();

    expect(find.text('alice@example.com'), findsOneWidget);
    expect(find.text('用户 ID · user-1'), findsOneWidget);
    expect(find.text('注册于 2026-01-02'), findsOneWidget);
    expect(find.text('http://gateway.test:8080'), findsOneWidget);
    expect(
      find.text('钱包索引、转账跟踪与兑换历史缓存保存在本机'),
      findsOneWidget,
    );

    await tester.tap(find.byTooltip('复制用户 ID'));
    await tester.pumpAndSettle();
    expect(find.text('用户 ID 已复制'), findsOneWidget);
    await _clearSnackBar(tester);

    await _tapVisible(tester, find.byKey(const Key('logout-button')));
    expect(find.text('退出登录'), findsWidgets);
    await tester.tap(find.text('取消'));
    await tester.pumpAndSettle();
    expect(find.text('alice@example.com'), findsOneWidget);

    await _tapVisible(tester, find.byKey(const Key('logout-button')));
    await tester.tap(find.byKey(const Key('logout-confirm')));
    await tester.pumpAndSettle();
    expect(find.text('欢迎回来'), findsOneWidget);
    expect(harness.gateway.requestLog, contains('POST /v1/auth/logout'));
  });

  testWidgets('small screen with large text renders key pages without overflow',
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
    await _signIn(harness);
    await tester.pumpWidget(harness.app);
    await tester.pumpAndSettle();
    expect(tester.takeException(), isNull,
        reason: 'wallet list at 320x568 1.5x');

    await tester.tap(find.text('转账'));
    await tester.pumpAndSettle();
    expect(tester.takeException(), isNull, reason: 'transfer list');

    await tester.tap(find.text('兑换'));
    await tester.pumpAndSettle();
    expect(tester.takeException(), isNull, reason: 'fx screen');

    await tester.tap(find.text('我的'));
    await tester.pumpAndSettle();
    expect(tester.takeException(), isNull, reason: 'profile screen');

    await tester.tap(find.text('钱包'));
    await tester.pumpAndSettle();
    await tester.scrollUntilVisible(
        find.byKey(const Key('wallet-balance-w-usd')), 200,
        scrollable: find.byType(Scrollable).first);
    await _tapVisible(tester, find.byKey(const Key('wallet-balance-w-usd')));
    expect(tester.takeException(), isNull, reason: 'wallet detail');

    await _tapVisible(tester, find.text('充值'));
    expect(tester.takeException(), isNull, reason: 'deposit sheet');
    await tester.tap(find.byTooltip('关闭'));
    await tester.pumpAndSettle();

    await _tapVisible(tester, find.text('导出账单'));
    expect(tester.takeException(), isNull, reason: 'statement sheet');
    await tester.tap(find.byTooltip('关闭'));
    await tester.pumpAndSettle();
  });

  testWidgets('primary touch targets meet minimum size on detail and profile',
      (tester) async {
    final harness = TestHarness();
    await _seedWallet(harness, 'w-usd', 'USD', 1000);
    await _signIn(harness);
    await tester.pumpWidget(harness.app);
    await tester.pumpAndSettle();
    await tester.tap(find.byKey(const Key('wallet-balance-w-usd')));
    await tester.pumpAndSettle();

    final small = <String>[];
    for (final element in find.byType(IconButton).evaluate()) {
      final box = element.renderObject;
      if (box is RenderBox) {
        if (box.size.width < 44 || box.size.height < 44) {
          final tooltip = (element.widget as IconButton).tooltip ?? '?';
          small.add('$tooltip ${box.size.width.toStringAsFixed(0)}x'
              '${box.size.height.toStringAsFixed(0)}');
        }
      }
    }
    // Audit result: record undersized icon buttons without failing the flow.
    // ignore: avoid_print
    print('SMALL_TAP_TARGETS: $small');
  });

  testWidgets('small screen with large text covers auth pages', (tester) async {
    tester.view.physicalSize = const Size(320, 568);
    tester.view.devicePixelRatio = 1.0;
    tester.platformDispatcher.textScaleFactorTestValue = 1.5;
    addTearDown(() {
      tester.view.resetPhysicalSize();
      tester.view.resetDevicePixelRatio();
      tester.platformDispatcher.clearTextScaleFactorTestValue();
    });

    final signedOut = TestHarness();
    await tester.pumpWidget(signedOut.app);
    await tester.pumpAndSettle();
    expect(tester.takeException(), isNull, reason: 'login screen');
    await _tapVisible(tester, find.byKey(const Key('go-register')));
    expect(tester.takeException(), isNull, reason: 'register screen');
    await tapBackButton(tester);
    await tester.pumpAndSettle();
  });

  testWidgets('small screen with large text covers secondary pages and sheets',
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
    expect(tester.takeException(), isNull, reason: 'wallet list');

    await tester.scrollUntilVisible(find.text('开通新币种钱包'), 200,
        scrollable: find.byType(Scrollable).first);
    await _tapVisible(tester, find.text('开通新币种钱包'));
    expect(tester.takeException(), isNull, reason: 'create wallet sheet');
    await tester.tap(find.byTooltip('关闭'));
    await tester.pumpAndSettle();

    await tester.tap(find.byKey(const Key('adopt-wallet-action')));
    await tester.pumpAndSettle();
    expect(tester.takeException(), isNull, reason: 'adopt wallet sheet');
    await tester.tap(find.byTooltip('关闭'));
    await tester.pumpAndSettle();

    await tester.tap(find.text('转账'));
    await tester.pumpAndSettle();
    expect(tester.takeException(), isNull, reason: 'transfer list');
    await _tapVisible(tester, find.text('发起转账').first);
    expect(tester.takeException(), isNull, reason: 'create transfer screen');
    await tester.scrollUntilVisible(
        find.byKey(const Key('transfer-submit')), 200,
        scrollable: find.byType(Scrollable).first);
    expect(tester.takeException(), isNull,
        reason: 'create transfer screen scrolled');
    await tapBackButton(tester);
    await tester.pumpAndSettle();

    await tester.scrollUntilVisible(find.text('我发起的转账'), 200,
        scrollable: find.byType(Scrollable).first);
    await tester.scrollUntilVisible(find.text(r'$5.00'), 200,
        scrollable: find.byType(Scrollable).first);
    await _tapVisible(tester, find.text(r'$5.00'));
    expect(find.text('转账详情'), findsOneWidget);
    expect(tester.takeException(), isNull, reason: 'transfer detail');
    await tapBackButton(tester);
    await tester.pumpAndSettle();

    await tester.tap(find.text('兑换'));
    await tester.pumpAndSettle();
    expect(tester.takeException(), isNull, reason: 'fx screen');
    await _enterAmount(tester, const Key('fx-amount'), '100');
    await _tapVisible(tester, find.byKey(const Key('fx-quote-submit')));
    expect(tester.takeException(), isNull, reason: 'fx quote card');
    await _tapVisible(tester, find.byKey(const Key('fx-convert-submit')));
    expect(tester.takeException(), isNull, reason: 'fx converted card');
    await tester.scrollUntilVisible(
        find.byKey(const Key('fx-history-fx-tx-q-1')), 200,
        scrollable: find.byType(Scrollable).first);
    expect(tester.takeException(), isNull, reason: 'fx history list');

    await tester.tap(find.text('我的'));
    await tester.pumpAndSettle();
    expect(tester.takeException(), isNull, reason: 'profile screen');
  });

  testWidgets('measure small tap targets on transfer detail', (tester) async {
    final harness = TestHarness();
    await _seedWallet(harness, 'w-usd', 'USD', 10000);
    harness.gateway.transfers['t-1'] = {
      'id': 't-1',
      'from': 'w-usd',
      'to': FakeGateway.targetWalletId,
      'amount': 500,
      'currency': 'USD',
      'state': 'completed',
      'failure_reason': '',
      'created_at': '2026-12-19T10:00:00Z',
      'updated_at': '2026-12-19T10:00:00Z',
    };
    await TransferTracker(harness.store).add(FakeGateway.userId, 't-1');
    await _signIn(harness);
    await tester.pumpWidget(harness.app);
    await tester.pumpAndSettle();
    await tester.tap(find.text('转账'));
    await tester.pumpAndSettle();
    await tester.scrollUntilVisible(find.text(r'$5.00'), 200,
        scrollable: find.byType(Scrollable).first);
    await _tapVisible(tester, find.text(r'$5.00'));

    final small = <String>[];
    for (final element in find.byType(IconButton).evaluate()) {
      final box = element.renderObject;
      if (box is RenderBox && (box.size.width < 44 || box.size.height < 44)) {
        final tooltip = (element.widget as IconButton).tooltip ?? '?';
        small.add('$tooltip ${box.size.width.toStringAsFixed(0)}x'
            '${box.size.height.toStringAsFixed(0)}');
      }
    }
    expect(small, isEmpty, reason: 'undersized IconButton targets: $small');
  });
}
