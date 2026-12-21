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
import '../../core/widgets/focus_ornaments.dart';
import '../../core/widgets/info_note.dart';
import '../../core/widgets/primary_button.dart';
import '../../theme.dart';
import 'models.dart';

class DepositSheet extends StatefulWidget {
  const DepositSheet({super.key, required this.wallet});

  final Wallet wallet;

  @override
  State<DepositSheet> createState() => _DepositSheetState();
}

class _DepositSheetState extends State<DepositSheet> {
  final GlobalKey<FormState> _formKey = GlobalKey<FormState>();
  final TextEditingController _amountController = TextEditingController();

  bool _submitting = false;
  String _error = '';
  String? _pendingKey;
  int? _pendingAmountMinor;

  @override
  void dispose() {
    _amountController.dispose();
    super.dispose();
  }

  Future<void> _submit() async {
    if (_submitting) return;
    if (!(_formKey.currentState?.validate() ?? false)) return;
    final Money amount;
    try {
      amount = parseMoneyInput(_amountController.text, widget.wallet.currency);
    } on FormatException {
      return;
    }
    if (_pendingKey == null || _pendingAmountMinor != amount.amountMinor) {
      _pendingKey = newIdempotencyKey();
      _pendingAmountMinor = amount.amountMinor;
    }
    final services = AppScope.of(context);
    final navigator = Navigator.of(context);
    setState(() {
      _submitting = true;
      _error = '';
    });
    try {
      final receipt = await services.walletRepository.deposit(
        walletId: widget.wallet.id,
        amount: amount,
        idempotencyKey: _pendingKey!,
      );
      if (!mounted) return;
      navigator.pop(receipt);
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
            .t('充值失败，请稍后重试', 'Deposit failed; please try again');
        _submitting = false;
      });
    }
  }

  @override
  Widget build(BuildContext context) {
    final currency = widget.wallet.currency;
    return Padding(
      padding: EdgeInsets.fromLTRB(
          20, 12, 20, 20 + MediaQuery.viewInsetsOf(context).bottom),
      child: SingleChildScrollView(
        child: Form(
          key: _formKey,
          child: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              Center(
                child: Container(
                  width: 44,
                  height: 4,
                  decoration: BoxDecoration(
                    color: FocusColors.lineStrong,
                    borderRadius: BorderRadius.circular(FocusRadii.pill),
                  ),
                ),
              ),
              const SizedBox(height: 16),
              Row(
                children: [
                  Expanded(
                    child: Text(
                      context.tr('充值', 'Deposit'),
                      style: Theme.of(context).textTheme.headlineMedium,
                    ),
                  ),
                  SoftIconButton(
                    tooltip: context.tr('关闭', 'Close'),
                    onPressed:
                        _submitting ? null : () => Navigator.of(context).pop(),
                    icon: Icons.close_rounded,
                  ),
                ],
              ),
              Text(
                context.tr('充值到 $currency 钱包 · ${shortId(widget.wallet.id)}',
                    'Deposit to $currency wallet · ${shortId(widget.wallet.id)}'),
                style: Theme.of(context).textTheme.bodyMedium,
              ),
              const SizedBox(height: 16),
              AppCard(
                padding: const EdgeInsets.all(18),
                borderRadius: 24,
                shadow: FocusShadows.subtle,
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.stretch,
                  children: [
                    AmountField(
                      key: const Key('deposit-amount'),
                      controller: _amountController,
                      currency: currency,
                      label: context.tr('充值金额', 'Deposit amount'),
                      validator: (value) => validateAmountText(value, currency),
                      enabled: !_submitting,
                      onChanged: (_) {
                        if (_error.isNotEmpty) {
                          setState(() => _error = '');
                        }
                      },
                    ),
                    const SizedBox(height: 12),
                    InfoNote(
                      message: context.tr(
                          '单笔金额上限为 100,000,000 个最小货币单位。相同金额的重试会复用幂等键，避免重复入账。',
                          'Maximum 100,000,000 minor units per deposit. Retrying the same amount reuses the idempotency key.'),
                    ),
                  ],
                ),
              ),
              if (_error.isNotEmpty) ...[
                const SizedBox(height: 14),
                ErrorBanner(message: _error),
              ],
              const SizedBox(height: 20),
              PrimaryButton(
                key: const Key('deposit-submit'),
                label: context.tr('确认充值', 'Confirm deposit'),
                loading: _submitting,
                loadingLabel: context.tr('充值中…', 'Depositing…'),
                onPressed: _submit,
              ),
            ],
          ),
        ),
      ),
    );
  }
}
