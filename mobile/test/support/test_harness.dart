import 'package:flutter/widgets.dart';
import 'package:payments_mobile/app.dart';
import 'package:payments_mobile/app_services.dart';
import 'package:payments_mobile/bootstrap.dart';
import 'package:payments_mobile/core/config.dart';
import 'package:payments_mobile/core/storage/key_value_store.dart';

import 'fake_gateway.dart';

class TestHarness {
  TestHarness() {
    services = buildServices(
      config: AppConfig(apiBaseUrl: Uri.parse('http://gateway.test:8080')),
      store: store,
      httpClient: gateway.client,
    );
    app = PaymentsApp(services: services);
  }

  final MemoryKeyValueStore store = MemoryKeyValueStore();
  final FakeGateway gateway = FakeGateway();
  late final AppServices services;
  late final Widget app;
}
