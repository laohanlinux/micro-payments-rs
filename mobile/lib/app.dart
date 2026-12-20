import 'dart:async';

import 'package:flutter/material.dart';
import 'package:flutter_localizations/flutter_localizations.dart';

import 'app_services.dart';
import 'core/localization/app_strings.dart';
import 'features/home_shell.dart';
import 'features/session/login_screen.dart';
import 'features/session/session_controller.dart';
import 'features/session/splash_screen.dart';
import 'theme.dart';

class PaymentsApp extends StatefulWidget {
  const PaymentsApp({super.key, required this.services});

  final AppServices services;

  @override
  State<PaymentsApp> createState() => _PaymentsAppState();
}

class _PaymentsAppState extends State<PaymentsApp> with WidgetsBindingObserver {
  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addObserver(this);
    unawaited(widget.services.session.restore());
    unawaited(widget.services.localeController.load());
  }

  @override
  void dispose() {
    WidgetsBinding.instance.removeObserver(this);
    super.dispose();
  }

  @override
  void didChangeLocales(List<Locale>? locales) {
    if (mounted) {
      setState(() {});
    }
  }

  @override
  Widget build(BuildContext context) {
    return ListenableBuilder(
      listenable: widget.services.localeController,
      builder: (context, _) {
        final locale = widget.services.localeController
            .resolve(WidgetsBinding.instance.platformDispatcher.locale);
        final strings = AppStrings(locale);
        AppStrings.current = strings;
        return AppScope(
          services: widget.services,
          child: MaterialApp(
            title: strings.t('微付钱包', 'Micro Pay'),
            debugShowCheckedModeBanner: false,
            theme: buildAppTheme(),
            locale: locale,
            supportedLocales: const [Locale('zh'), Locale('en')],
            localizationsDelegates: const [
              AppStrings.delegate,
              GlobalMaterialLocalizations.delegate,
              GlobalWidgetsLocalizations.delegate,
              GlobalCupertinoLocalizations.delegate,
            ],
            home: const _RootGate(),
          ),
        );
      },
    );
  }
}

class _RootGate extends StatelessWidget {
  const _RootGate();

  @override
  Widget build(BuildContext context) {
    final session = AppScope.of(context).session;
    return ListenableBuilder(
      listenable: session,
      builder: (context, _) {
        switch (session.status) {
          case SessionStatus.restoring:
            return const SplashScreen();
          case SessionStatus.signedOut:
            return const LoginScreen();
          case SessionStatus.signedIn:
            return const HomeShell();
        }
      },
    );
  }
}
