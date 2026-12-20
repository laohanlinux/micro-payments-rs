import 'dart:async';

import 'package:flutter/material.dart';

import '../../app_services.dart';
import '../../core/api/api_exception.dart';
import '../../core/format.dart';
import '../../core/localization/app_strings.dart';
import '../../core/money.dart';
import '../../core/widgets/app_card.dart';
import '../../core/widgets/empty_state.dart';
import '../../core/widgets/transfer_state_chip.dart';
import 'account_list.dart';
import 'create_transfer_screen.dart';
import 'demo_accounts.dart';
import 'models.dart';
import 'transfer_detail_screen.dart';
import 'transfer_tracker.dart';

class _TrackedItem {
  const _TrackedItem({required this.id, this.transfer, this.error = ''});

  final String id;
  final Transfer? transfer;
  final String error;
}

class TransferListScreen extends StatefulWidget {
  const TransferListScreen({super.key, this.onOpenWallets});

  final VoidCallback? onOpenWallets;

  @override
  State<TransferListScreen> createState() => _TransferListScreenState();
}

class _TransferListScreenState extends State<TransferListScreen> {
  bool _started = false;
  bool _loading = true;
  List<_TrackedItem> _items = const [];

  TransferTracker? _tracker;
  Timer? _pollTimer;

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    if (_started) return;
    _started = true;
    _tracker = AppScope.of(context).transferTracker;
    _tracker!.addListener(_handleTrackerChanged);
    _load(showLoading: true);
    _pollTimer = Timer.periodic(const Duration(seconds: 6), (_) {
      if (mounted && _hasActive) {
        _load(showLoading: false);
      }
    });
  }

  @override
  void dispose() {
    _pollTimer?.cancel();
    _tracker?.removeListener(_handleTrackerChanged);
    super.dispose();
  }

  bool get _hasActive => _items
      .any((item) => item.transfer != null && !item.transfer!.state.isFinal);

  void _handleTrackerChanged() {
    if (mounted) {
      _load(showLoading: false);
    }
  }

  Future<void> _load({required bool showLoading}) async {
    final services = AppScope.of(context);
    final user = services.session.user;
    if (user == null) return;
    final ids = await services.transferTracker.idsFor(user.id);
    if (!mounted) return;
    if (showLoading) {
      setState(() => _loading = true);
    }
    if (ids.isEmpty) {
      setState(() {
        _items = const [];
        _loading = false;
      });
      return;
    }
    final items = await Future.wait(
      ids.map((id) async {
        try {
          final transfer = await services.transferRepository.fetch(id);
          return _TrackedItem(id: id, transfer: transfer);
        } on ApiException catch (error) {
          return _TrackedItem(id: id, error: error.displayMessage);
        } catch (_) {
          return _TrackedItem(
              id: id, error: AppStrings.current.t('加载失败', 'Failed to load'));
        }
      }),
    );
    if (!mounted) return;
    setState(() {
      _items = items;
      _loading = false;
    });
  }

  Future<void> _openCreate({TransferAccount? account}) async {
    await Navigator.of(context).push(
      MaterialPageRoute<void>(
        builder: (_) => CreateTransferScreen(
          initialToWalletId: account?.walletId,
          initialCurrency: account?.currency,
          onOpenWallets: widget.onOpenWallets,
        ),
      ),
    );
    if (mounted) {
      await _load(showLoading: false);
    }
  }

  Future<void> _openDetail(_TrackedItem item) async {
    final transfer = item.transfer;
    if (transfer == null) {
      await _load(showLoading: false);
      return;
    }
    await Navigator.of(context).push(
      MaterialPageRoute<void>(
        builder: (_) => TransferDetailScreen(
          transferId: transfer.id,
          initial: transfer,
        ),
      ),
    );
    if (mounted) {
      await _load(showLoading: false);
    }
  }

  @override
  Widget build(BuildContext context) {
    final scheme = Theme.of(context).colorScheme;
    return Scaffold(
      appBar: AppBar(
        title: Text(context.tr('转账', 'Transfers')),
        actions: [
          IconButton(
            tooltip: context.tr('刷新', 'Refresh'),
            onPressed: () => _load(showLoading: false),
            icon: const Icon(Icons.refresh),
          ),
        ],
      ),
      body: RefreshIndicator(
        onRefresh: () => _load(showLoading: false),
        child: ListView(
          physics: const AlwaysScrollableScrollPhysics(),
          padding: const EdgeInsets.fromLTRB(16, 4, 16, 24),
          children: [
            AppCard(
              onTap: () => _openCreate(),
              padding: const EdgeInsets.all(18),
              child: Row(
                children: [
                  Container(
                    width: 46,
                    height: 46,
                    decoration: BoxDecoration(
                      color: scheme.primary.withAlpha(20),
                      shape: BoxShape.circle,
                    ),
                    child: Icon(Icons.send_rounded, color: scheme.primary),
                  ),
                  const SizedBox(width: 14),
                  Expanded(
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: [
                        Text(
                          context.tr('发起转账', 'New transfer'),
                          style: const TextStyle(
                              fontSize: 16, fontWeight: FontWeight.w700),
                        ),
                        SizedBox(height: 2),
                        Text(
                          context.tr('同币种钱包互转，自动跟踪审核与入账状态',
                              'Same-currency transfers with live status'),
                          style: const TextStyle(
                              fontSize: 12, color: Color(0xFF64748B)),
                        ),
                      ],
                    ),
                  ),
                  Icon(Icons.chevron_right, color: scheme.onSurfaceVariant),
                ],
              ),
            ),
            const SizedBox(height: 18),
            TransferAccountList(
              accounts: demoTransferAccounts,
              onSelected: (account) => _openCreate(account: account),
              title: context.tr('账号列表', 'Accounts'),
              subtitle: context.tr(
                  '点击账号快速向其他用户钱包转账', 'Tap an account to transfer quickly'),
            ),
            const SizedBox(height: 10),
            if (_loading)
              const Padding(
                padding: EdgeInsets.symmetric(vertical: 60),
                child: Center(child: CircularProgressIndicator()),
              )
            else if (_items.isEmpty)
              EmptyState(
                icon: Icons.swap_horiz_rounded,
                title: context.tr('还没有转账记录', 'No transfers yet'),
                message: context.tr(
                    '在本机发起的转账会显示在这里，并自动刷新审核与入账状态。\n已完成的资金变动也会出现在钱包流水中。',
                    'Transfers started on this device appear here and refresh automatically.\nCompleted movements also appear in wallet entries.'),
                actionLabel: context.tr('发起转账', 'New transfer'),
                onAction: () => _openCreate(),
              )
            else ...[
              Padding(
                padding: const EdgeInsets.only(left: 4, bottom: 10),
                child: Row(
                  children: [
                    Expanded(
                      child: Text(
                        context.tr('我发起的转账', 'My transfers'),
                        style: const TextStyle(
                            fontSize: 14, fontWeight: FontWeight.w700),
                      ),
                    ),
                    if (_hasActive) ...[
                      const SizedBox(width: 8),
                      Icon(Icons.sync, size: 14, color: scheme.primary),
                      const SizedBox(width: 6),
                      Flexible(
                        child: Text(
                          context.tr('自动刷新中', 'Auto-refreshing'),
                          textAlign: TextAlign.right,
                          style: TextStyle(
                              fontSize: 11, color: scheme.onSurfaceVariant),
                        ),
                      ),
                    ],
                  ],
                ),
              ),
              for (final item in _items)
                Padding(
                  padding: const EdgeInsets.only(bottom: 10),
                  child: _TransferTile(
                    item: item,
                    onTap: () => _openDetail(item),
                  ),
                ),
              const SizedBox(height: 4),
              Text(
                context.tr('仅显示在本机发起的转账；完整资金流水请进入钱包查看。',
                    'Only transfers started on this device are shown; see wallets for full entries.'),
                textAlign: TextAlign.center,
                style: TextStyle(fontSize: 11, color: scheme.onSurfaceVariant),
              ),
            ],
          ],
        ),
      ),
    );
  }
}

class _TransferTile extends StatelessWidget {
  const _TransferTile({required this.item, required this.onTap});

  final _TrackedItem item;
  final VoidCallback onTap;

  @override
  Widget build(BuildContext context) {
    final scheme = Theme.of(context).colorScheme;
    final transfer = item.transfer;
    if (transfer == null) {
      return AppCard(
        onTap: onTap,
        padding: const EdgeInsets.all(16),
        child: Row(
          children: [
            Icon(Icons.error_outline, color: scheme.error),
            const SizedBox(width: 12),
            Expanded(
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Text(
                    context.tr('转账 ${shortId(item.id)}',
                        'Transfer ${shortId(item.id)}'),
                    style: const TextStyle(
                        fontSize: 14, fontWeight: FontWeight.w700),
                  ),
                  const SizedBox(height: 2),
                  Text(
                    item.error.isEmpty
                        ? context.tr('加载失败', 'Failed to load')
                        : context.tr('加载失败：${item.error}',
                            'Failed to load: ${item.error}'),
                    style: TextStyle(fontSize: 12, color: scheme.error),
                  ),
                ],
              ),
            ),
            Text(context.tr('重试', 'Retry'),
                style:
                    const TextStyle(fontSize: 12, fontWeight: FontWeight.w600)),
          ],
        ),
      );
    }
    return AppCard(
      onTap: onTap,
      padding: const EdgeInsets.all(16),
      child: Row(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Expanded(
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Wrap(
                  spacing: 8,
                  runSpacing: 4,
                  crossAxisAlignment: WrapCrossAlignment.center,
                  children: [
                    Text(
                      formatMoney(transfer.money),
                      style: const TextStyle(
                          fontSize: 17, fontWeight: FontWeight.w800),
                    ),
                    TransferStateChip(state: transfer.state),
                  ],
                ),
                const SizedBox(height: 6),
                Text(
                  '${shortId(transfer.fromWalletId)} → ${shortId(transfer.toWalletId)}',
                  style:
                      TextStyle(fontSize: 12, color: scheme.onSurfaceVariant),
                ),
                const SizedBox(height: 2),
                Text(
                  formatDateTime(transfer.createdAt),
                  style:
                      TextStyle(fontSize: 11, color: scheme.onSurfaceVariant),
                ),
                if (transfer.failureReason.isNotEmpty) ...[
                  const SizedBox(height: 4),
                  Text(
                    context.tr('原因：${transfer.failureReason}',
                        'Reason: ${transfer.failureReason}'),
                    style:
                        const TextStyle(fontSize: 11, color: Color(0xFFB91C1C)),
                  ),
                ],
              ],
            ),
          ),
          Icon(Icons.chevron_right, color: scheme.onSurfaceVariant),
        ],
      ),
    );
  }
}
