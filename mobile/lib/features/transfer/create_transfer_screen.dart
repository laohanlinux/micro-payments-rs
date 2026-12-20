import 'package:flutter/material.dart';

import '../../app_services.dart';
import '../../core/api/api_exception.dart';
import '../../core/format.dart';
import '../../core/idempotency.dart';
import '../../core/money.dart';
import '../../core/widgets/amount_field.dart';
import '../../core/widgets/app_card.dart';
import '../../core/widgets/error_banner.dart';
import '../../core/widgets/info_note.dart';
import '../../core/widgets/primary_button.dart';
import '../wallet/models.dart';
import 'account_list.dart';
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
      _error = matching == null && _from?.currency != account.currency
          ? '当前没有 ${account.currency} 付款钱包，请先开通对应币种钱包'
          : '';
    });
  }

  Future<void> _submit() async {
    if (_submitting) return;
    if (!(_formKey.currentState?.validate() ?? false)) return;
    final from = _from;
    if (from == null) {
      setState(() => _error = '请先开通一个付款钱包');
      return;
    }
    final to = _toController.text.trim();
    if (to == from.id) {
      setState(() => _error = '收款钱包不能与付款钱包相同');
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
        _error = '转账提交失败，请稍后重试';
        _submitting = false;
      });
    }
  }

  @override
  Widget build(BuildContext context) {
    final scheme = Theme.of(context).colorScheme;
    final currency = _from?.currency ?? 'USD';
    return Scaffold(
      appBar: AppBar(title: const Text('发起转账')),
      body: ListView(
        padding: const EdgeInsets.fromLTRB(16, 4, 16, 28),
        children: [
          Form(
            key: _formKey,
            child: AppCard(
              padding: const EdgeInsets.all(18),
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.stretch,
                children: [
                  const Text(
                    '付款钱包',
                    style: TextStyle(fontSize: 14, fontWeight: FontWeight.w700),
                  ),
                  const SizedBox(height: 10),
                  if (_loadingWallets)
                    const Padding(
                      padding: EdgeInsets.symmetric(vertical: 16),
                      child: Center(child: CircularProgressIndicator()),
                    )
                  else if (_wallets.isEmpty) ...[
                    Container(
                      padding: const EdgeInsets.all(12),
                      decoration: BoxDecoration(
                        color: const Color(0xFFFFF7E6),
                        borderRadius: BorderRadius.circular(12),
                      ),
                      child: const Text(
                        '还没有钱包。请先到「钱包」页开通一个付款钱包。',
                        style:
                            TextStyle(fontSize: 13, color: Color(0xFF92400E)),
                      ),
                    ),
                    const SizedBox(height: 10),
                    SecondaryButton(
                      key: const Key('transfer-open-wallets'),
                      label: '去钱包页开通钱包',
                      icon: Icons.account_balance_wallet_outlined,
                      onPressed: _submitting ? null : _openWallets,
                    ),
                  ] else
                    Wrap(
                      spacing: 8,
                      runSpacing: 8,
                      children: [
                        for (final wallet in _wallets)
                          ChoiceChip(
                            key: Key('transfer-from-${wallet.id}'),
                            label: Text(
                                '${wallet.currency} · ${shortId(wallet.id)}'),
                            selected: _from?.id == wallet.id,
                            onSelected: _submitting
                                ? null
                                : (selected) {
                                    if (!selected) return;
                                    setState(() {
                                      _from = wallet;
                                      _error = '';
                                    });
                                  },
                          ),
                      ],
                    ),
                  const SizedBox(height: 18),
                  TransferAccountList(
                    accounts: demoTransferAccounts,
                    selectedWalletId: _toController.text.trim(),
                    onSelected: _submitting ? null : _selectAccount,
                  ),
                  const SizedBox(height: 10),
                  TextFormField(
                    key: const Key('transfer-to'),
                    controller: _toController,
                    enabled: _from != null && !_submitting,
                    textInputAction: TextInputAction.next,
                    decoration: const InputDecoration(
                      labelText: '收款钱包 ID',
                      hintText: '粘贴对方的钱包 UUID',
                      prefixIcon: Icon(Icons.account_balance_wallet_outlined),
                    ),
                    validator: (value) {
                      final text = value?.trim() ?? '';
                      if (text.isEmpty) return '请输入收款钱包 ID';
                      if (!_walletIdPattern.hasMatch(text)) {
                        return '请输入有效的钱包 UUID';
                      }
                      return null;
                    },
                    onChanged: (_) {
                      setState(() {
                        if (_error.isNotEmpty) _error = '';
                      });
                    },
                  ),
                  const SizedBox(height: 14),
                  AmountField(
                    key: const Key('transfer-amount'),
                    controller: _amountController,
                    currency: currency,
                    label: '转账金额',
                    enabled: _from != null && !_submitting,
                    validator: (value) => validateAmountText(value, currency),
                    onChanged: (_) {
                      if (_error.isNotEmpty) {
                        setState(() => _error = '');
                      }
                    },
                  ),
                  const SizedBox(height: 12),
                  InfoNote(
                    message: _from == null
                        ? '请选择付款钱包后输入金额。'
                        : '将从 ${_from!.currency} 钱包转出，仅支持转入同币种钱包。',
                  ),
                  if (_error.isNotEmpty) ...[
                    const SizedBox(height: 14),
                    ErrorBanner(message: _error),
                  ],
                  const SizedBox(height: 20),
                  PrimaryButton(
                    key: const Key('transfer-submit'),
                    label: '确认转账',
                    loading: _submitting,
                    loadingLabel: '提交中…',
                    onPressed: _from == null ? null : _submit,
                  ),
                ],
              ),
            ),
          ),
          const SizedBox(height: 14),
          const InfoNote(
            message: '大额转账、首次收款或近 24 小时累计金额较高时，风控可能将转账转入人工审核；审核结果会自动更新到详情页。',
          ),
          const SizedBox(height: 8),
          TextButton(
            onPressed: _submitting
                ? null
                : () => Navigator.of(context).push(
                      MaterialPageRoute<void>(
                          builder: (_) => const _WalletIdHint()),
                    ),
            child:
                Text('如何获取收款钱包 ID？', style: TextStyle(color: scheme.primary)),
          ),
        ],
      ),
    );
  }
}

class _WalletIdHint extends StatelessWidget {
  const _WalletIdHint();

  @override
  Widget build(BuildContext context) {
    return Scaffold(
      appBar: AppBar(title: const Text('获取钱包 ID')),
      body: Padding(
        padding: const EdgeInsets.all(20),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            const Text(
              '收款方钱包 ID 是一个 UUID，可通过以下方式获取：',
              style: TextStyle(fontSize: 14, fontWeight: FontWeight.w600),
            ),
            const SizedBox(height: 12),
            const InfoNote(
                message: '让对方打开「钱包」→ 进入对应币种钱包 → 点击「复制钱包 ID」，然后把复制的内容发给你。'),
            const SizedBox(height: 10),
            const InfoNote(message: '若对方还没有钱包，需要先在对应币种开通。网关暂未提供按邮箱查找钱包的接口。'),
          ],
        ),
      ),
    );
  }
}
