import 'dart:io';

class AppConfig {
  const AppConfig({required this.apiBaseUrl});

  final Uri apiBaseUrl;

  static const String _configuredBaseUrl =
      String.fromEnvironment('API_BASE_URL');

  factory AppConfig.fromEnvironment() {
    final raw = _configuredBaseUrl.trim();
    final value = raw.isEmpty
        ? (Platform.isAndroid
            ? 'http://10.0.2.2:8080'
            : 'http://localhost:8080')
        : raw;
    final uri = Uri.tryParse(value);
    if (uri == null || !uri.hasScheme || uri.host.isEmpty) {
      throw FormatException('API_BASE_URL must be an absolute URL: $value');
    }
    return AppConfig(apiBaseUrl: uri);
  }
}
