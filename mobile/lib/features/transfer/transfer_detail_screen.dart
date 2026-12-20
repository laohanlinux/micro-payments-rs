import 'dart:async';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../../app_services.dart';
import '../../core/api/api_exception.dart';
import '../../core/format.dart';
import '../../core/localization/app_strings.dart';
import '../../core/money.dart';
import '../../core/widgets/app_card.dart';
import '../../core/widgets/error_banner.dart';
import '../../core/widgets/focus_ornaments.dart';
import '../../core/widgets/info_note.dart';
import '../../core/widgets/primary_button.dart';
import '../../core/widgets/transfer_state_chip.dart';
import '../../theme.dart';
import 'models.dart';

class TransferDetailScreen extends StatefulWidget {
  const TransferDetailScreen({
    super.key,
    required this.transferId,
    this.initial,
  });

  final String transferId;
  final Transfer? initial;

  @override
  State<TransferDetailScreen> createState() => _TransferDetailScreenState();
}

class _TransferDetailScreenState extends State<TransferDetailScreen> {
  bool _started = false;
  Transfer? _transfer;
  bool _loading = false;
  String _error = '';
  Timer? _pollTimer;

  @override
  void initState() {
    super.initState();
    _transfer = widget.initial;
    _loading = widget.initial == null;
  }

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    if (_started) return;
    _started = true;
    _fetch();
  }

  @override
  void dispose() {
    _pollTimer?.cancel();
    super.dispose();
  }

  Future<void> _fetch() async {
    final services = AppScope.of(context);
    try {
      final transfer =
          await services.transferRepository.fetch(widget.transferId);
      if (!mounted) return;
      setState(() {
        _transfer = transfer;
        _loading = false;
        _error = '';
      });
      _syncPolling();
    } on ApiException catch (error) {
      if (!mounted) return;
      setState(() {
        _loading = false;
        _error = error.displayMessage;
      });
      _syncPolling();
    } catch (_) {
      if (!mounted) return;
      setState(() {
        _loading = false;
        _error =
            AppStrings.current.t('转账状态加载失败', 'Failed to load transfer status');
      });
      _syncPolling();
    }
  }

  void _syncPolling() {
    final active = _transfer != null && !_transfer!.state.isFinal;
    if (active) {
      _pollTimer ??= Timer.periodic(const Duration(seconds: 4), (_) {
        if (mounted) {
          _fetch();
        }
      });
    } else {
      _pollTimer?.cancel();
      _pollTimer = null;
    }
  }

  Future<void> _copy(String value, String label) async {
    final messenger = ScaffoldMessenger.of(context);
    await Clipboard.setData(ClipboardData(text: value));
    if (!mounted) return;
    messenger.showSnackBar(SnackBar(
        content: Text(AppStrings.current.t('$label 已复制', '$label copied'))));
  }

  @override
  Widget build(BuildContext context) {
    final transfer = _transfer;
    return Scaffold(
      appBar: AppBar(
        title: Text(context.tr('转账详情', 'Transfer details')),
        actions: [
          SoftIconButton(
            tooltip: context.tr('刷新', 'Refresh'),
            onPressed: _fetch,
            icon: Icons.refresh_rounded,
          ),
          const SizedBox(width: 20),
        ],
      ),
      body: RefreshIndicator(
        onRefresh: _fetch,
        child: ListView(
          physics: const AlwaysScrollableScrollPhysics(),
          padding: const EdgeInsets.fromLTRB(20, 6, 20, 32),
          children: [
            if (_loading)
              const Padding(
                padding: EdgeInsets.symmetric(vertical: 80),
                child: Center(child: CircularProgressIndicator()),
              )
            else if (transfer == null) ...[
              if (_error.isNotEmpty) ErrorBanner(message: _error),
              const SizedBox(height: 16),
              PrimaryButton(
                  label: context.tr('重新加载', 'Reload'), onPressed: _fetch),
            ] else ...[
              AppCard(
                padding: const EdgeInsets.all(22),
                child: Column(
                  children: [
                    Row(
                      children: [
                        TransferStateChip(state: transfer.state),
                        const Spacer(),
                        IconBubble(
                          icon: transfer.state.isFinal
                              ? Icons.check_circle_rounded
                              : Icons.autorenew_rounded,
                          size: 36,
                          background: transfer.state.isFinal
                              ? FocusColors.greenWash
                              : FocusColors.skyWash,
                          foreground: transfer.state.isFinal
                              ? FocusColors.greenDeep
                              : FocusColors.skyDeep,
                        ),
                      ],
                    ),
                    const SizedBox(height: 18),
                    Text(
                      formatMoney(transfer.money),
                      style: const TextStyle(
                        fontFamily: kFocusFontFamily,
                        fontFamilyFallback: kFocusFontFallback,
                        fontSize: 36,
                        fontWeight: FontWeight.w800,
                        height: 1.1,
                        letterSpacing: -0.7,
                        color: FocusColors.ink,
                        fontFeatures: [FontFeature.tabularFigures()],
                      ),
                    ),
                    const SizedBox(height: 8),
                    Text(
                      transfer.state.description,
                      textAlign: TextAlign.center,
                      style: Theme.of(context).textTheme.bodyMedium,
                    ),
                    if (!transfer.state.isFinal) ...[
                      const SizedBox(height: 12),
                      Container(
                        padding: const EdgeInsets.symmetric(
                            horizontal: 12, vertical: 6),
                        decoration: BoxDecoration(
                          color: FocusColors.skyWash,
                          borderRadius: BorderRadius.circular(FocusRadii.pill),
                        ),
                        child: Row(
                          mainAxisSize: MainAxisSize.min,
                          children: [
                            const Icon(Icons.sync_rounded,
                                size: 14, color: FocusColors.skyDeep),
                            const SizedBox(width: 6),
                            Flexible(
                              child: Text(
                                context.tr('状态每 4 秒自动刷新，也可下拉刷新',
                                    'Refreshes every 4 seconds; pull to refresh too'),
                                style: const TextStyle(
                                  fontFamily: kFocusFontFamily,
                                  fontFamilyFallback: kFocusFontFallback,
                                  fontSize: 11,
                                  fontWeight: FontWeight.w600,
                                  color: FocusColors.skyDeep,
                                ),
                              ),
                            ),
                          ],
                        ),
                      ),
                    ],
                    const SizedBox(height: 16),
                    const DashedDivider(height: 12),
                    const SizedBox(height: 8),
                    RouteLine(
                      height: 26,
                      color: FocusColors.lineStrong,
                      endColor: transfer.state.isFinal
                          ? FocusColors.greenDeep
                          : FocusColors.accent,
                    ),
                    Row(
                      children: [
                        Expanded(
                          child: Text(
                            shortId(transfer.fromWalletId),
                            maxLines: 1,
                            overflow: TextOverflow.ellipsis,
                            style: Theme.of(context).textTheme.bodySmall,
                          ),
                        ),
                        const Padding(
                          padding: EdgeInsets.symmetric(horizontal: 8),
                          child: Icon(Icons.arrow_forward_rounded,
                              size: 13, color: FocusColors.inkFaint),
                        ),
                        Expanded(
                          child: Text(
                            shortId(transfer.toWalletId),
                            maxLines: 1,
                            overflow: TextOverflow.ellipsis,
                            textAlign: TextAlign.right,
                            style: Theme.of(context).textTheme.bodySmall,
                          ),
                        ),
                      ],
                    ),
                  ],
                ),
              ),
              if (_error.isNotEmpty) ...[
                const SizedBox(height: 12),
                ErrorBanner(message: _error),
              ],
              if (transfer.failureReason.isNotEmpty) ...[
                const SizedBox(height: 12),
                Container(
                  padding: const EdgeInsets.all(14),
                  decoration: BoxDecoration(
                    color: FocusColors.errorWash,
                    borderRadius: BorderRadius.circular(20),
                    border: Border.all(color: FocusColors.error.withAlpha(45)),
                  ),
                  child: Row(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      const Icon(Icons.error_outline_rounded,
                          color: FocusColors.error, size: 20),
                      const SizedBox(width: 9),
                      Expanded(
                        child: Column(
                          crossAxisAlignment: CrossAxisAlignment.start,
                          children: [
                            Text(
                              context.tr('失败原因', 'Failure reason'),
                              style: const TextStyle(
                                fontFamily: kFocusFontFamily,
                                fontFamilyFallback: kFocusFontFallback,
                                fontSize: 13,
                                fontWeight: FontWeight.w800,
                                color: FocusColors.error,
                              ),
                            ),
                            const SizedBox(height: 2),
                            Text(
                              transfer.failureReason,
                              style: const TextStyle(
                                fontFamily: kFocusFontFamily,
                                fontFamilyFallback: kFocusFontFallback,
                                fontSize: 12,
                                fontWeight: FontWeight.w600,
                                color: FocusColors.error,
                                height: 1.4,
                              ),
                            ),
                          ],
                        ),
                      ),
                    ],
                  ),
                ),
              ],
              const SizedBox(height: 14),
              AppCard(
                padding:
                    const EdgeInsets.symmetric(horizontal: 16, vertical: 6),
                child: Column(
                  children: [
                    _DetailRow(
                      label: context.tr('转账编号', 'Transfer ID'),
                      value: transfer.id,
                      onCopy: () =>
                          _copy(transfer.id, context.tr('转账编号', 'Transfer ID')),
                    ),
                    const Divider(height: 1),
                    _DetailRow(
                      label: context.tr('付款钱包', 'Payer wallet'),
                      value: shortId(transfer.fromWalletId),
                      trailing: IconButton(
                        tooltip:
                            context.tr('复制付款钱包 ID', 'Copy payer wallet ID'),
                        icon: const Icon(Icons.copy_outlined, size: 16),
                        onPressed: () => _copy(transfer.fromWalletId,
                            context.tr('付款钱包 ID', 'Payer wallet ID')),
                      ),
                    ),
                    const Divider(height: 1),
                    _DetailRow(
                      label: context.tr('收款钱包', 'Recipient wallet'),
                      value: shortId(transfer.toWalletId),
                      trailing: IconButton(
                        tooltip:
                            context.tr('复制收款钱包 ID', 'Copy recipient wallet ID'),
                        icon: const Icon(Icons.copy_outlined, size: 16),
                        onPressed: () => _copy(transfer.toWalletId,
                            context.tr('收款钱包 ID', 'Recipient wallet ID')),
                      ),
                    ),
                    const Divider(height: 1),
                    _DetailRow(
                        label: context.tr('创建时间', 'Created'),
                        value: formatDateTime(transfer.createdAt)),
                    const Divider(height: 1),
                    _DetailRow(
                        label: context.tr('更新时间', 'Updated'),
                        value: formatDateTime(transfer.updatedAt)),
                  ],
                ),
              ),
              const SizedBox(height: 14),
              InfoNote(
                message: context.tr(
                    '转账在服务端按 Saga 推进：先冻结付款资金，再由收款或审核结果完成入账或退回。相同请求重试会复用幂等键。',
                    'Transfers follow a server-side saga: funds are held first, then credited or returned after review. Retries reuse the idempotency key.'),
              ),
            ],
          ],
        ),
      ),
    );
  }
}

class _DetailRow extends StatelessWidget {
  const _DetailRow(
      {required this.label, required this.value, this.onCopy, this.trailing});

  final String label;
  final String value;
  final VoidCallback? onCopy;
  final Widget? trailing;

  @override
  Widget build(BuildContext context) {
    return Padding(
      padding: const EdgeInsets.symmetric(vertical: 12),
      child: Row(
        children: [
          SizedBox(
            width: 78,
            child: Text(
              label,
              style: const TextStyle(
                fontFamily: kFocusFontFamily,
                fontFamilyFallback: kFocusFontFallback,
                fontSize: 12,
                fontWeight: FontWeight.w600,
                color: FocusColors.inkMuted,
              ),
            ),
          ),
          Expanded(
            child: Text(
              value,
              maxLines: 1,
              overflow: TextOverflow.ellipsis,
              style: const TextStyle(
                fontFamily: kFocusFontFamily,
                fontFamilyFallback: kFocusFontFallback,
                fontSize: 13,
                fontWeight: FontWeight.w700,
                color: FocusColors.ink,
              ),
            ),
          ),
          if (trailing != null)
            trailing!
          else if (onCopy != null)
            IconButton(
              tooltip: context.tr('复制', 'Copy'),
              icon: const Icon(Icons.copy_outlined, size: 16),
              onPressed: onCopy,
            ),
        ],
      ),
    );
  }
}
