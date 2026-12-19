import 'dart:convert';

import 'package:flutter/foundation.dart';

import '../../core/storage/key_value_store.dart';

/// Transfer IDs created on this device, newest first.
///
/// Storage reasons from the gateway: there is no list-transfers endpoint, and
/// `GetTransfer` only accepts one ID at a time.
class TransferTracker extends ChangeNotifier {
  TransferTracker(this._store);

  final KeyValueStore _store;
  static const String _storageKey = 'transfers.tracked.v1';
  static const int _maxTracked = 50;

  final Map<String, List<String>> _idsByUser = {};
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
            final ids = <String>[];
            for (final item in value) {
              if (item is String) ids.add(item);
            }
            _idsByUser[entry.key] = ids;
          }
        }
      } on FormatException {
        // Start with an empty tracker if the cache is unreadable.
      }
    }
    _loaded = true;
  }

  Future<List<String>> idsFor(String userId) async {
    await _ensureLoaded();
    return List<String>.unmodifiable(_idsByUser[userId] ?? const <String>[]);
  }

  Future<void> add(String userId, String transferId) async {
    await _ensureLoaded();
    final ids = List<String>.from(_idsByUser[userId] ?? const <String>[]);
    ids.remove(transferId);
    ids.insert(0, transferId);
    if (ids.length > _maxTracked) {
      ids.removeRange(_maxTracked, ids.length);
    }
    _idsByUser[userId] = ids;
    await _store.write(_storageKey, jsonEncode(_idsByUser));
    notifyListeners();
  }
}
