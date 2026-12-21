import 'package:flutter/material.dart';

import '../../app_services.dart';
import '../../core/api/api_exception.dart';
import '../../core/format.dart';
import '../../core/localization/app_strings.dart';
import '../../core/money.dart';
import '../../core/widgets/empty_state.dart';
import '../../core/widgets/error_banner.dart';
import '../../core/widgets/focus_ornaments.dart';
import '../../core/widgets/primary_button.dart';
import '../../theme.dart';
import 'models.dart';
import 'wallet_detail_screen.dart';
import 'wallet_registry.dart';
import 'wallet_sheets.dart';

class _WalletItem {
  const _WalletItem({required this.wallet, this.balance, this.error = ''});

  final Wallet wallet;
  final Money? balance;
  final String error;
}

class WalletListScreen extends StatefulWidget {
  const WalletListScreen({super.key});

  @override
  State<WalletListScreen> createState() => _WalletListScreenState();
}

class _WalletListScreenState extends State<WalletListScreen> {
  bool _started = false;
  bool _loading = true;
  String _error = '';
  List<_WalletItem> _items = const [];

  WalletRegistry? _registry;

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    if (_started) return;
    _started = true;
    _registry = AppScope.of(context).walletRegistry;
    _registry!.addListener(_handleRegistryChanged);
    _load();
  }

  @override
  void dispose() {
    _registry?.removeListener(_handleRegistryChanged);
    super.dispose();
  }

  void _handleRegistryChanged() {
    if (mounted) {
      _load();
    }
  }

  Future<void> _load() async {
    final services = AppScope.of(context);
    final user = services.session.user;
    if (user == null) return;
    final List<Wallet> wallets;
    try {
      wallets = await services.walletRegistry.walletsFor(user.id);
    } catch (_) {
      if (!mounted) return;
      setState(() {
        _loading = false;
        _error = AppStrings.current
            .t('钱包列表加载失败，请稍后重试', 'Failed to load wallets; please try again');
      });
      return;
    }
    if (!mounted) return;
    if (wallets.isEmpty) {
      setState(() {
        _items = const [];
        _loading = false;
        _error = '';
      });
      return;
    }
    if (_items.isEmpty) {
      setState(() {
        _loading = true;
        _error = '';
      });
    } else {
      setState(() {
        _error = '';
      });
    }
    final items = await Future.wait(
      wallets.map((wallet) async {
        try {
          final balance = await services.walletRepository.getBalance(wallet.id);
          return _WalletItem(wallet: wallet, balance: balance);
        } on ApiException catch (error) {
          return _WalletItem(wallet: wallet, error: error.displayMessage);
        } catch (_) {
          return _WalletItem(
              wallet: wallet,
              error: AppStrings.current.t('余额加载失败', 'Failed to load balance'));
        }
      }),
    );
    if (!mounted) return;
    setState(() {
      _items = items;
      _loading = false;
    });
  }

  Future<void> _openCreate() async {
    final services = AppScope.of(context);
    final user = services.session.user;
    if (user == null) return;
    final messenger = ScaffoldMessenger.of(context);
    final wallet = await showModalBottomSheet<Wallet>(
      context: context,
      isScrollControlled: true,
      backgroundColor: FocusColors.paper,
      shape: const RoundedRectangleBorder(
        borderRadius: BorderRadius.vertical(top: Radius.circular(28)),
      ),
      builder: (_) => const CreateWalletSheet(),
    );
    if (wallet == null || !mounted) return;
    await services.walletRegistry.add(user.id, wallet);
    if (!mounted) return;
    messenger.showSnackBar(
      SnackBar(
          content: Text(context.tr(
              '${wallet.currency} 钱包已开通', '${wallet.currency} wallet opened'))),
    );
  }

  Future<void> _openAdopt() async {
    final services = AppScope.of(context);
    final user = services.session.user;
    if (user == null) return;
    final messenger = ScaffoldMessenger.of(context);
    final wallet = await showModalBottomSheet<Wallet>(
      context: context,
      isScrollControlled: true,
      backgroundColor: FocusColors.paper,
      shape: const RoundedRectangleBorder(
        borderRadius: BorderRadius.vertical(top: Radius.circular(28)),
      ),
      builder: (_) => const AdoptWalletSheet(),
    );
    if (wallet == null || !mounted) return;
    await services.walletRegistry.add(user.id, wallet);
    if (!mounted) return;
    messenger.showSnackBar(
      SnackBar(
          content: Text(context.tr('已关联 ${wallet.currency} 钱包',
              'Linked ${wallet.currency} wallet'))),
    );
  }

  Future<void> _openWallet(Wallet wallet) async {
    await Navigator.of(context).push(
      MaterialPageRoute<void>(
          builder: (_) => WalletDetailScreen(wallet: wallet)),
    );
    if (mounted) {
      await _load();
    }
  }

  @override
  Widget build(BuildContext context) {
    final email = AppScope.of(context).session.user?.email ?? '';
    return Scaffold(
      appBar: AppBar(
        title: Text(context.tr('钱包', 'Wallets')),
        actions: [
          SoftIconButton(
            key: const Key('adopt-wallet-action'),
            tooltip: context.tr('关联已有钱包', 'Link existing wallet'),
            onPressed: _openAdopt,
            icon: Icons.link_rounded,
          ),
          const SizedBox(width: 10),
          SoftIconButton(
            tooltip: context.tr('刷新', 'Refresh'),
            onPressed: _load,
            icon: Icons.refresh_rounded,
          ),
          const SizedBox(width: 20),
        ],
      ),
      body: RefreshIndicator(
        onRefresh: _load,
        child: ListView(
          physics: const AlwaysScrollableScrollPhysics(),
          padding: const EdgeInsets.fromLTRB(20, 6, 20, 28),
          children: [
            Padding(
              padding: const EdgeInsets.fromLTRB(2, 0, 2, 12),
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Text(
                    email.isEmpty
                        ? context.tr('我的钱包', 'My wallets')
                        : context.tr('你好，$email', 'Hello, $email'),
                    maxLines: 1,
                    overflow: TextOverflow.ellipsis,
                    style: Theme.of(context).textTheme.headlineMedium,
                  ),
                  const SizedBox(height: 6),
                  Row(
                    children: [
                      const Icon(Icons.auto_awesome_rounded,
                          size: 14, color: FocusColors.accentDeep),
                      const SizedBox(width: 6),
                      Expanded(
                        child: Text(
                          _loading
                              ? context.tr('正在加载钱包…', 'Loading wallets…')
                              : context.tr('已开通 ${_items.length} 个钱包 · 下拉刷新余额',
                                  '${_items.length} wallets · pull to refresh balances'),
                          maxLines: 2,
                          overflow: TextOverflow.ellipsis,
                          style: Theme.of(context).textTheme.bodySmall,
                        ),
                      ),
                    ],
                  ),
                ],
              ),
            ),
            if (_error.isNotEmpty) ...[
              ErrorBanner(message: _error),
              const SizedBox(height: 14),
            ],
            if (_loading)
              const Padding(
                padding: EdgeInsets.symmetric(vertical: 80),
                child: Center(child: CircularProgressIndicator()),
              )
            else if (_items.isEmpty)
              EmptyState(
                icon: Icons.account_balance_wallet_outlined,
                title: context.tr('还没有钱包', 'No wallets yet'),
                message: context.tr(
                    '开通一个币种钱包，即可充值、转账和兑换。\n如果钱包已在其他设备开通，可通过右上角关联。',
                    'Open a currency wallet to deposit, transfer, and exchange.\nIf a wallet exists on another device, link it from the top right.'),
                actionLabel: context.tr('开通钱包', 'Open wallet'),
                onAction: _openCreate,
              )
            else ...[
              for (final item in _items) ...[
                _WalletCard(
                  item: item,
                  onTap: () => _openWallet(item.wallet),
                  onRetry: _load,
                ),
                const SizedBox(height: 12),
              ],
              const SizedBox(height: 2),
              SecondaryButton(
                onPressed: _openCreate,
                icon: Icons.add_rounded,
                label: context.tr('开通新币种钱包', 'Open another wallet'),
              ),
            ],
          ],
        ),
      ),
    );
  }
}

class _WalletCard extends StatelessWidget {
  const _WalletCard({
    required this.item,
    required this.onTap,
    required this.onRetry,
  });

  final _WalletItem item;
  final VoidCallback onTap;
  final VoidCallback onRetry;

  @override
  Widget build(BuildContext context) {
    final wallet = item.wallet;
    final visual = CurrencyVisual.of(wallet.currency);
    final balance = item.balance;
    final balanceText = balance != null
        ? formatMoney(balance)
        : (item.error.isNotEmpty ? '—' : context.tr('加载中…', 'Loading…'));
    final radius = BorderRadius.circular(FocusRadii.card);
    return DecoratedBox(
      decoration: BoxDecoration(
        color: FocusColors.canvas,
        borderRadius: radius,
        border: Border.all(color: FocusColors.line),
        boxShadow: FocusShadows.soft,
      ),
      child: Material(
        color: Colors.transparent,
        child: InkWell(
          borderRadius: radius,
          onTap: onTap,
          splashColor: visual.ink.withAlpha(16),
          highlightColor: visual.ink.withAlpha(8),
          child: ClipRRect(
            borderRadius: radius,
            child: Stack(
              children: [
                Positioned(
                  right: -34,
                  top: -44,
                  child: Container(
                    width: 150,
                    height: 150,
                    decoration: BoxDecoration(
                      color: visual.wash.withAlpha(200),
                      shape: BoxShape.circle,
                    ),
                  ),
                ),
                Padding(
                  padding: const EdgeInsets.all(18),
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      Row(
                        children: [
                          ExcludeSemantics(
                            child: CurrencyStamp(
                              currency: wallet.currency,
                              size: 44,
                            ),
                          ),
                          const SizedBox(width: 12),
                          Expanded(
                            child: Text(
                              wallet.currency,
                              style: Theme.of(context).textTheme.titleLarge,
                            ),
                          ),
                          Container(
                            width: 32,
                            height: 32,
                            decoration: BoxDecoration(
                              color: FocusColors.canvas.withAlpha(210),
                              shape: BoxShape.circle,
                              border: Border.all(color: FocusColors.line),
                            ),
                            child: const Icon(
                              Icons.chevron_right_rounded,
                              size: 18,
                              color: FocusColors.inkSoft,
                            ),
                          ),
                        ],
                      ),
                      const SizedBox(height: 14),
                      Text(
                        balanceText,
                        key: Key('wallet-balance-${wallet.id}'),
                        style: const TextStyle(
                          fontFamily: kFocusFontFamily,
                          fontFamilyFallback: kFocusFontFallback,
                          color: FocusColors.ink,
                          fontSize: 32,
                          fontWeight: FontWeight.w800,
                          height: 1.1,
                          letterSpacing: -0.6,
                          fontFeatures: [FontFeature.tabularFigures()],
                        ),
                      ),
                      if (item.error.isNotEmpty) ...[
                        const SizedBox(height: 6),
                        Row(
                          children: [
                            Expanded(
                              child: Text(
                                item.error,
                                style: const TextStyle(
                                  fontFamily: kFocusFontFamily,
                                  fontFamilyFallback: kFocusFontFallback,
                                  fontSize: 12,
                                  fontWeight: FontWeight.w600,
                                  color: FocusColors.error,
                                ),
                              ),
                            ),
                            TextButton(
                              key: Key('wallet-retry-${wallet.id}'),
                              onPressed: onRetry,
                              style: TextButton.styleFrom(
                                foregroundColor: FocusColors.accentDeep,
                                minimumSize: const Size(44, 44),
                                padding:
                                    const EdgeInsets.symmetric(horizontal: 8),
                                tapTargetSize: MaterialTapTargetSize.padded,
                              ),
                              child: Text(
                                context.tr('重试', 'Retry'),
                                style: const TextStyle(
                                  fontFamily: kFocusFontFamily,
                                  fontFamilyFallback: kFocusFontFallback,
                                  fontSize: 12,
                                  fontWeight: FontWeight.w700,
                                ),
                              ),
                            ),
                          ],
                        ),
                      ],
                      const SizedBox(height: 10),
                      const DashedDivider(height: 10),
                      const SizedBox(height: 2),
                      Row(
                        children: [
                          const Icon(Icons.tag_rounded,
                              size: 14, color: FocusColors.inkFaint),
                          const SizedBox(width: 4),
                          Expanded(
                            child: Row(
                              mainAxisAlignment: MainAxisAlignment.spaceBetween,
                              children: [
                                Flexible(
                                  child: Text(
                                    shortId(wallet.id),
                                    maxLines: 1,
                                    overflow: TextOverflow.ellipsis,
                                    style:
                                        Theme.of(context).textTheme.bodySmall,
                                  ),
                                ),
                                const SizedBox(width: 8),
                                Row(
                                  mainAxisSize: MainAxisSize.min,
                                  children: [
                                    Flexible(
                                      child: Text(
                                        context.tr('查看明细', 'Details'),
                                        maxLines: 1,
                                        overflow: TextOverflow.ellipsis,
                                        style: TextStyle(
                                          fontFamily: kFocusFontFamily,
                                          fontFamilyFallback:
                                              kFocusFontFallback,
                                          color: visual.ink,
                                          fontSize: 12,
                                          fontWeight: FontWeight.w700,
                                        ),
                                      ),
                                    ),
                                    const SizedBox(width: 2),
                                    Icon(Icons.arrow_forward_rounded,
                                        size: 14, color: visual.ink),
                                  ],
                                ),
                              ],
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
        ),
      ),
    );
  }
}
