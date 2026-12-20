import 'package:flutter/material.dart';

import '../../app_services.dart';
import '../../core/localization/app_strings.dart';
import '../../core/api/api_exception.dart';
import '../../core/widgets/app_card.dart';
import '../../core/widgets/error_banner.dart';
import '../../core/widgets/info_note.dart';
import '../../core/widgets/primary_button.dart';
import 'brand_header.dart';

class RegisterScreen extends StatefulWidget {
  const RegisterScreen({super.key});

  @override
  State<RegisterScreen> createState() => _RegisterScreenState();
}

class _RegisterScreenState extends State<RegisterScreen> {
  final GlobalKey<FormState> _formKey = GlobalKey<FormState>();
  final TextEditingController _emailController = TextEditingController();
  final TextEditingController _passwordController = TextEditingController();
  final TextEditingController _confirmController = TextEditingController();

  bool _obscure = true;
  bool _submitting = false;
  String _error = '';

  @override
  void dispose() {
    _emailController.dispose();
    _passwordController.dispose();
    _confirmController.dispose();
    super.dispose();
  }

  String? _validateEmail(String? value) {
    final text = (value ?? '').trim();
    if (text.isEmpty) return AppStrings.current.t('请输入邮箱', 'Enter your email');
    if (text.length > 254) {
      return AppStrings.current.t('邮箱过长', 'Email is too long');
    }
    if (!RegExp(r'^[^@\s]+@[^@\s]+\.[^@\s]+$').hasMatch(text)) {
      return AppStrings.current.t('邮箱格式不正确', 'Invalid email address');
    }
    return null;
  }

  String? _validatePassword(String? value) {
    final text = value ?? '';
    final length = text.runes.length;
    if (length < 12 || length > 128) {
      return AppStrings.current
          .t('密码长度需为 12–128 个字符', 'Password must be 12–128 characters');
    }
    return null;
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
      await services.session.registerAndLogin(
        email: _emailController.text,
        password: _passwordController.text,
      );
      if (!mounted) return;
      navigator.popUntil((route) => route.isFirst);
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
            .t('注册失败，请稍后重试', 'Registration failed; please try again');
        _submitting = false;
      });
    }
  }

  @override
  Widget build(BuildContext context) {
    final scheme = Theme.of(context).colorScheme;
    return Scaffold(
      appBar: AppBar(title: Text(context.tr('注册账户', 'Create account'))),
      body: SafeArea(
        child: Center(
          child: SingleChildScrollView(
            padding: const EdgeInsets.fromLTRB(24, 8, 24, 24),
            child: ConstrainedBox(
              constraints: const BoxConstraints(maxWidth: 460),
              child: Form(
                key: _formKey,
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.stretch,
                  children: [
                    BrandHeader(
                        subtitle: context.tr('创建账户后即可开通多币种钱包',
                            'Create an account to open multi-currency wallets')),
                    const SizedBox(height: 28),
                    AppCard(
                      padding: const EdgeInsets.all(20),
                      child: Column(
                        crossAxisAlignment: CrossAxisAlignment.stretch,
                        children: [
                          TextFormField(
                            key: const Key('register-email'),
                            controller: _emailController,
                            autovalidateMode:
                                AutovalidateMode.onUserInteraction,
                            keyboardType: TextInputType.emailAddress,
                            textInputAction: TextInputAction.next,
                            autofillHints: const [AutofillHints.email],
                            decoration: InputDecoration(
                              labelText: context.tr('邮箱', 'Email'),
                              hintText: 'alice@example.com',
                              prefixIcon: const Icon(Icons.mail_outline),
                            ),
                            validator: _validateEmail,
                          ),
                          const SizedBox(height: 14),
                          TextFormField(
                            key: const Key('register-password'),
                            controller: _passwordController,
                            autovalidateMode:
                                AutovalidateMode.onUserInteraction,
                            obscureText: _obscure,
                            textInputAction: TextInputAction.next,
                            autofillHints: const [AutofillHints.newPassword],
                            decoration: InputDecoration(
                              labelText: context.tr('密码', 'Password'),
                              helperText:
                                  context.tr('12–128 个字符', '12–128 characters'),
                              prefixIcon: const Icon(Icons.lock_outline),
                              suffixIcon: IconButton(
                                tooltip: _obscure
                                    ? context.tr('显示密码', 'Show password')
                                    : context.tr('隐藏密码', 'Hide password'),
                                onPressed: () =>
                                    setState(() => _obscure = !_obscure),
                                icon: Icon(
                                  _obscure
                                      ? Icons.visibility_outlined
                                      : Icons.visibility_off_outlined,
                                ),
                              ),
                            ),
                            validator: _validatePassword,
                          ),
                          const SizedBox(height: 14),
                          TextFormField(
                            key: const Key('register-confirm'),
                            controller: _confirmController,
                            autovalidateMode:
                                AutovalidateMode.onUserInteraction,
                            obscureText: _obscure,
                            textInputAction: TextInputAction.done,
                            onFieldSubmitted: (_) => _submit(),
                            decoration: InputDecoration(
                              labelText: context.tr('确认密码', 'Confirm password'),
                              prefixIcon: const Icon(Icons.lock_reset_outlined),
                            ),
                            validator: (value) {
                              if (value != _passwordController.text) {
                                return context.tr(
                                    '两次输入的密码不一致', 'Passwords do not match');
                              }
                              return null;
                            },
                          ),
                          if (_error.isNotEmpty) ...[
                            const SizedBox(height: 14),
                            ErrorBanner(message: _error),
                          ],
                          const SizedBox(height: 20),
                          PrimaryButton(
                            key: const Key('register-submit'),
                            label: context.tr('注册并登录', 'Sign up and sign in'),
                            loading: _submitting,
                            loadingLabel: context.tr('注册中…', 'Signing up…'),
                            onPressed: _submit,
                          ),
                        ],
                      ),
                    ),
                    const SizedBox(height: 16),
                    InfoNote(
                      message: context.tr(
                          '注册成功后会自动登录并轮换刷新令牌。当前连接：${AppScope.of(context).config.apiBaseUrl}',
                          'You will be signed in automatically after registration. Server: ${AppScope.of(context).config.apiBaseUrl}'),
                    ),
                    const SizedBox(height: 8),
                    TextButton(
                      onPressed: _submitting
                          ? null
                          : () => Navigator.of(context).pop(),
                      child: Text(
                          context.tr(
                              '已有账户？返回登录', 'Already have an account? Sign in'),
                          style: TextStyle(color: scheme.primary)),
                    ),
                  ],
                ),
              ),
            ),
          ),
        ),
      ),
    );
  }
}
