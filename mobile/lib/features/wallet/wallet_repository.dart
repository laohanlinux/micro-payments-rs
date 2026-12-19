import '../../core/api/api_client.dart';
import '../../core/format.dart';
import '../../core/json_helpers.dart';
import '../../core/money.dart';
import 'models.dart';

class WalletRepository {
  WalletRepository(this._api);

  final ApiClient _api;

  Future<Wallet> createWallet(String currency) async {
    final json =
        await _api.postJson('/v1/wallets', body: {'currency': currency});
    return Wallet.fromJson(json);
  }

  Future<Wallet> getWallet(String walletId) async {
    final json =
        await _api.getJson('/v1/wallets/${Uri.encodeComponent(walletId)}');
    return Wallet.fromJson(json);
  }

  Future<Money> getBalance(String walletId) async {
    final json = await _api
        .getJson('/v1/wallets/${Uri.encodeComponent(walletId)}/balance');
    final balance = Money.fromJson(json['balance']);
    return balance;
  }

  Future<DepositReceipt> deposit({
    required String walletId,
    required Money amount,
    required String idempotencyKey,
  }) async {
    final json = await _api.postJson(
      '/v1/wallets/${Uri.encodeComponent(walletId)}/deposits',
      body: amount.toJson(),
      idempotencyKey: idempotencyKey,
    );
    return DepositReceipt.fromJson(json);
  }

  Future<EntryPage> listEntries({
    required String walletId,
    String cursor = '',
    int limit = 20,
  }) async {
    final json = await _api.getJson(
      '/v1/wallets/${Uri.encodeComponent(walletId)}/entries',
      query: {'cursor': cursor, 'limit': '$limit'},
    );
    final rawEntries = json['entries'];
    if (rawEntries is! List) {
      throw const FormatException('entries must be a list');
    }
    final entries = <WalletEntry>[];
    for (final item in rawEntries) {
      entries.add(WalletEntry.fromJson(requireObject(item, 'entry')));
    }
    return EntryPage(
      entries: entries,
      nextCursor: optionalString(json, 'next_cursor'),
    );
  }

  Future<String> statementCsv({
    required String walletId,
    required DateTime from,
    required DateTime to,
  }) {
    return _api.getText(
      '/v1/wallets/${Uri.encodeComponent(walletId)}/statement.csv',
      query: {'from': formatDate(from), 'to': formatDate(to)},
      timeout: const Duration(seconds: 60),
    );
  }
}
