import '../../core/api/api_client.dart';
import 'models.dart';

class FxRepository {
  FxRepository(this._api);

  final ApiClient _api;

  Future<FxQuote> quote({
    required String from,
    required String to,
    required int sellAmountMinor,
    required int buyAmountMinor,
  }) async {
    final json = await _api.postJson(
      '/v1/fx/quotes',
      body: {
        'from': from,
        'to': to,
        'sell_amount': sellAmountMinor,
        'buy_amount': buyAmountMinor,
      },
    );
    return FxQuote.fromJson(json);
  }

  Future<FxQuote> convert({
    required String quoteId,
    required String idempotencyKey,
  }) async {
    final json = await _api.postJson(
      '/v1/fx/conversions',
      body: {'quote_id': quoteId},
      idempotencyKey: idempotencyKey,
    );
    return FxQuote.fromJson(json);
  }

  Future<FxConversionPage> listConversions({
    String cursor = '',
    int limit = 20,
  }) async {
    final json = await _api.getJson(
      '/v1/fx/conversions',
      query: {'cursor': cursor, 'limit': '$limit'},
    );
    return FxConversionPage.fromJson(json);
  }
}
