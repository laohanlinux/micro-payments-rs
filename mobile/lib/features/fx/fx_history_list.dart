import 'package:flutter/material.dart';

import '../../core/format.dart';
import '../../core/localization/app_strings.dart';
import '../../core/money.dart';
import '../../core/widgets/app_card.dart';
import '../../core/widgets/empty_state.dart';
import '../../core/widgets/error_banner.dart';
import '../../core/widgets/focus_ornaments.dart';
import '../../core/widgets/primary_button.dart';
import '../../theme.dart';
import 'models.dart';

class FxHistoryList extends StatelessWidget {
  const FxHistoryList({
    super.key,
    required this.records,
    required this.loading,
    required this.error,
    required this.onRetry,
    this.loadingMore = false,
    this.onLoadMore,
  });

  final List<FxConversion> records;
  final bool loading;
  final bool loadingMore;
  final String error;
  final VoidCallback onRetry;
  final VoidCallback? onLoadMore;

  @override
  Widget build(BuildContext context) {
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Row(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Expanded(
              child: Text(
                context.tr('兑换历史', 'Exchange history'),
                style: Theme.of(context).textTheme.headlineSmall,
              ),
            ),
            const SizedBox(width: 8),
            if (loading)
              const Padding(
                padding: EdgeInsets.only(top: 4),
                child: SizedBox(
                  width: 16,
                  height: 16,
                  child: CircularProgressIndicator(strokeWidth: 2),
                ),
              )
            else if (error.isEmpty)
              Padding(
                padding: const EdgeInsets.only(top: 4),
                child: Text(
                  context.tr(
                      '${records.length} 笔',
                      records.length == 1
                          ? '1 record'
                          : '${records.length} records'),
                  style: Theme.of(context).textTheme.bodySmall,
                ),
              ),
          ],
        ),
        const SizedBox(height: 10),
        if (loading)
          const Padding(
            padding: EdgeInsets.symmetric(vertical: 36),
            child: Center(child: CircularProgressIndicator()),
          )
        else ...[
          if (error.isNotEmpty) ...[
            ErrorBanner(message: error),
            const SizedBox(height: 10),
            SecondaryButton(
              key: const Key('fx-history-retry'),
              label: context.tr('重试', 'Retry'),
              icon: Icons.refresh_rounded,
              onPressed: onRetry,
            ),
            const SizedBox(height: 10),
          ],
          if (records.isNotEmpty) ...[
            for (final record in records)
              Padding(
                padding: const EdgeInsets.only(bottom: 10),
                child: _FxHistoryTile(record: record),
              ),
            if (onLoadMore != null) ...[
              const SizedBox(height: 2),
              SecondaryButton(
                key: const Key('fx-history-load-more'),
                label: loadingMore
                    ? context.tr('加载中…', 'Loading…')
                    : context.tr('加载更多', 'Load more'),
                icon: Icons.expand_more_rounded,
                onPressed: loadingMore ? null : onLoadMore,
              ),
              const SizedBox(height: 10),
            ],
          ] else if (error.isEmpty)
            EmptyState(
              icon: Icons.history_rounded,
              title: context.tr('还没有兑换记录', 'No exchange history yet'),
              message: context.tr('完成货币兑换后，兑换记录会显示在这里。',
                  'Completed exchanges will appear here.'),
            ),
        ],
      ],
    );
  }
}

class _FxHistoryTile extends StatelessWidget {
  const _FxHistoryTile({required this.record});

  final FxConversion record;

  @override
  Widget build(BuildContext context) {
    final colors = _statusColors(record.status);
    return AppCard(
      key: Key('fx-history-${record.id}'),
      padding: const EdgeInsets.all(16),
      borderRadius: 24,
      shadow: FocusShadows.subtle,
      child: Row(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          IconBubble(
            icon: Icons.currency_exchange_rounded,
            size: 40,
            background: FocusColors.skyWash,
            foreground: FocusColors.skyDeep,
          ),
          const SizedBox(width: 12),
          Expanded(
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Row(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Expanded(
                      child: Text(
                        '${formatMoney(record.sell, showCurrencyCode: true)} → '
                        '${formatMoney(record.buy, showCurrencyCode: true)}',
                        style: const TextStyle(
                          fontFamily: kFocusFontFamily,
                          fontFamilyFallback: kFocusFontFallback,
                          fontSize: 14,
                          fontWeight: FontWeight.w800,
                          color: FocusColors.ink,
                        ),
                      ),
                    ),
                    const SizedBox(width: 8),
                    StampTag(
                      text: record.status.label,
                      foreground: colors.$2,
                      background: colors.$1,
                    ),
                  ],
                ),
                const SizedBox(height: 6),
                Text(
                  context.tr(
                      '汇率 1 ${record.sell.currency} = ${record.rate} ${record.buy.currency}',
                      'Rate 1 ${record.sell.currency} = ${record.rate} ${record.buy.currency}'),
                  style: Theme.of(context).textTheme.bodySmall,
                ),
                const SizedBox(height: 2),
                Text(
                  context.tr(
                      '手续费 ${formatMoney(record.fee, showCurrencyCode: true)}',
                      'Fee ${formatMoney(record.fee, showCurrencyCode: true)}'),
                  style: Theme.of(context).textTheme.bodySmall,
                ),
                const SizedBox(height: 2),
                Text(
                  context.tr(
                      '${formatDateTime(record.createdAt)} · 交易号 ${shortId(record.id)}',
                      '${formatDateTime(record.createdAt)} · Tx ${shortId(record.id)}'),
                  style: Theme.of(context).textTheme.bodySmall,
                ),
              ],
            ),
          ),
        ],
      ),
    );
  }

  static (Color, Color) _statusColors(FxConversionStatus status) {
    switch (status) {
      case FxConversionStatus.pending:
        return (FocusColors.skyWash, FocusColors.skyDeep);
      case FxConversionStatus.completed:
        return (FocusColors.greenWash, FocusColors.greenDeep);
      case FxConversionStatus.failed:
        return (FocusColors.errorWash, FocusColors.error);
      case FxConversionStatus.unknown:
        return (FocusColors.surface, FocusColors.inkMuted);
    }
  }
}
