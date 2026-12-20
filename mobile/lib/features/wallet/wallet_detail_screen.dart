import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../../app_services.dart';
import '../../core/api/api_exception.dart';
import '../../core/format.dart';
import '../../core/localization/app_strings.dart';
import '../../core/money.dart';
import '../../core/widgets/app_card.dart';
import '../../core/widgets/empty_state.dart';
import '../../core/widgets/error_banner.dart';
import '../../core/widgets/primary_button.dart';
import 'deposit_sheet.dart';
import 'models.dart';
import 'statement_sheet.dart';

class WalletDetailScreen extends StatefulWidget {
  const WalletDetailScreen({super.key, required this.wallet});

  final Wallet wallet;

  @override
  State<WalletDetailScreen> createState() => _WalletDetailScreenState();
}

class _WalletDetailScreenState extends State<WalletDetailScreen> {
  bool _started = false;

  Money? _balance;
  bool _balanceLoading = true;
  String _balanceError = '';

  List<WalletEntry> _entries = const [];
  String _nextCursor = '';
  bool _entriesLoading = true;
  bool _loadingMore = false;
  String _entriesError = '';

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    if (_started) return;
    _started = true;
    _refresh();
  }

  Future<void> _refresh() async {
    final services = AppScope.of(context);
    await Future.wait([
      _loadBalance(services),
      _loadFirstEntries(services),
    ]);
  }

  Future<void> _loadBalance(AppScopeServices services) async {
    try {
      final balance =
          await services.walletRepository.getBalance(widget.wallet.id);
      if (!mounted) return;
      setState(() {
        _balance = balance;
        _balanceLoading = false;
        _balanceError = '';
      });
    } on ApiException catch (error) {
      if (!mounted) return;
      setState(() {
        _balanceLoading = false;
        _balanceError = error.displayMessage;
      });
    } catch (_) {
      if (!mounted) return;
      setState(() {
        _balanceLoading = false;
        _balanceError =
            AppStrings.current.t('余额加载失败', 'Failed to load balance');
      });
    }
  }

  Future<void> _loadFirstEntries(AppScopeServices services) async {
    try {
      final page = await services.walletRepository
          .listEntries(walletId: widget.wallet.id);
      if (!mounted) return;
      setState(() {
        _entries = page.entries;
        _nextCursor = page.nextCursor;
        _entriesLoading = false;
        _entriesError = '';
      });
    } on ApiException catch (error) {
      if (!mounted) return;
      setState(() {
        _entriesLoading = false;
        _entriesError = error.displayMessage;
      });
    } catch (_) {
      if (!mounted) return;
      setState(() {
        _entriesLoading = false;
        _entriesError =
            AppStrings.current.t('流水加载失败', 'Failed to load entries');
      });
    }
  }

  Future<void> _loadMore() async {
    if (_loadingMore || _nextCursor.isEmpty) return;
    final services = AppScope.of(context);
    final messenger = ScaffoldMessenger.of(context);
    setState(() => _loadingMore = true);
    try {
      final page = await services.walletRepository.listEntries(
        walletId: widget.wallet.id,
        cursor: _nextCursor,
      );
      if (!mounted) return;
      setState(() {
        _entries = [..._entries, ...page.entries];
        _nextCursor = page.nextCursor;
        _loadingMore = false;
      });
    } on ApiException catch (error) {
      if (!mounted) return;
      setState(() => _loadingMore = false);
      messenger.showSnackBar(SnackBar(content: Text(error.displayMessage)));
    } catch (_) {
      if (!mounted) return;
      setState(() => _loadingMore = false);
      messenger.showSnackBar(SnackBar(
          content: Text(AppStrings.current
              .t('加载更多失败，请重试', 'Failed to load more; please retry'))));
    }
  }

  Future<void> _openDeposit() async {
    final messenger = ScaffoldMessenger.of(context);
    final receipt = await showModalBottomSheet<DepositReceipt>(
      context: context,
      isScrollControlled: true,
      backgroundColor: Colors.white,
      shape: const RoundedRectangleBorder(
        borderRadius: BorderRadius.vertical(top: Radius.circular(24)),
      ),
      builder: (_) => DepositSheet(wallet: widget.wallet),
    );
    if (receipt == null || !mounted) return;
    messenger.showSnackBar(
      SnackBar(
          content: Text(context.tr('充值成功 · ${formatMoney(receipt.amount)}',
              'Deposit succeeded · ${formatMoney(receipt.amount)}'))),
    );
    await _refresh();
  }

  Future<void> _openStatement() async {
    await showModalBottomSheet<void>(
      context: context,
      isScrollControlled: true,
      backgroundColor: Colors.white,
      shape: const RoundedRectangleBorder(
        borderRadius: BorderRadius.vertical(top: Radius.circular(24)),
      ),
      builder: (_) => StatementSheet(wallet: widget.wallet),
    );
  }

  Future<void> _copyWalletId() async {
    final messenger = ScaffoldMessenger.of(context);
    await Clipboard.setData(ClipboardData(text: widget.wallet.id));
    if (!mounted) return;
    messenger.showSnackBar(SnackBar(
        content: Text(AppStrings.current.t('钱包 ID 已复制', 'Wallet ID copied'))));
  }

  @override
  Widget build(BuildContext context) {
    final scheme = Theme.of(context).colorScheme;
    final wallet = widget.wallet;
    return Scaffold(
      appBar: AppBar(
        title: Text(
            context.tr('${wallet.currency} 钱包', '${wallet.currency} wallet')),
        actions: [
          IconButton(
            tooltip: context.tr('刷新', 'Refresh'),
            onPressed: _refresh,
            icon: const Icon(Icons.refresh),
          ),
        ],
      ),
      body: RefreshIndicator(
        onRefresh: _refresh,
        child: ListView(
          physics: const AlwaysScrollableScrollPhysics(),
          padding: const EdgeInsets.fromLTRB(16, 4, 16, 28),
          children: [
            _BalanceCard(
              wallet: wallet,
              balance: _balance,
              loading: _balanceLoading,
              error: _balanceError,
            ),
            const SizedBox(height: 14),
            Row(
              children: [
                Expanded(
                  child: _QuickAction(
                    label: context.tr('充值', 'Deposit'),
                    icon: Icons.add_card_outlined,
                    onTap: _openDeposit,
                  ),
                ),
                const SizedBox(width: 10),
                Expanded(
                  child: _QuickAction(
                    label: context.tr('导出账单', 'Statement'),
                    icon: Icons.receipt_long_outlined,
                    onTap: _openStatement,
                  ),
                ),
                const SizedBox(width: 10),
                Expanded(
                  child: _QuickAction(
                    label: context.tr('复制钱包 ID', 'Copy wallet ID'),
                    icon: Icons.copy_outlined,
                    onTap: _copyWalletId,
                  ),
                ),
              ],
            ),
            const SizedBox(height: 24),
            Row(
              children: [
                Expanded(
                  child: Text(
                    context.tr('最近流水', 'Recent entries'),
                    style: const TextStyle(
                        fontSize: 17, fontWeight: FontWeight.w700),
                  ),
                ),
                if (_entriesLoading)
                  Padding(
                    padding: const EdgeInsets.only(left: 8),
                    child: SizedBox(
                      width: 16,
                      height: 16,
                      child: CircularProgressIndicator(
                          strokeWidth: 2, color: scheme.primary),
                    ),
                  ),
              ],
            ),
            const SizedBox(height: 10),
            if (_entriesError.isNotEmpty) ...[
              ErrorBanner(message: _entriesError),
              const SizedBox(height: 10),
              SecondaryButton(
                key: const Key('wallet-entries-retry'),
                label: context.tr('重试', 'Retry'),
                icon: Icons.refresh,
                onPressed: _refresh,
              ),
              const SizedBox(height: 10),
            ],
            if (_entriesLoading)
              const Padding(
                padding: EdgeInsets.symmetric(vertical: 40),
                child: Center(child: CircularProgressIndicator()),
              )
            else if (_entries.isEmpty)
              EmptyState(
                icon: Icons.receipt_long_outlined,
                title: context.tr('暂无流水', 'No entries yet'),
                message: context.tr('充值、转账和兑换完成后，资金变动会显示在这里。',
                    'Deposits, transfers, and exchanges will appear here.'),
              )
            else ...[
              AppCard(
                padding: const EdgeInsets.symmetric(vertical: 4),
                child: Column(
                  children: [
                    for (var index = 0; index < _entries.length; index++) ...[
                      _EntryTile(entry: _entries[index]),
                      if (index != _entries.length - 1)
                        const Divider(
                            height: 1, indent: 66, color: Color(0xFFEDF0F6)),
                    ],
                  ],
                ),
              ),
              if (_nextCursor.isNotEmpty) ...[
                const SizedBox(height: 12),
                SecondaryButton(
                  label: _loadingMore
                      ? context.tr('加载中…', 'Loading…')
                      : context.tr('加载更多', 'Load more'),
                  icon: Icons.expand_more,
                  onPressed: _loadingMore ? null : _loadMore,
                ),
              ],
            ],
          ],
        ),
      ),
    );
  }
}

typedef AppScopeServices = AppServices;

class _BalanceCard extends StatelessWidget {
  const _BalanceCard({
    required this.wallet,
    required this.balance,
    required this.loading,
    required this.error,
  });

  final Wallet wallet;
  final Money? balance;
  final bool loading;
  final String error;

  @override
  Widget build(BuildContext context) {
    final scheme = Theme.of(context).colorScheme;
    final textColor = Colors.white;
    return Container(
      padding: const EdgeInsets.all(22),
      decoration: BoxDecoration(
        gradient: LinearGradient(
          colors: [scheme.primary, const Color(0xFF5B8CFF)],
          begin: Alignment.topLeft,
          end: Alignment.bottomRight,
        ),
        borderRadius: BorderRadius.circular(22),
        boxShadow: const [
          BoxShadow(
              color: Color(0x302358E8), blurRadius: 22, offset: Offset(0, 10)),
        ],
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Row(
            children: [
              Expanded(
                child: Text(
                  context.tr('可用余额', 'Available balance'),
                  style:
                      TextStyle(color: textColor.withAlpha(200), fontSize: 13),
                ),
              ),
              const SizedBox(width: 8),
              Container(
                padding:
                    const EdgeInsets.symmetric(horizontal: 10, vertical: 5),
                decoration: BoxDecoration(
                  color: Colors.white.withAlpha(48),
                  borderRadius: BorderRadius.circular(10),
                ),
                child: Text(
                  wallet.currency,
                  style: const TextStyle(
                    color: Colors.white,
                    fontSize: 12,
                    fontWeight: FontWeight.w800,
                  ),
                ),
              ),
            ],
          ),
          const SizedBox(height: 12),
          if (loading)
            const SizedBox(
              width: 24,
              height: 24,
              child: CircularProgressIndicator(
                  strokeWidth: 2.4, color: Colors.white),
            )
          else if (balance != null)
            Text(
              formatMoney(balance!),
              key: const Key('wallet-detail-balance'),
              style: const TextStyle(
                color: Colors.white,
                fontSize: 34,
                fontWeight: FontWeight.w800,
                letterSpacing: -0.6,
              ),
            )
          else
            const Text(
              '—',
              style: TextStyle(
                  color: Colors.white,
                  fontSize: 34,
                  fontWeight: FontWeight.w800),
            ),
          if (error.isNotEmpty) ...[
            const SizedBox(height: 6),
            Text(error,
                style: const TextStyle(color: Color(0xFFFFE0DD), fontSize: 12)),
          ],
          const SizedBox(height: 16),
          Row(
            children: [
              const Icon(Icons.tag, size: 14, color: Colors.white70),
              const SizedBox(width: 4),
              Flexible(
                child: Text(
                  shortId(wallet.id),
                  maxLines: 1,
                  overflow: TextOverflow.ellipsis,
                  style: const TextStyle(color: Colors.white70, fontSize: 12),
                ),
              ),
              const SizedBox(width: 8),
              Expanded(
                child: Text(
                  context.tr('开通于 ${formatDate(wallet.createdAt)}',
                      'Opened ${formatDate(wallet.createdAt)}'),
                  maxLines: 1,
                  overflow: TextOverflow.ellipsis,
                  textAlign: TextAlign.right,
                  style: const TextStyle(color: Colors.white70, fontSize: 12),
                ),
              ),
            ],
          ),
        ],
      ),
    );
  }
}

class _QuickAction extends StatelessWidget {
  const _QuickAction(
      {required this.label, required this.icon, required this.onTap});

  final String label;
  final IconData icon;
  final VoidCallback onTap;

  @override
  Widget build(BuildContext context) {
    final scheme = Theme.of(context).colorScheme;
    return AppCard(
      onTap: onTap,
      padding: const EdgeInsets.symmetric(vertical: 14, horizontal: 6),
      borderRadius: 16,
      child: Column(
        mainAxisSize: MainAxisSize.min,
        children: [
          Container(
            width: 38,
            height: 38,
            decoration: BoxDecoration(
              color: scheme.primary.withAlpha(18),
              shape: BoxShape.circle,
            ),
            child: Icon(icon, size: 20, color: scheme.primary),
          ),
          const SizedBox(height: 8),
          Text(
            label,
            maxLines: 1,
            overflow: TextOverflow.ellipsis,
            style: const TextStyle(fontSize: 12, fontWeight: FontWeight.w600),
          ),
        ],
      ),
    );
  }
}

class _EntryTile extends StatelessWidget {
  const _EntryTile({required this.entry});

  final WalletEntry entry;

  @override
  Widget build(BuildContext context) {
    final credit = entry.isCredit;
    final accent = credit ? const Color(0xFF15803D) : const Color(0xFFB91C1C);
    final tint = credit ? const Color(0xFFE7F6EC) : const Color(0xFFFDECEC);
    final scheme = Theme.of(context).colorScheme;
    return Padding(
      padding: const EdgeInsets.symmetric(horizontal: 16, vertical: 12),
      child: Row(
        children: [
          Container(
            width: 38,
            height: 38,
            decoration: BoxDecoration(color: tint, shape: BoxShape.circle),
            child: Icon(
              credit ? Icons.south_west_rounded : Icons.north_east_rounded,
              size: 18,
              color: accent,
            ),
          ),
          const SizedBox(width: 12),
          Expanded(
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Text(
                  credit
                      ? context.tr('入账', 'Credit')
                      : context.tr('出账', 'Debit'),
                  style: const TextStyle(
                      fontSize: 14, fontWeight: FontWeight.w600),
                ),
                const SizedBox(height: 2),
                Text(
                  '${formatDateTime(entry.createdAt)} · ${shortId(entry.transactionId)}',
                  maxLines: 1,
                  overflow: TextOverflow.ellipsis,
                  style:
                      TextStyle(fontSize: 11, color: scheme.onSurfaceVariant),
                ),
              ],
            ),
          ),
          const SizedBox(width: 8),
          Text(
            formatSignedMoney(entry.amount, incoming: credit),
            style: TextStyle(
                fontSize: 14, fontWeight: FontWeight.w700, color: accent),
          ),
        ],
      ),
    );
  }
}
