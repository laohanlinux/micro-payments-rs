import 'dart:async';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../../app_services.dart';
import '../../core/api/api_exception.dart';
import '../../core/format.dart';
import '../../core/money.dart';
import '../../core/widgets/app_card.dart';
import '../../core/widgets/error_banner.dart';
import '../../core/widgets/info_note.dart';
import '../../core/widgets/primary_button.dart';
import '../../core/widgets/transfer_state_chip.dart';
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
        _error = '转账状态加载失败';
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
    messenger.showSnackBar(SnackBar(content: Text('$label已复制')));
  }

  @override
  Widget build(BuildContext context) {
    final scheme = Theme.of(context).colorScheme;
    final transfer = _transfer;
    return Scaffold(
      appBar: AppBar(
        title: const Text('转账详情'),
        actions: [
          IconButton(
            tooltip: '刷新',
            onPressed: _fetch,
            icon: const Icon(Icons.refresh),
          ),
        ],
      ),
      body: RefreshIndicator(
        onRefresh: _fetch,
        child: ListView(
          physics: const AlwaysScrollableScrollPhysics(),
          padding: const EdgeInsets.fromLTRB(16, 4, 16, 28),
          children: [
            if (_loading)
              const Padding(
                padding: EdgeInsets.symmetric(vertical: 80),
                child: Center(child: CircularProgressIndicator()),
              )
            else if (transfer == null) ...[
              if (_error.isNotEmpty) ErrorBanner(message: _error),
              const SizedBox(height: 16),
              PrimaryButton(label: '重新加载', onPressed: _fetch),
            ] else ...[
              AppCard(
                padding: const EdgeInsets.all(22),
                child: Column(
                  children: [
                    Row(
                      children: [
                        TransferStateChip(state: transfer.state),
                        const Spacer(),
                        if (transfer.state.isFinal)
                          Icon(Icons.check_circle_outline,
                              color: scheme.primary)
                        else
                          Icon(Icons.autorenew,
                              size: 20, color: scheme.primary),
                      ],
                    ),
                    const SizedBox(height: 18),
                    Text(
                      formatMoney(transfer.money),
                      style: const TextStyle(
                        fontSize: 34,
                        fontWeight: FontWeight.w800,
                        letterSpacing: -0.5,
                      ),
                    ),
                    const SizedBox(height: 8),
                    Text(
                      transfer.state.description,
                      textAlign: TextAlign.center,
                      style: TextStyle(
                        fontSize: 13,
                        height: 1.45,
                        color: scheme.onSurfaceVariant,
                      ),
                    ),
                    if (!transfer.state.isFinal) ...[
                      const SizedBox(height: 12),
                      Text(
                        '状态每 4 秒自动刷新，也可下拉刷新',
                        style: TextStyle(
                            fontSize: 11, color: scheme.onSurfaceVariant),
                      ),
                    ],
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
                    color: const Color(0xFFFDECEC),
                    borderRadius: BorderRadius.circular(16),
                  ),
                  child: Row(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      const Icon(Icons.error_outline,
                          color: Color(0xFFB91C1C), size: 20),
                      const SizedBox(width: 8),
                      Expanded(
                        child: Column(
                          crossAxisAlignment: CrossAxisAlignment.start,
                          children: [
                            const Text(
                              '失败原因',
                              style: TextStyle(
                                fontSize: 13,
                                fontWeight: FontWeight.w700,
                                color: Color(0xFFB91C1C),
                              ),
                            ),
                            const SizedBox(height: 2),
                            Text(
                              transfer.failureReason,
                              style: const TextStyle(
                                fontSize: 12,
                                color: Color(0xFFB91C1C),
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
                      label: '转账编号',
                      value: transfer.id,
                      onCopy: () => _copy(transfer.id, '转账编号'),
                    ),
                    const Divider(height: 1, color: Color(0xFFEDF0F6)),
                    _DetailRow(
                      label: '付款钱包',
                      value: shortId(transfer.fromWalletId),
                      trailing: IconButton(
                        tooltip: '复制付款钱包 ID',
                        visualDensity: VisualDensity.compact,
                        icon: const Icon(Icons.copy_outlined, size: 16),
                        onPressed: () =>
                            _copy(transfer.fromWalletId, '付款钱包 ID'),
                      ),
                    ),
                    const Divider(height: 1, color: Color(0xFFEDF0F6)),
                    _DetailRow(
                      label: '收款钱包',
                      value: shortId(transfer.toWalletId),
                      trailing: IconButton(
                        tooltip: '复制收款钱包 ID',
                        visualDensity: VisualDensity.compact,
                        icon: const Icon(Icons.copy_outlined, size: 16),
                        onPressed: () => _copy(transfer.toWalletId, '收款钱包 ID'),
                      ),
                    ),
                    const Divider(height: 1, color: Color(0xFFEDF0F6)),
                    _DetailRow(
                        label: '创建时间',
                        value: formatDateTime(transfer.createdAt)),
                    const Divider(height: 1, color: Color(0xFFEDF0F6)),
                    _DetailRow(
                        label: '更新时间',
                        value: formatDateTime(transfer.updatedAt)),
                  ],
                ),
              ),
              const SizedBox(height: 14),
              const InfoNote(
                message:
                    '转账在服务端按 Saga 推进：先冻结付款资金，再由收款或审核结果完成入账或退回。相同请求重试会复用幂等键。',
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
    final scheme = Theme.of(context).colorScheme;
    return Padding(
      padding: const EdgeInsets.symmetric(vertical: 12),
      child: Row(
        children: [
          SizedBox(
            width: 76,
            child: Text(
              label,
              style: TextStyle(fontSize: 13, color: scheme.onSurfaceVariant),
            ),
          ),
          Expanded(
            child: Text(
              value,
              maxLines: 1,
              overflow: TextOverflow.ellipsis,
              style: const TextStyle(fontSize: 13, fontWeight: FontWeight.w600),
            ),
          ),
          if (trailing != null)
            trailing!
          else if (onCopy != null)
            IconButton(
              tooltip: '复制',
              visualDensity: VisualDensity.compact,
              icon: const Icon(Icons.copy_outlined, size: 16),
              onPressed: onCopy,
            ),
        ],
      ),
    );
  }
}
