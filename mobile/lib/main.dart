import 'package:flutter/material.dart';

import 'app.dart';
import 'bootstrap.dart';
import 'core/config.dart';
import 'core/storage/key_value_store.dart';

void main() {
  WidgetsFlutterBinding.ensureInitialized();
  final config = AppConfig.fromEnvironment();
  final store = SecureKeyValueStore();
  runApp(PaymentsApp(services: buildServices(config: config, store: store)));
}
