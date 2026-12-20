import 'dart:async';

import 'package:flutter/material.dart';

import '../../app_services.dart';
import '../../core/api/api_exception.dart';
import '../../core/format.dart';
import '../../core/idempotency.dart';
import '../../core/localization/app_strings.dart';
import '../../core/money.dart';
import '../../core/widgets/amount_field.dart';
import '../../core/widgets/app_card.dart';
import '../../core/widgets/error_banner.dart';
import '../../core/widgets/focus_ornaments.dart';
import '../../core/widgets/info_note.dart';
import '../../core/widgets/primary_button.dart';
import '../../theme.dart';
import '../wallet/wallet_registry.dart';
import 'fx_history_list.dart';
import 'models.dart';

enum FxSide { sell, buy }

class FxScreen extends StatefulWidget {
  const FxScreen({super.key, this.onOpenWallets});

  final VoidCallback? onOpenWallets;

  @override
  State<FxScreen> createState() => _FxScreenState();
}

class _FxScreenState extends State<FxScreen> {
  final GlobalKey<FormState> _formKey = GlobalKey<FormState>();
  final TextEditingController _amountController = TextEditingController();

  bool _started = false;
  WalletRegistry? _registry;
  List<String> _availableCurrencies = const [];
  bool _currenciesLoading = true;

  String _from = 'USD';
  String _to = 'EUR';
  FxSide _side = FxSide.sell;

  FxQuote? _quote;
  bool _quoteLoading = false;
  bool _convertLoading = false;
  String _error = '';
  String? _convertKey;
  Timer? _countdownTimer;

  List<FxConversion> _history = const [];
  bool _historyLoading = true;
  bool _historyLoadingMore = false;
  String _historyNextCursor = '';
  String _historyError = '';

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    if (_started) return;
    _started = true;
    _registry = AppScope.of(context).walletRegistry;
    _registry!.addListener(_handleWalletsChanged);
    _loadAvailableCurrencies();
    _loadHistory();
  }

  @override
  void dispose() {
    _countdownTimer?.cancel();
    _registry?.removeListener(_handleWalletsChanged);
    _amountController.dispose();
    super.dispose();
  }

  void _handleWalletsChanged() {
    _loadAvailableCurrencies();
  }

  Future<void> _loadAvailableCurrencies() async {
    final services = AppScope.of(context);
    final user = services.session.user;
    if (user == null) {
      if (mounted) {
        setState(() {
          _availableCurrencies = const [];
          _currenciesLoading = false;
        });
      }
      return;
    }
    try {
      final wallets = await services.walletRegistry.walletsFor(user.id);
      if (!mounted) return;
      final currencies =
          wallets.map((wallet) => wallet.currency).toSet().toList()..sort();
      setState(() {
        _availableCurrencies = currencies;
        _currenciesLoading = false;
        if (currencies.isNotEmpty) {
          final nextFrom =
              currencies.contains(_from) ? _from : currencies.first;
          final String nextTo;
          if (currencies.length >= 2) {
            nextTo = currencies.contains(_to) && _to != nextFrom
                ? _to
                : currencies.firstWhere((currency) => currency != nextFrom);
          } else {
            nextTo = currencies.first;
          }
          if (nextFrom != _from || nextTo != _to) {
            _from = nextFrom;
            _to = nextTo;
            _clearQuoteState();
          }
        }
      });
    } catch (_) {
      if (!mounted) return;
      setState(() {
        _availableCurrencies = const [];
        _currenciesLoading = false;
      });
    }
  }

  bool get _canConvert => _availableCurrencies.length >= 2;

  bool get _interactive => _canConvert && !_quoteLoading && !_convertLoading;

  List<String> get _dropdownCurrencies =>
      _availableCurrencies.isNotEmpty ? _availableCurrencies : fxCurrencies;

  Future<void> _loadHistory({bool showLoading = false}) async {
    final services = AppScope.of(context);
    final user = services.session.user;
    if (user == null) {
      if (mounted) {
        setState(() {
          _history = const [];
          _historyLoading = false;
          _historyError = '';
        });
      }
      return;
    }
    if (showLoading && mounted) {
      setState(() {
        _historyLoading = true;
        _historyError = '';
      });
    }
    try {
      final page = await services.fxRepository.listConversions();
      try {
        await services.fxHistoryTracker.cache(user.id, page.conversions);
      } catch (_) {
        // The server list stays usable even if the cache cannot be written.
      }
      if (!mounted) return;
      setState(() {
        _history = page.conversions;
        _historyNextCursor = page.nextCursor;
        _historyLoading = false;
        _historyLoadingMore = false;
        _historyError = '';
      });
    } catch (_) {
      List<FxConversion> fallback;
      try {
        fallback = await services.fxHistoryTracker.historyFor(user.id);
      } catch (_) {
        fallback = _history;
      }
      if (!mounted) return;
      setState(() {
        _history = fallback;
        _historyNextCursor = '';
        _historyLoading = false;
        _historyLoadingMore = false;
        _historyError = AppStrings.current.t('兑换历史加载失败，已显示本地记录',
            'Failed to load history; showing local records');
      });
    }
  }

  Future<void> _loadMoreHistory() async {
    if (_historyLoadingMore || _historyNextCursor.isEmpty) return;
    final services = AppScope.of(context);
    final user = services.session.user;
    final messenger = ScaffoldMessenger.of(context);
    setState(() => _historyLoadingMore = true);
    try {
      final page = await services.fxRepository.listConversions(
        cursor: _historyNextCursor,
      );
      final existingIds = _history.map((record) => record.id).toSet();
      final merged = [
        ..._history,
        for (final record in page.conversions)
          if (existingIds.add(record.id)) record,
      ];
      if (user != null) {
        try {
          await services.fxHistoryTracker.cache(user.id, merged);
        } catch (_) {
          // Keep the loaded page even if the cache cannot be written.
        }
      }
      if (!mounted) return;
      setState(() {
        _history = merged;
        _historyNextCursor = page.nextCursor;
        _historyLoadingMore = false;
      });
    } catch (_) {
      if (!mounted) return;
      setState(() => _historyLoadingMore = false);
      messenger.showSnackBar(
        SnackBar(
            content: Text(AppStrings.current.t('加载更多兑换历史失败，请重试',
                'Failed to load more history; please retry'))),
      );
    }
  }

  Future<void> _recordHistory(FxQuote converted) async {
    final services = AppScope.of(context);
    final user = services.session.user;
    final transactionId = converted.transactionId;
    if (user == null || transactionId == null || transactionId.isEmpty) return;
    try {
      await services.fxHistoryTracker.add(
        user.id,
        FxConversion(
          id: transactionId,
          sell: converted.sell,
          buy: converted.buy,
          fee: converted.fee,
          rate: converted.rate,
          status: FxConversionStatus.completed,
          createdAt: DateTime.now().toUtc(),
        ),
      );
    } catch (_) {
      if (!mounted) return;
      setState(() => _historyError = AppStrings.current
          .t('兑换历史更新失败，请点击刷新重试', 'Failed to update history; refresh to retry'));
      return;
    }
    await _loadHistory();
  }

  void _clearQuoteState() {
    _countdownTimer?.cancel();
    _countdownTimer = null;
    _quote = null;
    _error = '';
    _convertKey = null;
  }

  void _swapCurrencies() {
    if (!_interactive) return;
    setState(() {
      final previousFrom = _from;
      _from = _to;
      _to = previousFrom;
      _clearQuoteState();
    });
  }

  void _startCountdown() {
    _countdownTimer?.cancel();
    _countdownTimer = Timer.periodic(const Duration(seconds: 1), (_) {
      if (!mounted) return;
      final quote = _quote;
      if (quote == null ||
          quote.isConverted ||
          quote.isExpiredAt(DateTime.now())) {
        _countdownTimer?.cancel();
        _countdownTimer = null;
      }
      setState(() {});
    });
  }

  Future<void> _requestQuote() async {
    if (!_canConvert || _quoteLoading) return;
    if (!(_formKey.currentState?.validate() ?? false)) return;
    if (_from == _to) {
      setState(() => _error = AppStrings.current
          .t('卖出与买入币种必须不同', 'Sell and buy currencies must differ'));
      return;
    }
    final inputCurrency = _side == FxSide.sell ? _from : _to;
    final Money amount;
    try {
      amount = parseMoneyInput(_amountController.text, inputCurrency);
    } on FormatException {
      return;
    }
    final services = AppScope.of(context);
    setState(() {
      _clearQuoteState();
      _quoteLoading = true;
    });
    try {
      final quote = await services.fxRepository.quote(
        from: _from,
        to: _to,
        sellAmountMinor: _side == FxSide.sell ? amount.amountMinor : 0,
        buyAmountMinor: _side == FxSide.buy ? amount.amountMinor : 0,
      );
      if (!mounted) return;
      setState(() {
        _quote = quote;
        _quoteLoading = false;
      });
      _startCountdown();
    } on ApiException catch (error) {
      if (!mounted) return;
      setState(() {
        _error = error.displayMessage;
        _quoteLoading = false;
      });
    } catch (_) {
      if (!mounted) return;
      setState(() {
        _error = AppStrings.current
            .t('获取报价失败，请稍后重试', 'Failed to get a quote; please try again');
        _quoteLoading = false;
      });
    }
  }

  Future<void> _convert() async {
    final quote = _quote;
    if (quote == null || _convertLoading || quote.isConverted) return;
    if (quote.isExpiredAt(DateTime.now())) {
      setState(() => _error = AppStrings.current
          .t('报价已过期，请重新询价', 'Quote expired; request a new one'));
      return;
    }
    final services = AppScope.of(context);
    final messenger = ScaffoldMessenger.of(context);
    final key = _convertKey ??= newIdempotencyKey();
    setState(() {
      _convertLoading = true;
      _error = '';
    });
    try {
      final converted = await services.fxRepository.convert(
        quoteId: quote.id,
        idempotencyKey: key,
      );
      if (!mounted) return;
      _countdownTimer?.cancel();
      _countdownTimer = null;
      setState(() {
        _quote = converted;
        _convertLoading = false;
      });
      messenger.showSnackBar(SnackBar(
          content: Text(AppStrings.current.t('兑换成功', 'Exchange completed'))));
      await _recordHistory(converted);
    } on ApiException catch (error) {
      if (!mounted) return;
      setState(() {
        _error = error.displayMessage;
        _convertLoading = false;
      });
    } catch (_) {
      if (!mounted) return;
      setState(() {
        _error = AppStrings.current
            .t('兑换失败，请稍后重试', 'Exchange failed; please try again');
        _convertLoading = false;
      });
    }
  }

  Widget _currencyDropdown({
    required Key key,
    required String label,
    required String value,
    required bool enabled,
    required ValueChanged<String> onChanged,
  }) {
    return DropdownButtonFormField<String>(
      key: key,
      value: value,
      isDense: true,
      isExpanded: true,
      iconSize: 20,
      decoration: InputDecoration(
        labelText: label,
        contentPadding:
            const EdgeInsets.symmetric(horizontal: 12, vertical: 12),
        floatingLabelStyle: const TextStyle(
          fontFamily: kFocusFontFamily,
          fontFamilyFallback: kFocusFontFallback,
          fontSize: 12,
          fontWeight: FontWeight.w700,
          color: FocusColors.inkMuted,
        ),
      ),
      items: [
        for (final currency in _dropdownCurrencies)
          DropdownMenuItem<String>(value: currency, child: Text(currency)),
      ],
      onChanged: !enabled
          ? null
          : (next) {
              if (next == null || next == value) return;
              onChanged(next);
            },
    );
  }

  @override
  Widget build(BuildContext context) {
    final inputCurrency = _side == FxSide.sell ? _from : _to;
    final quote = _quote;
    final now = DateTime.now();
    final expired = quote != null && quote.isExpiredAt(now);
    final remaining = quote == null ? Duration.zero : quote.remainingAt(now);
    return Scaffold(
      appBar: AppBar(
        title: Text(context.tr('货币兑换', 'Currency exchange')),
        actions: [
          SoftIconButton(
            tooltip: context.tr(
                '刷新可用钱包与兑换历史', 'Refresh wallets and exchange history'),
            onPressed: () {
              _loadAvailableCurrencies();
              _loadHistory(showLoading: true);
            },
            icon: Icons.refresh_rounded,
          ),
          const SizedBox(width: 20),
        ],
      ),
      body: ListView(
        padding: const EdgeInsets.fromLTRB(20, 6, 20, 32),
        children: [
          AppCard(
            padding: const EdgeInsets.all(18),
            child: Form(
              key: _formKey,
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.stretch,
                children: [
                  Wrap(
                    crossAxisAlignment: WrapCrossAlignment.center,
                    spacing: 8,
                    runSpacing: 6,
                    children: [
                      Text(
                        context.tr('可用钱包', 'Available wallets'),
                        style: Theme.of(context).textTheme.titleSmall,
                      ),
                      if (_currenciesLoading)
                        const SizedBox(
                          width: 14,
                          height: 14,
                          child: CircularProgressIndicator(strokeWidth: 2),
                        )
                      else
                        for (final currency in _availableCurrencies)
                          CurrencyPill(currency: currency),
                    ],
                  ),
                  if (_currenciesLoading) ...[
                    const SizedBox(height: 8),
                    Text(
                      context.tr('正在读取本机钱包…', 'Loading local wallets…'),
                      style: Theme.of(context).textTheme.bodySmall,
                    ),
                  ] else if (_availableCurrencies.length < 2) ...[
                    const SizedBox(height: 8),
                    Text(
                      _availableCurrencies.isEmpty
                          ? context.tr('尚未在本机发现钱包。兑换前请先在「钱包」页开通卖出与买入币种的钱包。',
                              'No wallets found on this device. Open sell and buy currency wallets in the Wallets tab first.')
                          : context.tr('兑换需要两个不同币种的钱包，请再开通一个币种钱包。',
                              'Exchange needs two wallets in different currencies; open one more wallet.'),
                      style: const TextStyle(
                        fontFamily: kFocusFontFamily,
                        fontFamilyFallback: kFocusFontFallback,
                        fontSize: 12,
                        fontWeight: FontWeight.w600,
                        height: 1.45,
                        color: FocusColors.amberDeep,
                      ),
                    ),
                    const SizedBox(height: 8),
                    SecondaryButton(
                      key: const Key('fx-open-wallets'),
                      label: context.tr('去钱包页开通钱包', 'Open a wallet'),
                      icon: Icons.account_balance_wallet_outlined,
                      onPressed: widget.onOpenWallets,
                    ),
                  ],
                  const SizedBox(height: 12),
                  Row(
                    children: [
                      Expanded(
                        child: _currencyDropdown(
                          key: const Key('fx-from'),
                          label: context.tr('卖出币种', 'Sell currency'),
                          value: _from,
                          enabled: _interactive,
                          onChanged: (next) {
                            setState(() {
                              _from = next;
                              if (_to == next) {
                                _to = _dropdownCurrencies
                                    .firstWhere((currency) => currency != next);
                              }
                              _clearQuoteState();
                            });
                          },
                        ),
                      ),
                      Padding(
                        padding: const EdgeInsets.symmetric(horizontal: 6),
                        child: SoftIconButton(
                          key: const Key('fx-swap'),
                          tooltip: context.tr('交换币种', 'Swap currencies'),
                          onPressed: _interactive ? _swapCurrencies : null,
                          icon: Icons.swap_horiz_rounded,
                        ),
                      ),
                      Expanded(
                        child: _currencyDropdown(
                          key: const Key('fx-to'),
                          label: context.tr('买入币种', 'Buy currency'),
                          value: _to,
                          enabled: _interactive,
                          onChanged: (next) {
                            setState(() {
                              _to = next;
                              if (_from == next) {
                                _from = _dropdownCurrencies
                                    .firstWhere((currency) => currency != next);
                              }
                              _clearQuoteState();
                            });
                          },
                        ),
                      ),
                    ],
                  ),
                  const SizedBox(height: 12),
                  SegmentedButton<FxSide>(
                    key: const Key('fx-side'),
                    showSelectedIcon: false,
                    segments: [
                      ButtonSegment<FxSide>(
                          value: FxSide.sell,
                          label: Text(context.tr('卖出金额', 'Sell amount'))),
                      ButtonSegment<FxSide>(
                          value: FxSide.buy,
                          label: Text(context.tr('买入金额', 'Buy amount'))),
                    ],
                    selected: {_side},
                    onSelectionChanged: !_interactive
                        ? null
                        : (selection) {
                            final next = selection.first;
                            if (next == _side) return;
                            setState(() {
                              _side = next;
                              _clearQuoteState();
                            });
                          },
                  ),
                  const SizedBox(height: 10),
                  AmountField(
                    key: const Key('fx-amount'),
                    controller: _amountController,
                    currency: inputCurrency,
                    label: _side == FxSide.sell
                        ? context.tr('卖出金额', 'Sell amount')
                        : context.tr('买入金额', 'Buy amount'),
                    enabled: _interactive,
                    validator: (value) =>
                        validateAmountText(value, inputCurrency),
                    onChanged: (_) {
                      if (_quote != null || _error.isNotEmpty) {
                        setState(_clearQuoteState);
                      }
                    },
                  ),
                  if (_error.isNotEmpty && quote == null) ...[
                    const SizedBox(height: 12),
                    ErrorBanner(message: _error),
                  ],
                  const SizedBox(height: 14),
                  PrimaryButton(
                    key: const Key('fx-quote-submit'),
                    label: context.tr('获取报价', 'Get quote'),
                    loading: _quoteLoading,
                    loadingLabel: context.tr('询价中…', 'Quoting…'),
                    onPressed: _canConvert ? _requestQuote : null,
                  ),
                ],
              ),
            ),
          ),
          if (quote != null) ...[
            const SizedBox(height: 14),
            AppCard(
              padding: const EdgeInsets.all(18),
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.stretch,
                children: [
                  Row(
                    children: [
                      Expanded(
                        child: Text(
                          context.tr('报价详情', 'Quote details'),
                          maxLines: 1,
                          overflow: TextOverflow.ellipsis,
                          style: Theme.of(context).textTheme.titleMedium,
                        ),
                      ),
                      const SizedBox(width: 8),
                      if (quote.isConverted)
                        StampTag(
                          text: context.tr('已完成', 'Completed'),
                          foreground: FocusColors.greenDeep,
                          background: FocusColors.greenWash,
                        )
                      else if (expired)
                        StampTag(
                          text: context.tr('已过期', 'Expired'),
                          foreground: FocusColors.error,
                          background: FocusColors.errorWash,
                        )
                      else
                        StampTag(
                          text: context.tr('剩余 ${formatCountdown(remaining)}',
                              '${formatCountdown(remaining)} left'),
                          foreground: FocusColors.skyDeep,
                          background: FocusColors.skyWash,
                        ),
                    ],
                  ),
                  const SizedBox(height: 10),
                  const DashedDivider(height: 12),
                  const SizedBox(height: 6),
                  _QuoteRow(
                      label: context.tr('卖出', 'Sell'),
                      value: formatMoney(quote.sell, showCurrencyCode: true)),
                  _QuoteRow(
                      label: context.tr('买入', 'Buy'),
                      value: formatMoney(quote.buy, showCurrencyCode: true)),
                  _QuoteRow(
                      label: context.tr('手续费', 'Fee'),
                      value: formatMoney(quote.fee, showCurrencyCode: true)),
                  _QuoteRow(
                    label: context.tr('汇率', 'Rate'),
                    value:
                        '1 ${quote.sell.currency} = ${quote.rate} ${quote.buy.currency}',
                  ),
                  if (_error.isNotEmpty) ...[
                    const SizedBox(height: 10),
                    ErrorBanner(message: _error),
                  ],
                  const SizedBox(height: 8),
                  if (quote.isConverted)
                    Container(
                      padding: const EdgeInsets.all(12),
                      decoration: BoxDecoration(
                        color: FocusColors.greenWash,
                        borderRadius: BorderRadius.circular(18),
                        border: Border.all(
                            color: FocusColors.greenDeep.withAlpha(40)),
                      ),
                      child: Row(
                        children: [
                          const Icon(Icons.check_circle_rounded,
                              color: FocusColors.greenDeep, size: 20),
                          const SizedBox(width: 8),
                          Expanded(
                            child: Text(
                              context.tr(
                                  '兑换成功 · 交易号 ${shortId(quote.transactionId!)}',
                                  'Exchange completed · Tx ${shortId(quote.transactionId!)}'),
                              style: const TextStyle(
                                fontFamily: kFocusFontFamily,
                                fontFamilyFallback: kFocusFontFallback,
                                fontSize: 12,
                                fontWeight: FontWeight.w700,
                                color: FocusColors.greenDeep,
                              ),
                            ),
                          ),
                        ],
                      ),
                    )
                  else ...[
                    PrimaryButton(
                      key: const Key('fx-convert-submit'),
                      label: expired
                          ? context.tr('报价已过期', 'Quote expired')
                          : context.tr('确认兑换', 'Confirm exchange'),
                      loading: _convertLoading,
                      loadingLabel: context.tr('兑换中…', 'Exchanging…'),
                      onPressed: expired ? null : _convert,
                    ),
                    if (expired) ...[
                      const SizedBox(height: 10),
                      SecondaryButton(
                        label: context.tr('重新询价', 'Get a new quote'),
                        onPressed: _requestQuote,
                      ),
                    ],
                  ],
                ],
              ),
            ),
          ],
          const SizedBox(height: 18),
          FxHistoryList(
            records: _history,
            loading: _historyLoading,
            loadingMore: _historyLoadingMore,
            error: _historyError,
            onRetry: () => _loadHistory(showLoading: true),
            onLoadMore: _historyNextCursor.isEmpty ? null : _loadMoreHistory,
          ),
          const SizedBox(height: 14),
          InfoNote(
            message: context.tr(
                '报价由服务端按精确十进制汇率生成并在短时内有效；确认兑换时提交报价 ID 与幂等键。兑换要求已开通卖出和买入币种的钱包。兑换历史来自服务端；网络不可用时回退显示本机缓存。',
                'Quotes use exact decimal rates and expire quickly; confirming sends the quote ID and an idempotency key. Both sell and buy currency wallets are required. History comes from the server and falls back to local cache offline.'),
          ),
        ],
      ),
    );
  }
}

class _QuoteRow extends StatelessWidget {
  const _QuoteRow({required this.label, required this.value});

  final String label;
  final String value;

  @override
  Widget build(BuildContext context) {
    return Padding(
      padding: const EdgeInsets.symmetric(vertical: 6),
      child: Row(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          SizedBox(
            width: 64,
            child: Text(
              label,
              style: const TextStyle(
                fontFamily: kFocusFontFamily,
                fontFamilyFallback: kFocusFontFallback,
                fontSize: 13,
                fontWeight: FontWeight.w600,
                color: FocusColors.inkMuted,
              ),
            ),
          ),
          Expanded(
            child: Text(
              value,
              textAlign: TextAlign.right,
              style: const TextStyle(
                fontFamily: kFocusFontFamily,
                fontFamilyFallback: kFocusFontFallback,
                fontSize: 13,
                fontWeight: FontWeight.w800,
                color: FocusColors.ink,
                fontFeatures: [FontFeature.tabularFigures()],
              ),
            ),
          ),
        ],
      ),
    );
  }
}
