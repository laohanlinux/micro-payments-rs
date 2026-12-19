import 'dart:convert';

import 'package:flutter/foundation.dart';

import '../../core/storage/key_value_store.dart';
import 'models.dart';

/// Local device index of wallets per user.
///
/// The gateway exposes wallet-by-id reads but no list endpoint yet, so the app
/// remembers wallets it opened or adopted on this device.
class WalletRegistry extends ChangeNotifier {
  WalletRegistry(this._store);

  final KeyValueStore _store;
  static const String _storageKey = 'wallets.registry.v1';

  final Map<String, List<Wallet>> _walletsByUser = {};
  bool _loaded = false;

  Future<void> _ensureLoaded() async {
    if (_loaded) return;
    final raw = await _store.read(_storageKey);
    if (raw != null && raw.isNotEmpty) {
      try {
        final decoded = jsonDecode(raw);
        if (decoded is Map<String, dynamic>) {
          for (final entry in decoded.entries) {
            final value = entry.value;
            if (value is! List) continue;
            final wallets = <Wallet>[];
            for (final item in value) {
              if (item is Map<String, dynamic>) {
                try {
                  wallets.add(Wallet.fromJson(item));
                } on FormatException {
                  // Skip a corrupt cached entry; the rest stay usable.
                }
              }
            }
            _walletsByUser[entry.key] = wallets;
          }
        }
      } on FormatException {
        // Start with an empty registry if the cache is unreadable.
      }
    }
    _loaded = true;
  }

  Future<List<Wallet>> walletsFor(String userId) async {
    await _ensureLoaded();
    return List<Wallet>.unmodifiable(
        _walletsByUser[userId] ?? const <Wallet>[]);
  }

  Future<void> add(String userId, Wallet wallet) async {
    await _ensureLoaded();
    final wallets =
        List<Wallet>.from(_walletsByUser[userId] ?? const <Wallet>[]);
    wallets.removeWhere(
        (item) => item.id == wallet.id || item.currency == wallet.currency);
    wallets.add(wallet);
    wallets.sort((left, right) => left.currency.compareTo(right.currency));
    _walletsByUser[userId] = wallets;
    await _persist();
    notifyListeners();
  }

  Future<void> _persist() async {
    final encoded = <String, dynamic>{};
    for (final entry in _walletsByUser.entries) {
      encoded[entry.key] =
          entry.value.map((wallet) => wallet.toJson()).toList();
    }
    await _store.write(_storageKey, jsonEncode(encoded));
  }
}
