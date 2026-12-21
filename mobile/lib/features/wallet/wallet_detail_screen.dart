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
import '../../core/widgets/focus_ornaments.dart';
import '../../core/widgets/primary_button.dart';
import '../../theme.dart';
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
      backgroundColor: FocusColors.paper,
      shape: const RoundedRectangleBorder(
        borderRadius: BorderRadius.vertical(top: Radius.circular(28)),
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
      backgroundColor: FocusColors.paper,
      shape: const RoundedRectangleBorder(
        borderRadius: BorderRadius.vertical(top: Radius.circular(28)),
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
    final wallet = widget.wallet;
    return Scaffold(
      appBar: AppBar(
        title: Text(
            context.tr('${wallet.currency} 钱包', '${wallet.currency} wallet')),
        actions: [
          SoftIconButton(
            tooltip: context.tr('刷新', 'Refresh'),
            onPressed: _refresh,
            icon: Icons.refresh_rounded,
          ),
          const SizedBox(width: 20),
        ],
      ),
      body: RefreshIndicator(
        onRefresh: _refresh,
        child: ListView(
          physics: const AlwaysScrollableScrollPhysics(),
          padding: const EdgeInsets.fromLTRB(20, 6, 20, 32),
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
                    icon: Icons.add_card_rounded,
                    background: FocusColors.greenWash,
                    foreground: FocusColors.greenDeep,
                    onTap: _openDeposit,
                  ),
                ),
                const SizedBox(width: 10),
                Expanded(
                  child: _QuickAction(
                    label: context.tr('导出账单', 'Statement'),
                    icon: Icons.receipt_long_rounded,
                    background: FocusColors.skyWash,
                    foreground: FocusColors.skyDeep,
                    onTap: _openStatement,
                  ),
                ),
                const SizedBox(width: 10),
                Expanded(
                  child: _QuickAction(
                    label: context.tr('复制钱包 ID', 'Copy wallet ID'),
                    icon: Icons.copy_rounded,
                    background: FocusColors.amberWash,
                    foreground: FocusColors.amberDeep,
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
                    style: Theme.of(context).textTheme.headlineSmall,
                  ),
                ),
                if (_entriesLoading)
                  const Padding(
                    padding: EdgeInsets.only(left: 8),
                    child: SizedBox(
                      width: 16,
                      height: 16,
                      child: CircularProgressIndicator(strokeWidth: 2),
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
                icon: Icons.refresh_rounded,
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
                            height: 1, indent: 66, color: FocusColors.line),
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
                  icon: Icons.expand_more_rounded,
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
    final visual = CurrencyVisual.of(wallet.currency);
    final radius = BorderRadius.circular(FocusRadii.card);
    return DecoratedBox(
      decoration: BoxDecoration(
        color: FocusColors.canvas,
        borderRadius: radius,
        border: Border.all(color: FocusColors.line),
        boxShadow: FocusShadows.soft,
      ),
      child: ClipRRect(
        borderRadius: radius,
        child: Stack(
          children: [
            Positioned(
              right: -42,
              top: -46,
              child: Container(
                width: 164,
                height: 164,
                decoration: BoxDecoration(
                  color: visual.wash.withAlpha(200),
                  shape: BoxShape.circle,
                ),
              ),
            ),
            Padding(
              padding: const EdgeInsets.all(22),
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Row(
                    children: [
                      Expanded(
                        child: Text(
                          context.tr('可用余额', 'Available balance'),
                          style: const TextStyle(
                            fontFamily: kFocusFontFamily,
                            fontFamilyFallback: kFocusFontFallback,
                            fontSize: 13,
                            fontWeight: FontWeight.w700,
                            color: FocusColors.inkSoft,
                          ),
                        ),
                      ),
                      const SizedBox(width: 8),
                      CurrencyStamp(currency: wallet.currency, size: 46),
                    ],
                  ),
                  const SizedBox(height: 12),
                  if (loading)
                    const SizedBox(
                      width: 24,
                      height: 24,
                      child: CircularProgressIndicator(strokeWidth: 2.4),
                    )
                  else if (balance != null)
                    Text(
                      formatMoney(balance!),
                      key: const Key('wallet-detail-balance'),
                      style: const TextStyle(
                        fontFamily: kFocusFontFamily,
                        fontFamilyFallback: kFocusFontFallback,
                        color: FocusColors.ink,
                        fontSize: 36,
                        fontWeight: FontWeight.w800,
                        height: 1.1,
                        letterSpacing: -0.7,
                        fontFeatures: [FontFeature.tabularFigures()],
                      ),
                    )
                  else
                    const Text(
                      '—',
                      style: TextStyle(
                        fontFamily: kFocusFontFamily,
                        fontFamilyFallback: kFocusFontFallback,
                        color: FocusColors.ink,
                        fontSize: 36,
                        fontWeight: FontWeight.w800,
                      ),
                    ),
                  if (error.isNotEmpty) ...[
                    const SizedBox(height: 6),
                    Text(
                      error,
                      style: const TextStyle(
                        fontFamily: kFocusFontFamily,
                        fontFamilyFallback: kFocusFontFallback,
                        fontSize: 12,
                        fontWeight: FontWeight.w600,
                        color: FocusColors.error,
                      ),
                    ),
                  ],
                  const SizedBox(height: 16),
                  const DashedDivider(height: 12),
                  const SizedBox(height: 4),
                  Row(
                    children: [
                      const Icon(Icons.tag_rounded,
                          size: 14, color: FocusColors.inkFaint),
                      const SizedBox(width: 4),
                      Flexible(
                        child: Text(
                          shortId(wallet.id),
                          maxLines: 1,
                          overflow: TextOverflow.ellipsis,
                          style: Theme.of(context).textTheme.bodySmall,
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
                          style: Theme.of(context).textTheme.bodySmall,
                        ),
                      ),
                    ],
                  ),
                ],
              ),
            ),
          ],
        ),
      ),
    );
  }
}

class _QuickAction extends StatelessWidget {
  const _QuickAction({
    required this.label,
    required this.icon,
    required this.background,
    required this.foreground,
    required this.onTap,
  });

  final String label;
  final IconData icon;
  final Color background;
  final Color foreground;
  final VoidCallback onTap;

  @override
  Widget build(BuildContext context) {
    return AppCard(
      onTap: onTap,
      padding: const EdgeInsets.symmetric(vertical: 14, horizontal: 6),
      borderRadius: 22,
      shadow: FocusShadows.subtle,
      child: Column(
        mainAxisSize: MainAxisSize.min,
        children: [
          IconBubble(
            icon: icon,
            size: 40,
            background: background,
            foreground: foreground,
          ),
          const SizedBox(height: 8),
          Text(
            label,
            maxLines: 1,
            overflow: TextOverflow.ellipsis,
            textAlign: TextAlign.center,
            style: const TextStyle(
              fontFamily: kFocusFontFamily,
              fontFamilyFallback: kFocusFontFallback,
              fontSize: 12,
              fontWeight: FontWeight.w700,
              color: FocusColors.ink,
            ),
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
    final accent = credit ? FocusColors.greenDeep : FocusColors.error;
    final wash = credit ? FocusColors.greenWash : FocusColors.errorWash;
    return Padding(
      padding: const EdgeInsets.symmetric(horizontal: 16, vertical: 14),
      child: Row(
        children: [
          IconBubble(
            icon: credit ? Icons.south_west_rounded : Icons.north_east_rounded,
            size: 40,
            background: wash,
            foreground: accent,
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
                    fontFamily: kFocusFontFamily,
                    fontFamilyFallback: kFocusFontFallback,
                    fontSize: 14,
                    fontWeight: FontWeight.w700,
                    color: FocusColors.ink,
                  ),
                ),
                const SizedBox(height: 2),
                Text(
                  '${formatDateTime(entry.createdAt)} · ${shortId(entry.transactionId)}',
                  maxLines: 1,
                  overflow: TextOverflow.ellipsis,
                  style: Theme.of(context).textTheme.bodySmall,
                ),
              ],
            ),
          ),
          const SizedBox(width: 8),
          Text(
            formatSignedMoney(entry.amount, incoming: credit),
            style: TextStyle(
              fontFamily: kFocusFontFamily,
              fontFamilyFallback: kFocusFontFallback,
              fontSize: 14,
              fontWeight: FontWeight.w800,
              color: accent,
              fontFeatures: const [FontFeature.tabularFigures()],
            ),
          ),
        ],
      ),
    );
  }
}
