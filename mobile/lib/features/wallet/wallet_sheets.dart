import 'package:flutter/material.dart';

import '../../app_services.dart';
import '../../core/api/api_exception.dart';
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
        _error = '开通钱包失败，请稍后重试';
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
                const Expanded(
                  child: Text(
                    '开通钱包',
                    style: TextStyle(fontSize: 20, fontWeight: FontWeight.w700),
                  ),
                ),
                IconButton(
                  tooltip: '关闭',
                  onPressed:
                      _submitting ? null : () => Navigator.of(context).pop(),
                  icon: const Icon(Icons.close),
                ),
              ],
            ),
            Text(
              '选择币种，每个币种最多开通一个钱包。',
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
              label: '开通 $_currency 钱包',
              loading: _submitting,
              loadingLabel: '开通中…',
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
        _error =
            error.statusCode == 404 ? '未找到该钱包，或它不属于当前账户' : error.displayMessage;
        _submitting = false;
      });
    } catch (_) {
      if (!mounted) return;
      setState(() {
        _error = '关联钱包失败，请稍后重试';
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
                  const Expanded(
                    child: Text(
                      '关联已有钱包',
                      style:
                          TextStyle(fontSize: 20, fontWeight: FontWeight.w700),
                    ),
                  ),
                  IconButton(
                    tooltip: '关闭',
                    onPressed:
                        _submitting ? null : () => Navigator.of(context).pop(),
                    icon: const Icon(Icons.close),
                  ),
                ],
              ),
              Text(
                '输入在另一台设备创建的钱包 ID，服务端会校验归属。',
                style: TextStyle(fontSize: 13, color: scheme.onSurfaceVariant),
              ),
              const SizedBox(height: 16),
              TextFormField(
                key: const Key('adopt-wallet-input'),
                controller: _controller,
                textInputAction: TextInputAction.done,
                onFieldSubmitted: (_) => _submit(),
                decoration: const InputDecoration(
                  labelText: '钱包 ID',
                  hintText: '例如 0192f0e0-7b3a-7c4d-9e11-2a3b4c5d6e7f',
                  prefixIcon: Icon(Icons.link),
                ),
                validator: (value) =>
                    (value == null || value.trim().isEmpty) ? '请输入钱包 ID' : null,
              ),
              const SizedBox(height: 12),
              const InfoNote(message: '网关暂未提供钱包列表接口，本应用会在本机记住已开通或关联的钱包。'),
              if (_error.isNotEmpty) ...[
                const SizedBox(height: 14),
                ErrorBanner(message: _error),
              ],
              const SizedBox(height: 20),
              PrimaryButton(
                key: const Key('adopt-wallet-submit'),
                label: '关联钱包',
                loading: _submitting,
                loadingLabel: '校验中…',
                onPressed: _submit,
              ),
            ],
          ),
        ),
      ),
    );
  }
}
