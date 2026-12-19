import 'dart:convert';

import 'package:flutter/foundation.dart';

import '../../core/storage/key_value_store.dart';
import 'demo_fx_history.dart';
import 'models.dart';

/// Conversion history cached on this device, per user.
///
/// The FX page loads history from `GET /v1/fx/conversions` and stores the
/// latest copy here with [cache]. Conversions submitted on this device are
/// also added with [add]. When the request fails, [historyFor] serves the
/// cache; before the first successful sync it seeds with [demoFxHistory].
class FxHistoryTracker extends ChangeNotifier {
  FxHistoryTracker(this._store);

  final KeyValueStore _store;
  static const String _storageKey = 'fx.history.v1';
  static const int _maxRecords = 50;

  final Map<String, List<FxConversion>> _recordsByUser = {};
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
            final records = <FxConversion>[];
            for (final item in value) {
              if (item is Map<String, dynamic>) {
                try {
                  records.add(FxConversion.fromJson(item));
                } on FormatException {
                  // Skip a corrupt cached entry; the rest stay usable.
                }
              }
            }
            _recordsByUser[entry.key] = records;
          }
        }
      } on FormatException {
        // Start from the demo seed if the cache is unreadable.
      }
    }
    _loaded = true;
  }

  Future<List<FxConversion>> historyFor(String userId) async {
    await _ensureLoaded();
    final stored = _recordsByUser[userId];
    return List<FxConversion>.unmodifiable(stored ?? demoFxHistory);
  }

  Future<void> add(String userId, FxConversion record) async {
    await _ensureLoaded();
    final records = List<FxConversion>.from(
      _recordsByUser[userId] ?? demoFxHistory,
    );
    records.removeWhere((item) => item.id == record.id);
    records.insert(0, record);
    if (records.length > _maxRecords) {
      records.removeRange(_maxRecords, records.length);
    }
    _recordsByUser[userId] = records;
    await _store.write(_storageKey, jsonEncode(_recordsByUser));
    notifyListeners();
  }

  /// Replaces the cached history with the newest page from the server.
  Future<void> cache(String userId, List<FxConversion> records) async {
    await _ensureLoaded();
    _recordsByUser[userId] = records.take(_maxRecords).toList(growable: false);
    await _store.write(_storageKey, jsonEncode(_recordsByUser));
    notifyListeners();
  }
}
