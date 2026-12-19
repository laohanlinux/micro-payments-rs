import '../../core/api/api_client.dart';
import '../../core/api/api_exception.dart';
import '../../core/api/token_store.dart';
import 'user.dart';

class AuthRepository {
  AuthRepository({required ApiClient api, required TokenStore tokenStore})
      : _api = api,
        _tokenStore = tokenStore;

  final ApiClient _api;
  final TokenStore _tokenStore;

  Future<User> register(
      {required String email, required String password}) async {
    final json = await _api.postJson(
      '/v1/auth/register',
      authenticated: false,
      body: {'email': email.trim(), 'password': password},
    );
    return User.fromJson(json);
  }

  Future<User> login({required String email, required String password}) async {
    final json = await _api.postJson(
      '/v1/auth/login',
      authenticated: false,
      body: {'email': email.trim(), 'password': password},
    );
    await _tokenStore.save(AuthTokens.fromApiJson(json));
    return me();
  }

  Future<User> me() async {
    final json = await _api.getJson('/v1/auth/me');
    return User.fromJson(json);
  }

  Future<void> logout() async {
    try {
      final refreshToken = await _tokenStore.refreshToken();
      if (refreshToken != null && refreshToken.isNotEmpty) {
        await _api.postNoContent(
          '/v1/auth/logout',
          body: {'refresh_token': refreshToken},
        );
      }
    } on ApiException {
      // The local session still ends when the gateway is unreachable.
    } finally {
      await _tokenStore.clear();
    }
  }
}
