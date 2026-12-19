import 'dart:async';

import 'package:flutter/material.dart';

import 'app_services.dart';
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

class _PaymentsAppState extends State<PaymentsApp> {
  @override
  void initState() {
    super.initState();
    unawaited(widget.services.session.restore());
  }

  @override
  Widget build(BuildContext context) {
    return AppScope(
      services: widget.services,
      child: MaterialApp(
        title: '微付钱包',
        debugShowCheckedModeBanner: false,
        theme: buildAppTheme(),
        home: const _RootGate(),
      ),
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
