import 'package:flutter/material.dart';

import '../../app_services.dart';
import '../../core/api/api_exception.dart';
import '../../core/format.dart';
import '../../core/idempotency.dart';
import '../../core/localization/app_strings.dart';
import '../../core/money.dart';
import '../../core/widgets/amount_field.dart';
import '../../core/widgets/app_card.dart';
import '../../core/widgets/error_banner.dart';
import '../../core/widgets/info_note.dart';
import '../../core/widgets/primary_button.dart';
import '../wallet/models.dart';
import 'demo_accounts.dart';
import 'transfer_detail_screen.dart';

class CreateTransferScreen extends StatefulWidget {
  const CreateTransferScreen({
    super.key,
    this.initialToWalletId,
    this.initialCurrency,
    this.onOpenWallets,
  });

  final String? initialToWalletId;
  final String? initialCurrency;
  final VoidCallback? onOpenWallets;

  @override
  State<CreateTransferScreen> createState() => _CreateTransferScreenState();
}

final RegExp _walletIdPattern = RegExp(
  r'^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$',
);

class _CreateTransferScreenState extends State<CreateTransferScreen> {
  final GlobalKey<FormState> _formKey = GlobalKey<FormState>();
  final TextEditingController _toController = TextEditingController();
  final TextEditingController _amountController = TextEditingController();

  bool _started = false;
  bool _loadingWallets = true;
  bool _walletsExpanded = false;
  bool _accountsExpanded = false;
  List<Wallet> _wallets = const [];
  Wallet? _from;

  bool _submitting = false;
  String _error = '';
  String? _pendingKey;
  String? _pendingFingerprint;

  @override
  void initState() {
    super.initState();
    _toController.text = widget.initialToWalletId ?? '';
  }

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    if (_started) return;
    _started = true;
    _loadWallets();
  }

  @override
  void dispose() {
    _toController.dispose();
    _amountController.dispose();
    super.dispose();
  }

  Future<void> _loadWallets() async {
    final services = AppScope.of(context);
    final user = services.session.user;
    if (user == null) return;
    final wallets = await services.walletRegistry.walletsFor(user.id);
    if (!mounted) return;
    Wallet? preferred;
    final initialCurrency = widget.initialCurrency;
    if (initialCurrency != null) {
      for (final wallet in wallets) {
        if (wallet.currency == initialCurrency) {
          preferred = wallet;
          break;
        }
      }
    }
    setState(() {
      _wallets = wallets;
      _from = wallets.isEmpty ? null : (preferred ?? _from ?? wallets.first);
      _loadingWallets = false;
    });
  }

  Wallet? _walletForCurrency(String currency) {
    for (final wallet in _wallets) {
      if (wallet.currency == currency) return wallet;
    }
    return null;
  }

  TransferAccount? get _selectedAccount {
    final target = _toController.text.trim();
    if (target.isEmpty) return null;
    for (final account in demoTransferAccounts) {
      if (account.walletId == target) return account;
    }
    return null;
  }

  void _openWallets() {
    widget.onOpenWallets?.call();
    Navigator.of(context).pop();
  }

  void _selectAccount(TransferAccount account) {
    if (_submitting) return;
    final matching = _walletForCurrency(account.currency);
    setState(() {
      _toController.text = account.walletId;
      if (matching != null) {
        _from = matching;
      }
      _walletsExpanded = false;
      _accountsExpanded = false;
      _error = matching == null && _from?.currency != account.currency
          ? AppStrings.current.t('当前没有 ${account.currency} 付款钱包，请先开通对应币种钱包',
              'No ${account.currency} payer wallet; open one first')
          : '';
    });
  }

  Future<void> _submit() async {
    if (_submitting) return;
    if (!(_formKey.currentState?.validate() ?? false)) return;
    final from = _from;
    if (from == null) {
      setState(() => _error =
          AppStrings.current.t('请先开通一个付款钱包', 'Open a payer wallet first'));
      return;
    }
    final to = _toController.text.trim();
    if (to == from.id) {
      setState(() => _error = AppStrings.current.t(
          '收款钱包不能与付款钱包相同', 'Recipient wallet must differ from payer wallet'));
      return;
    }
    final Money amount;
    try {
      amount = parseMoneyInput(_amountController.text, from.currency);
    } on FormatException {
      return;
    }
    final fingerprint =
        '${from.id}|$to|${amount.amountMinor}|${amount.currency}';
    if (_pendingKey == null || _pendingFingerprint != fingerprint) {
      _pendingKey = newIdempotencyKey();
      _pendingFingerprint = fingerprint;
    }
    final services = AppScope.of(context);
    final user = services.session.user;
    if (user == null) return;
    final navigator = Navigator.of(context);
    setState(() {
      _submitting = true;
      _error = '';
    });
    try {
      final transfer = await services.transferRepository.create(
        fromWalletId: from.id,
        toWalletId: to,
        amount: amount,
        idempotencyKey: _pendingKey!,
      );
      await services.transferTracker.add(user.id, transfer.id);
      if (!mounted) return;
      navigator.pushReplacement(
        MaterialPageRoute<void>(
          builder: (_) => TransferDetailScreen(
            transferId: transfer.id,
            initial: transfer,
          ),
        ),
      );
    } on ApiException catch (error) {
      if (!mounted) return;
      setState(() {
        _error = error.displayMessage;
        _submitting = false;
      });
    } catch (_) {
      if (!mounted) return;
      setState(() {
        _error = AppStrings.current
            .t('转账提交失败，请稍后重试', 'Transfer failed; please try again');
        _submitting = false;
      });
    }
  }

  @override
  Widget build(BuildContext context) {
    final scheme = Theme.of(context).colorScheme;
    final currency = _from?.currency ?? 'USD';
    final selectedAccount = _selectedAccount;
    return Scaffold(
      appBar: AppBar(title: Text(context.tr('发起转账', 'New transfer'))),
      body: SafeArea(
        child: Form(
          key: _formKey,
          child: ListView(
            keyboardDismissBehavior: ScrollViewKeyboardDismissBehavior.onDrag,
            padding: const EdgeInsets.fromLTRB(16, 4, 16, 12),
            children: [
              AppCard(
                padding: const EdgeInsets.all(16),
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.stretch,
                  children: [
                    if (_loadingWallets)
                      const Padding(
                        padding: EdgeInsets.symmetric(vertical: 16),
                        child: Center(child: CircularProgressIndicator()),
                      )
                    else if (_wallets.isEmpty) ...[
                      Text(
                        context.tr('付款钱包', 'Payer wallet'),
                        style: const TextStyle(
                            fontSize: 14, fontWeight: FontWeight.w700),
                      ),
                      const SizedBox(height: 8),
                      Container(
                        padding: const EdgeInsets.all(12),
                        decoration: BoxDecoration(
                          color: const Color(0xFFFFF7E6),
                          borderRadius: BorderRadius.circular(12),
                        ),
                        child: Text(
                          context.tr('还没有钱包。请先到「钱包」页开通一个付款钱包。',
                              'No wallets yet. Open a payer wallet in the Wallets tab first.'),
                          style: const TextStyle(
                              fontSize: 13, color: Color(0xFF92400E)),
                        ),
                      ),
                      const SizedBox(height: 10),
                      SecondaryButton(
                        key: const Key('transfer-open-wallets'),
                        label: context.tr('去钱包页开通钱包', 'Open a wallet'),
                        icon: Icons.account_balance_wallet_outlined,
                        onPressed: _submitting ? null : _openWallets,
                      ),
                    ] else ...[
                      _OptionSelector(
                        key: const Key('transfer-from-selector'),
                        title: context.tr('付款钱包', 'Payer wallet'),
                        value: _from == null
                            ? context.tr('选择付款钱包', 'Choose a payer wallet')
                            : '${_from!.currency} · ${shortId(_from!.id)}',
                        expanded: _walletsExpanded,
                        onTap: _submitting
                            ? null
                            : () {
                                setState(() {
                                  _walletsExpanded = !_walletsExpanded;
                                  _accountsExpanded = false;
                                });
                              },
                      ),
                      if (_walletsExpanded) ...[
                        const SizedBox(height: 8),
                        SingleChildScrollView(
                          scrollDirection: Axis.horizontal,
                          child: Row(
                            children: [
                              for (final wallet in _wallets)
                                Padding(
                                  padding: const EdgeInsets.only(right: 8),
                                  child: ChoiceChip(
                                    key: Key('transfer-from-${wallet.id}'),
                                    label: Text(
                                        '${wallet.currency} · ${shortId(wallet.id)}'),
                                    selected: _from?.id == wallet.id,
                                    onSelected: (selected) {
                                      if (!selected) return;
                                      setState(() {
                                        _from = wallet;
                                        _walletsExpanded = false;
                                        _error = '';
                                      });
                                    },
                                  ),
                                ),
                            ],
                          ),
                        ),
                      ],
                    ],
                    const SizedBox(height: 12),
                    _OptionSelector(
                      key: const Key('transfer-account-selector'),
                      title: context.tr('账号列表', 'Accounts'),
                      value: selectedAccount == null
                          ? context.tr('选择演示账号', 'Choose a demo account')
                          : '${selectedAccount.name} · ${selectedAccount.currency}',
                      expanded: _accountsExpanded,
                      onTap: _submitting
                          ? null
                          : () {
                              setState(() {
                                _accountsExpanded = !_accountsExpanded;
                                _walletsExpanded = false;
                              });
                            },
                    ),
                    if (_accountsExpanded) ...[
                      const SizedBox(height: 6),
                      Text(
                        context.tr('点击账号快速填入收款钱包',
                            'Tap an account to fill the recipient wallet'),
                        style: TextStyle(
                            fontSize: 12, color: scheme.onSurfaceVariant),
                      ),
                      const SizedBox(height: 8),
                      SingleChildScrollView(
                        scrollDirection: Axis.horizontal,
                        child: Row(
                          children: [
                            for (final account in demoTransferAccounts)
                              Padding(
                                padding: const EdgeInsets.only(right: 8),
                                child: ChoiceChip(
                                  key: Key(
                                      'transfer-account-${account.walletId}'),
                                  label: Text(
                                      '${account.name} · ${account.currency}'),
                                  selected: _toController.text.trim() ==
                                      account.walletId,
                                  onSelected: (_) => _selectAccount(account),
                                ),
                              ),
                          ],
                        ),
                      ),
                    ],
                    const SizedBox(height: 12),
                    TextFormField(
                      key: const Key('transfer-to'),
                      controller: _toController,
                      enabled: _from != null && !_submitting,
                      autovalidateMode: AutovalidateMode.onUserInteraction,
                      textInputAction: TextInputAction.next,
                      decoration: InputDecoration(
                        labelText: context.tr('收款钱包 ID', 'Recipient wallet ID'),
                        hintText: context.tr(
                            '粘贴对方的钱包 UUID', 'Paste the recipient wallet UUID'),
                        prefixIcon:
                            const Icon(Icons.account_balance_wallet_outlined),
                      ),
                      validator: (value) {
                        final text = value?.trim() ?? '';
                        if (text.isEmpty) {
                          return context.tr(
                              '请输入收款钱包 ID', 'Enter the recipient wallet ID');
                        }
                        if (!_walletIdPattern.hasMatch(text)) {
                          return context.tr(
                              '请输入有效的钱包 UUID', 'Enter a valid wallet UUID');
                        }
                        return null;
                      },
                      onChanged: (_) {
                        setState(() {
                          if (_error.isNotEmpty) _error = '';
                        });
                      },
                    ),
                    const SizedBox(height: 12),
                    AmountField(
                      key: const Key('transfer-amount'),
                      controller: _amountController,
                      currency: currency,
                      label: context.tr('转账金额', 'Transfer amount'),
                      enabled: _from != null && !_submitting,
                      validator: (value) => validateAmountText(value, currency),
                      onChanged: (_) {
                        if (_error.isNotEmpty) {
                          setState(() => _error = '');
                        }
                      },
                    ),
                    const SizedBox(height: 10),
                    InfoNote(
                      message: _from == null
                          ? context.tr('请选择付款钱包后输入金额。',
                              'Choose a payer wallet and enter an amount.')
                          : context.tr('将从 ${_from!.currency} 钱包转出，仅支持转入同币种钱包。',
                              'Sent from your ${_from!.currency} wallet; only same-currency wallets are supported.'),
                    ),
                    if (_error.isNotEmpty) ...[
                      const SizedBox(height: 12),
                      ErrorBanner(message: _error),
                    ],
                  ],
                ),
              ),
              const SizedBox(height: 10),
              InfoNote(
                message: context.tr(
                    '大额转账、首次收款或近 24 小时累计金额较高时，风控可能将转账转入人工审核；审核结果会自动更新到详情页。',
                    'Large transfers, first-time recipients, or high 24-hour totals may require manual risk review; the result updates on the detail page.'),
              ),
              const SizedBox(height: 2),
              TextButton(
                style: TextButton.styleFrom(
                  alignment: Alignment.centerLeft,
                  padding: const EdgeInsets.symmetric(vertical: 4),
                  minimumSize: const Size(0, 40),
                  tapTargetSize: MaterialTapTargetSize.shrinkWrap,
                ),
                onPressed: _submitting
                    ? null
                    : () => Navigator.of(context).push(
                          MaterialPageRoute<void>(
                              builder: (_) => const _WalletIdHint()),
                        ),
                child: Text(
                    context.tr('如何获取收款钱包 ID？', 'How to find a wallet ID?'),
                    style: TextStyle(color: scheme.primary)),
              ),
            ],
          ),
        ),
      ),
      bottomNavigationBar: SafeArea(
        top: false,
        child: Padding(
          padding: EdgeInsets.fromLTRB(
            16,
            8,
            16,
            12 + MediaQuery.viewInsetsOf(context).bottom,
          ),
          child: PrimaryButton(
            key: const Key('transfer-submit'),
            label: context.tr('确认转账', 'Confirm transfer'),
            loading: _submitting,
            loadingLabel: context.tr('提交中…', 'Submitting…'),
            onPressed: _from == null ? null : _submit,
          ),
        ),
      ),
    );
  }
}

class _OptionSelector extends StatelessWidget {
  const _OptionSelector({
    super.key,
    required this.title,
    required this.value,
    required this.expanded,
    required this.onTap,
  });

  final String title;
  final String value;
  final bool expanded;
  final VoidCallback? onTap;

  @override
  Widget build(BuildContext context) {
    final scheme = Theme.of(context).colorScheme;
    return Semantics(
      container: true,
      button: onTap != null,
      label: '$title: $value',
      onTap: onTap,
      excludeSemantics: true,
      child: Material(
        color: const Color(0xFFF8FAFC),
        shape: RoundedRectangleBorder(
          borderRadius: BorderRadius.circular(14),
          side: BorderSide(color: scheme.outlineVariant),
        ),
        clipBehavior: Clip.antiAlias,
        child: InkWell(
          onTap: onTap,
          child: Padding(
            padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 8),
            child: Row(
              children: [
                Expanded(
                  child: Column(
                    mainAxisSize: MainAxisSize.min,
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      Text(
                        title,
                        style: TextStyle(
                            fontSize: 11,
                            fontWeight: FontWeight.w600,
                            color: scheme.onSurfaceVariant),
                      ),
                      const SizedBox(height: 2),
                      Text(
                        value,
                        maxLines: 1,
                        overflow: TextOverflow.ellipsis,
                        style: const TextStyle(
                            fontSize: 14, fontWeight: FontWeight.w600),
                      ),
                    ],
                  ),
                ),
                const SizedBox(width: 8),
                Icon(
                  expanded ? Icons.expand_less : Icons.expand_more,
                  color:
                      onTap == null ? scheme.outline : scheme.onSurfaceVariant,
                ),
              ],
            ),
          ),
        ),
      ),
    );
  }
}

class _WalletIdHint extends StatelessWidget {
  const _WalletIdHint();

  @override
  Widget build(BuildContext context) {
    return Scaffold(
      appBar: AppBar(title: Text(context.tr('获取钱包 ID', 'Find a wallet ID'))),
      body: Padding(
        padding: const EdgeInsets.all(20),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Text(
              context.tr('收款方钱包 ID 是一个 UUID，可通过以下方式获取：',
                  'A recipient wallet ID is a UUID. You can get it like this:'),
              style: const TextStyle(fontSize: 14, fontWeight: FontWeight.w600),
            ),
            const SizedBox(height: 12),
            InfoNote(
                message: context.tr(
                    '让对方打开「钱包」→ 进入对应币种钱包 → 点击「复制钱包 ID」，然后把复制的内容发给你。',
                    'Ask them to open Wallets → open that currency wallet → tap Copy wallet ID, then send it to you.')),
            const SizedBox(height: 10),
            InfoNote(
                message: context.tr('若对方还没有钱包，需要先在对应币种开通。网关暂未提供按邮箱查找钱包的接口。',
                    'If they have no wallet yet, they must open one in that currency. The gateway cannot look up wallets by email.')),
          ],
        ),
      ),
    );
  }
}
