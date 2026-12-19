import '../../core/api/api_client.dart';
import '../../core/money.dart';
import 'models.dart';

class TransferRepository {
  TransferRepository(this._api);

  final ApiClient _api;

  Future<Transfer> create({
    required String fromWalletId,
    required String toWalletId,
    required Money amount,
    required String idempotencyKey,
  }) async {
    final json = await _api.postJson(
      '/v1/transfers',
      body: {
        'from': fromWalletId,
        'to': toWalletId,
        'amount': amount.amountMinor,
        'currency': amount.currency,
      },
      idempotencyKey: idempotencyKey,
    );
    return Transfer.fromJson(json);
  }

  Future<Transfer> fetch(String transferId) async {
    final json =
        await _api.getJson('/v1/transfers/${Uri.encodeComponent(transferId)}');
    return Transfer.fromJson(json);
  }
}
