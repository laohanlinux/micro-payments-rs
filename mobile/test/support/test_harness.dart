import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:payments_mobile/app.dart';
import 'package:payments_mobile/app_services.dart';
import 'package:payments_mobile/bootstrap.dart';
import 'package:payments_mobile/core/config.dart';
import 'package:payments_mobile/core/storage/key_value_store.dart';

import 'fake_gateway.dart';

class TestHarness {
  TestHarness({MemoryKeyValueStore? store})
      : store = store ?? MemoryKeyValueStore() {
    services = buildServices(
      config: AppConfig(apiBaseUrl: Uri.parse('http://gateway.test:8080')),
      store: this.store,
      httpClient: gateway.client,
    );
    app = PaymentsApp(key: UniqueKey(), services: services);
  }

  final MemoryKeyValueStore store;
  final FakeGateway gateway = FakeGateway();
  late final AppServices services;
  late final Widget app;
}

Future<void> tapBackButton(WidgetTester tester) async {
  final backButton = find.byType(BackButton);
  expect(backButton, findsOneWidget);
  await tester.tap(backButton);
}
