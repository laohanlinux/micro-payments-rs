import 'package:http/http.dart' as http;

import 'app_services.dart';
import 'core/api/api_client.dart';
import 'core/api/token_store.dart';
import 'core/config.dart';
import 'core/localization/locale_controller.dart';
import 'core/storage/key_value_store.dart';
import 'features/fx/fx_history_tracker.dart';
import 'features/fx/fx_repository.dart';
import 'features/session/auth_repository.dart';
import 'features/session/session_controller.dart';
import 'features/transfer/transfer_repository.dart';
import 'features/transfer/transfer_tracker.dart';
import 'features/wallet/wallet_registry.dart';
import 'features/wallet/wallet_repository.dart';

AppServices buildServices({
  required AppConfig config,
  required KeyValueStore store,
  http.Client? httpClient,
}) {
  final tokenStore = TokenStore(store);
  late final SessionController session;
  final api = ApiClient(
    baseUrl: config.apiBaseUrl,
    httpClient: httpClient ?? http.Client(),
    tokenStore: tokenStore,
    onSessionExpired: () async => session.handleSessionExpired(),
  );
  session = SessionController(
    auth: AuthRepository(api: api, tokenStore: tokenStore),
    tokenStore: tokenStore,
  );
  return AppServices(
    config: config,
    api: api,
    session: session,
    walletRepository: WalletRepository(api),
    walletRegistry: WalletRegistry(store),
    transferRepository: TransferRepository(api),
    transferTracker: TransferTracker(store),
    fxRepository: FxRepository(api),
    fxHistoryTracker: FxHistoryTracker(store),
    localeController: LocaleController(store),
  );
}
