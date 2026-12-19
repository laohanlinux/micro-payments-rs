import 'package:flutter/foundation.dart';

import '../../core/api/api_exception.dart';
import '../../core/api/token_store.dart';
import 'auth_repository.dart';
import 'user.dart';

enum SessionStatus { restoring, signedOut, signedIn }

class SessionController extends ChangeNotifier {
  SessionController({
    required AuthRepository auth,
    required TokenStore tokenStore,
  })  : _auth = auth,
        _tokenStore = tokenStore;

  final AuthRepository _auth;
  final TokenStore _tokenStore;

  SessionStatus _status = SessionStatus.restoring;
  User? _user;

  SessionStatus get status => _status;
  User? get user => _user;

  Future<void> restore() async {
    _status = SessionStatus.restoring;
    notifyListeners();
    final tokens = await _tokenStore.load();
    if (tokens == null) {
      _user = null;
      _status = SessionStatus.signedOut;
      notifyListeners();
      return;
    }
    try {
      final user = await _auth.me();
      _user = user;
      _status = SessionStatus.signedIn;
    } on ApiException {
      _user = null;
      _status = SessionStatus.signedOut;
    } catch (_) {
      _user = null;
      _status = SessionStatus.signedOut;
    }
    notifyListeners();
  }

  Future<void> login({required String email, required String password}) async {
    final user = await _auth.login(email: email, password: password);
    _user = user;
    _status = SessionStatus.signedIn;
    notifyListeners();
  }

  Future<void> registerAndLogin({
    required String email,
    required String password,
  }) async {
    await _auth.register(email: email, password: password);
    await login(email: email, password: password);
  }

  Future<void> logout() async {
    await _auth.logout();
    _user = null;
    _status = SessionStatus.signedOut;
    notifyListeners();
  }

  Future<void> handleSessionExpired() async {
    if (_status == SessionStatus.signedOut) return;
    _user = null;
    _status = SessionStatus.signedOut;
    notifyListeners();
  }
}
