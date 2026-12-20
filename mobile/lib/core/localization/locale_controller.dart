import 'package:flutter/widgets.dart';

import '../storage/key_value_store.dart';

enum AppLanguage { system, zh, en }

/// Persists the user's language choice: follow the system, Chinese, or English.
class LocaleController extends ChangeNotifier {
  LocaleController(this._store);

  final KeyValueStore _store;
  static const String _storageKey = 'app.language.v1';

  AppLanguage _preference = AppLanguage.system;
  bool _loaded = false;

  AppLanguage get preference => _preference;

  Future<void> load() async {
    if (_loaded) return;
    try {
      final raw = await _store.read(_storageKey);
      for (final value in AppLanguage.values) {
        if (value.name == raw) {
          _preference = value;
          break;
        }
      }
    } catch (_) {
      // Keep the system default if the stored preference is unreadable.
    }
    _loaded = true;
    notifyListeners();
  }

  Future<void> setPreference(AppLanguage preference) async {
    if (_preference == preference) return;
    _preference = preference;
    notifyListeners();
    try {
      await _store.write(_storageKey, preference.name);
    } catch (_) {
      // The in-memory choice still applies for this session.
    }
  }

  Locale resolve(Locale systemLocale) {
    switch (_preference) {
      case AppLanguage.zh:
        return const Locale('zh');
      case AppLanguage.en:
        return const Locale('en');
      case AppLanguage.system:
        return systemLocale.languageCode == 'zh'
            ? const Locale('zh')
            : const Locale('en');
    }
  }
}
