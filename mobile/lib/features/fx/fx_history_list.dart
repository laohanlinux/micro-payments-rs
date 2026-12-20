import 'package:flutter/material.dart';

import '../../core/format.dart';
import '../../core/localization/app_strings.dart';
import '../../core/money.dart';
import '../../core/widgets/app_card.dart';
import '../../core/widgets/empty_state.dart';
import '../../core/widgets/error_banner.dart';
import '../../core/widgets/primary_button.dart';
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
    final scheme = Theme.of(context).colorScheme;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Row(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Expanded(
              child: Text(
                context.tr('兑换历史', 'Exchange history'),
                style:
                    const TextStyle(fontSize: 17, fontWeight: FontWeight.w700),
              ),
            ),
            const SizedBox(width: 8),
            if (loading)
              SizedBox(
                width: 16,
                height: 16,
                child: CircularProgressIndicator(
                    strokeWidth: 2, color: scheme.primary),
              )
            else if (error.isEmpty)
              Text(
                context.tr(
                    '${records.length} 笔',
                    records.length == 1
                        ? '1 record'
                        : '${records.length} records'),
                style: TextStyle(fontSize: 12, color: scheme.onSurfaceVariant),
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
              icon: Icons.refresh,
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
                icon: Icons.expand_more,
                onPressed: loadingMore ? null : onLoadMore,
              ),
              const SizedBox(height: 10),
            ],
          ] else if (error.isEmpty)
            EmptyState(
              icon: Icons.history,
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
    final scheme = Theme.of(context).colorScheme;
    final colors = _statusColors(record.status);
    return AppCard(
      key: Key('fx-history-${record.id}'),
      padding: const EdgeInsets.all(16),
      child: Row(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Container(
            width: 38,
            height: 38,
            decoration: BoxDecoration(
              color: colors.$1,
              shape: BoxShape.circle,
            ),
            child: Icon(Icons.currency_exchange, size: 18, color: colors.$2),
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
                            fontSize: 14, fontWeight: FontWeight.w800),
                      ),
                    ),
                    const SizedBox(width: 8),
                    Container(
                      padding: const EdgeInsets.symmetric(
                          horizontal: 10, vertical: 4),
                      decoration: BoxDecoration(
                        color: colors.$1,
                        borderRadius: BorderRadius.circular(999),
                      ),
                      child: Text(
                        record.status.label,
                        style: TextStyle(
                          color: colors.$2,
                          fontSize: 11,
                          fontWeight: FontWeight.w700,
                        ),
                      ),
                    ),
                  ],
                ),
                const SizedBox(height: 6),
                Text(
                  context.tr(
                      '汇率 1 ${record.sell.currency} = ${record.rate} ${record.buy.currency}',
                      'Rate 1 ${record.sell.currency} = ${record.rate} ${record.buy.currency}'),
                  style:
                      TextStyle(fontSize: 12, color: scheme.onSurfaceVariant),
                ),
                const SizedBox(height: 2),
                Text(
                  context.tr(
                      '手续费 ${formatMoney(record.fee, showCurrencyCode: true)}',
                      'Fee ${formatMoney(record.fee, showCurrencyCode: true)}'),
                  style:
                      TextStyle(fontSize: 12, color: scheme.onSurfaceVariant),
                ),
                const SizedBox(height: 2),
                Text(
                  context.tr(
                      '${formatDateTime(record.createdAt)} · 交易号 ${shortId(record.id)}',
                      '${formatDateTime(record.createdAt)} · Tx ${shortId(record.id)}'),
                  style:
                      TextStyle(fontSize: 11, color: scheme.onSurfaceVariant),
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
        return (const Color(0xFFE8F1FF), const Color(0xFF2358E8));
      case FxConversionStatus.completed:
        return (const Color(0xFFE7F6EC), const Color(0xFF15803D));
      case FxConversionStatus.failed:
        return (const Color(0xFFFDECEC), const Color(0xFFB91C1C));
      case FxConversionStatus.unknown:
        return (const Color(0xFFF1F5F9), const Color(0xFF64748B));
    }
  }
}
