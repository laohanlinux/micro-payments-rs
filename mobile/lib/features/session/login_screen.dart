import 'package:flutter/material.dart';

import '../../app_services.dart';
import '../../core/api/api_exception.dart';
import '../../core/localization/app_strings.dart';
import '../../core/widgets/app_card.dart';
import '../../core/widgets/error_banner.dart';
import '../../core/widgets/focus_ornaments.dart';
import '../../core/widgets/primary_button.dart';
import '../../theme.dart';
import 'brand_header.dart';
import 'register_screen.dart';

class LoginScreen extends StatefulWidget {
  const LoginScreen({super.key});

  @override
  State<LoginScreen> createState() => _LoginScreenState();
}

class _LoginScreenState extends State<LoginScreen> {
  final GlobalKey<FormState> _formKey = GlobalKey<FormState>();
  final TextEditingController _emailController = TextEditingController();
  final TextEditingController _passwordController = TextEditingController();

  bool _obscure = true;
  bool _submitting = false;
  String _error = '';

  @override
  void dispose() {
    _emailController.dispose();
    _passwordController.dispose();
    super.dispose();
  }

  String? _validateEmail(String? value) {
    final text = (value ?? '').trim();
    if (text.isEmpty) return AppStrings.current.t('请输入邮箱', 'Enter your email');
    if (!RegExp(r'^[^@\s]+@[^@\s]+\.[^@\s]+$').hasMatch(text)) {
      return AppStrings.current.t('邮箱格式不正确', 'Invalid email address');
    }
    return null;
  }

  Future<void> _submit() async {
    if (_submitting) return;
    if (!(_formKey.currentState?.validate() ?? false)) return;
    final session = AppScope.of(context).session;
    setState(() {
      _submitting = true;
      _error = '';
    });
    try {
      await session.login(
        email: _emailController.text,
        password: _passwordController.text,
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
            .t('登录失败，请稍后重试', 'Sign-in failed; please try again');
        _submitting = false;
      });
    }
  }

  void _openRegister() {
    Navigator.of(context).push(
      MaterialPageRoute<void>(builder: (_) => const RegisterScreen()),
    );
  }

  @override
  Widget build(BuildContext context) {
    final compact = MediaQuery.sizeOf(context).height < 720;
    return Scaffold(
      body: SafeArea(
        child: Center(
          child: SingleChildScrollView(
            padding: const EdgeInsets.fromLTRB(20, 20, 20, 28),
            child: ConstrainedBox(
              constraints: const BoxConstraints(maxWidth: 460),
              child: Form(
                key: _formKey,
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.stretch,
                  children: [
                    BrandHeader(
                      subtitle: context.tr('多币种钱包 · 转账 · 实时兑换',
                          'Multi-currency wallets · Transfers · Live FX'),
                    ),
                    if (!compact) ...[
                      const SizedBox(height: 14),
                      Wrap(
                        alignment: WrapAlignment.center,
                        spacing: 8,
                        runSpacing: 8,
                        children: [
                          FeaturePill(
                            icon: Icons.account_balance_wallet_rounded,
                            label: context.tr('多币种钱包', 'Wallets'),
                            iconColor: FocusColors.skyDeep,
                            iconBackground: FocusColors.skyWash,
                          ),
                          FeaturePill(
                            icon: Icons.swap_horiz_rounded,
                            label: context.tr('安心转账', 'Transfers'),
                            iconColor: FocusColors.accentDeep,
                            iconBackground: FocusColors.accentWash,
                          ),
                          FeaturePill(
                            icon: Icons.currency_exchange_rounded,
                            label: context.tr('实时汇率', 'Live FX'),
                            iconColor: FocusColors.greenDeep,
                            iconBackground: FocusColors.greenWash,
                          ),
                        ],
                      ),
                    ],
                    SizedBox(height: compact ? 10 : 18),
                    AppCard(
                      padding: EdgeInsets.all(compact ? 20 : 22),
                      child: Column(
                        crossAxisAlignment: CrossAxisAlignment.stretch,
                        children: [
                          Text(
                            context.tr('欢迎回来', 'Welcome back'),
                            style: Theme.of(context).textTheme.headlineMedium,
                          ),
                          const SizedBox(height: 4),
                          Text(
                            context.tr('登录以管理你的钱包与资金',
                                'Sign in to manage your wallets and funds'),
                            style: Theme.of(context).textTheme.bodyMedium,
                          ),
                          const SizedBox(height: 14),
                          TextFormField(
                            key: const Key('login-email'),
                            controller: _emailController,
                            autovalidateMode:
                                AutovalidateMode.onUserInteraction,
                            keyboardType: TextInputType.emailAddress,
                            textInputAction: TextInputAction.next,
                            autofillHints: const [AutofillHints.email],
                            decoration: InputDecoration(
                              labelText: context.tr('邮箱', 'Email'),
                              hintText: 'alice@example.com',
                              prefixIcon:
                                  const Icon(Icons.mail_outline_rounded),
                            ),
                            validator: _validateEmail,
                          ),
                          const SizedBox(height: 14),
                          TextFormField(
                            key: const Key('login-password'),
                            controller: _passwordController,
                            autovalidateMode:
                                AutovalidateMode.onUserInteraction,
                            obscureText: _obscure,
                            textInputAction: TextInputAction.done,
                            autofillHints: const [AutofillHints.password],
                            onFieldSubmitted: (_) => _submit(),
                            decoration: InputDecoration(
                              labelText: context.tr('密码', 'Password'),
                              prefixIcon:
                                  const Icon(Icons.lock_outline_rounded),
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
                            validator: (value) =>
                                (value == null || value.isEmpty)
                                    ? context.tr('请输入密码', 'Enter your password')
                                    : null,
                          ),
                          if (_error.isNotEmpty) ...[
                            const SizedBox(height: 14),
                            ErrorBanner(message: _error),
                          ],
                          const SizedBox(height: 14),
                          PrimaryButton(
                            key: const Key('login-submit'),
                            label: context.tr('登录', 'Sign in'),
                            loading: _submitting,
                            loadingLabel: context.tr('登录中…', 'Signing in…'),
                            onPressed: _submit,
                          ),
                        ],
                      ),
                    ),
                    const SizedBox(height: 6),
                    Wrap(
                      alignment: WrapAlignment.center,
                      crossAxisAlignment: WrapCrossAlignment.center,
                      children: [
                        Text(
                          context.tr('还没有账户？', "Don't have an account?"),
                          style: Theme.of(context).textTheme.bodyMedium,
                        ),
                        TextButton(
                          key: const Key('go-register'),
                          onPressed: _submitting ? null : _openRegister,
                          child: Text(context.tr('立即注册', 'Sign up')),
                        ),
                      ],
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
