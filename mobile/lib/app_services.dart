import 'package:flutter/widgets.dart';

import 'core/api/api_client.dart';
import 'core/config.dart';
import 'core/localization/locale_controller.dart';
import 'features/fx/fx_history_tracker.dart';
import 'features/fx/fx_repository.dart';
import 'features/session/session_controller.dart';
import 'features/transfer/transfer_repository.dart';
import 'features/transfer/transfer_tracker.dart';
import 'features/wallet/wallet_registry.dart';
import 'features/wallet/wallet_repository.dart';

class AppServices {
  const AppServices({
    required this.config,
    required this.api,
    required this.session,
    required this.walletRepository,
    required this.walletRegistry,
    required this.transferRepository,
    required this.transferTracker,
    required this.fxRepository,
    required this.fxHistoryTracker,
    required this.localeController,
  });

  final AppConfig config;
  final ApiClient api;
  final SessionController session;
  final WalletRepository walletRepository;
  final WalletRegistry walletRegistry;
  final TransferRepository transferRepository;
  final TransferTracker transferTracker;
  final FxRepository fxRepository;
  final FxHistoryTracker fxHistoryTracker;
  final LocaleController localeController;
}

class AppScope extends InheritedWidget {
  const AppScope({super.key, required this.services, required super.child});

  final AppServices services;

  static AppServices of(BuildContext context) {
    final scope = context.dependOnInheritedWidgetOfExactType<AppScope>();
    assert(scope != null, 'AppScope is missing above this widget');
    return scope!.services;
  }

  @override
  bool updateShouldNotify(covariant AppScope oldWidget) =>
      !identical(oldWidget.services, services);
}
