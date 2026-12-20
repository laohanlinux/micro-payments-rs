import 'package:flutter/foundation.dart';
import 'package:flutter/widgets.dart';

/// Lightweight zh/en strings for the consumer app.
///
/// Widgets read strings through [AppStrings.of] so they rebuild when the
/// locale changes. Pure code (models, validators, error mapping) uses
/// [AppStrings.current], kept in sync by the root app widget.
class AppStrings {
  const AppStrings(this.locale);

  final Locale locale;

  static AppStrings current = const AppStrings(Locale('zh'));

  static const LocalizationsDelegate<AppStrings> delegate =
      _AppStringsDelegate();

  static AppStrings of(BuildContext context) =>
      Localizations.of<AppStrings>(context, AppStrings) ?? current;

  bool get isEnglish => locale.languageCode == 'en';

  String t(String zh, String en) => isEnglish ? en : zh;
}

class _AppStringsDelegate extends LocalizationsDelegate<AppStrings> {
  const _AppStringsDelegate();

  @override
  bool isSupported(Locale locale) =>
      locale.languageCode == 'zh' || locale.languageCode == 'en';

  @override
  Future<AppStrings> load(Locale locale) =>
      SynchronousFuture<AppStrings>(AppStrings(locale));

  @override
  bool shouldReload(_AppStringsDelegate old) => false;
}

extension AppStringsContext on BuildContext {
  AppStrings get strings => AppStrings.of(this);

  String tr(String zh, String en) => AppStrings.of(this).t(zh, en);
}
