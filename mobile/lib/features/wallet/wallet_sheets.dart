import 'package:flutter/material.dart';

import '../../app_services.dart';
import '../../core/api/api_exception.dart';
import '../../core/localization/app_strings.dart';
import '../../core/money.dart';
import '../../core/widgets/error_banner.dart';
import '../../core/widgets/info_note.dart';
import '../../core/widgets/primary_button.dart';

class CreateWalletSheet extends StatefulWidget {
  const CreateWalletSheet({super.key});

  @override
  State<CreateWalletSheet> createState() => _CreateWalletSheetState();
}

class _CreateWalletSheetState extends State<CreateWalletSheet> {
  String _currency = 'USD';
  bool _submitting = false;
  String _error = '';

  Future<void> _submit() async {
    if (_submitting) return;
    final services = AppScope.of(context);
    final navigator = Navigator.of(context);
    setState(() {
      _submitting = true;
      _error = '';
    });
    try {
      final wallet = await services.walletRepository.createWallet(_currency);
      if (!mounted) return;
      navigator.pop(wallet);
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
            .t('开通钱包失败，请稍后重试', 'Failed to open wallet; please try again');
        _submitting = false;
      });
    }
  }

  @override
  Widget build(BuildContext context) {
    final scheme = Theme.of(context).colorScheme;
    return Padding(
      padding: EdgeInsets.fromLTRB(
          20, 12, 20, 20 + MediaQuery.viewInsetsOf(context).bottom),
      child: SingleChildScrollView(
        child: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            Center(
              child: Container(
                width: 40,
                height: 4,
                decoration: BoxDecoration(
                  color: scheme.outlineVariant,
                  borderRadius: BorderRadius.circular(2),
                ),
              ),
            ),
            const SizedBox(height: 16),
            Row(
              children: [
                Expanded(
                  child: Text(
                    context.tr('开通钱包', 'Open wallet'),
                    style: const TextStyle(
                        fontSize: 20, fontWeight: FontWeight.w700),
                  ),
                ),
                IconButton(
                  tooltip: context.tr('关闭', 'Close'),
                  onPressed:
                      _submitting ? null : () => Navigator.of(context).pop(),
                  icon: const Icon(Icons.close),
                ),
              ],
            ),
            Text(
              context.tr('选择币种，每个币种最多开通一个钱包。',
                  'Choose a currency. One wallet per currency.'),
              style: TextStyle(fontSize: 13, color: scheme.onSurfaceVariant),
            ),
            const SizedBox(height: 16),
            Wrap(
              spacing: 8,
              runSpacing: 8,
              children: [
                for (final currency in supportedCurrencies)
                  ChoiceChip(
                    key: Key('currency-$currency'),
                    label: Text(currency),
                    selected: _currency == currency,
                    onSelected: _submitting
                        ? null
                        : (selected) {
                            if (!selected) return;
                            setState(() {
                              _currency = currency;
                              _error = '';
                            });
                          },
                  ),
              ],
            ),
            if (_error.isNotEmpty) ...[
              const SizedBox(height: 14),
              ErrorBanner(message: _error),
            ],
            const SizedBox(height: 20),
            PrimaryButton(
              key: const Key('create-wallet-submit'),
              label: context.tr('开通 $_currency 钱包', 'Open $_currency wallet'),
              loading: _submitting,
              loadingLabel: context.tr('开通中…', 'Opening…'),
              onPressed: _submit,
            ),
          ],
        ),
      ),
    );
  }
}

class AdoptWalletSheet extends StatefulWidget {
  const AdoptWalletSheet({super.key});

  @override
  State<AdoptWalletSheet> createState() => _AdoptWalletSheetState();
}

class _AdoptWalletSheetState extends State<AdoptWalletSheet> {
  final GlobalKey<FormState> _formKey = GlobalKey<FormState>();
  final TextEditingController _controller = TextEditingController();

  bool _submitting = false;
  String _error = '';

  @override
  void dispose() {
    _controller.dispose();
    super.dispose();
  }

  Future<void> _submit() async {
    if (_submitting) return;
    if (!(_formKey.currentState?.validate() ?? false)) return;
    final services = AppScope.of(context);
    final navigator = Navigator.of(context);
    setState(() {
      _submitting = true;
      _error = '';
    });
    try {
      final wallet =
          await services.walletRepository.getWallet(_controller.text.trim());
      if (!mounted) return;
      navigator.pop(wallet);
    } on ApiException catch (error) {
      if (!mounted) return;
      setState(() {
        _error = error.statusCode == 404
            ? AppStrings.current.t('未找到该钱包，或它不属于当前账户',
                'Wallet not found, or it does not belong to this account')
            : error.displayMessage;
        _submitting = false;
      });
    } catch (_) {
      if (!mounted) return;
      setState(() {
        _error = AppStrings.current
            .t('关联钱包失败，请稍后重试', 'Failed to link wallet; please try again');
        _submitting = false;
      });
    }
  }

  @override
  Widget build(BuildContext context) {
    final scheme = Theme.of(context).colorScheme;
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
                  width: 40,
                  height: 4,
                  decoration: BoxDecoration(
                    color: scheme.outlineVariant,
                    borderRadius: BorderRadius.circular(2),
                  ),
                ),
              ),
              const SizedBox(height: 16),
              Row(
                children: [
                  Expanded(
                    child: Text(
                      context.tr('关联已有钱包', 'Link existing wallet'),
                      style: const TextStyle(
                          fontSize: 20, fontWeight: FontWeight.w700),
                    ),
                  ),
                  IconButton(
                    tooltip: context.tr('关闭', 'Close'),
                    onPressed:
                        _submitting ? null : () => Navigator.of(context).pop(),
                    icon: const Icon(Icons.close),
                  ),
                ],
              ),
              Text(
                context.tr('输入在另一台设备创建的钱包 ID，服务端会校验归属。',
                    'Enter a wallet ID created on another device; ownership is verified by the server.'),
                style: TextStyle(fontSize: 13, color: scheme.onSurfaceVariant),
              ),
              const SizedBox(height: 16),
              TextFormField(
                key: const Key('adopt-wallet-input'),
                controller: _controller,
                autovalidateMode: AutovalidateMode.onUserInteraction,
                textInputAction: TextInputAction.done,
                onFieldSubmitted: (_) => _submit(),
                decoration: InputDecoration(
                  labelText: context.tr('钱包 ID', 'Wallet ID'),
                  hintText: '0192f0e0-7b3a-7c4d-9e11-2a3b4c5d6e7f',
                  prefixIcon: const Icon(Icons.link),
                ),
                validator: (value) => (value == null || value.trim().isEmpty)
                    ? context.tr('请输入钱包 ID', 'Enter a wallet ID')
                    : null,
              ),
              const SizedBox(height: 12),
              InfoNote(
                  message: context.tr('网关暂未提供钱包列表接口，本应用会在本机记住已开通或关联的钱包。',
                      'The gateway has no wallet list endpoint yet, so opened or linked wallets are remembered on this device.')),
              if (_error.isNotEmpty) ...[
                const SizedBox(height: 14),
                ErrorBanner(message: _error),
              ],
              const SizedBox(height: 20),
              PrimaryButton(
                key: const Key('adopt-wallet-submit'),
                label: context.tr('关联钱包', 'Link wallet'),
                loading: _submitting,
                loadingLabel: context.tr('校验中…', 'Verifying…'),
                onPressed: _submit,
              ),
            ],
          ),
        ),
      ),
    );
  }
}
