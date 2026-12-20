import 'package:flutter/material.dart';

import '../../app_services.dart';
import '../../core/api/api_exception.dart';
import '../../core/format.dart';
import '../../core/localization/app_strings.dart';
import '../../core/money.dart';
import '../../core/widgets/empty_state.dart';
import '../../core/widgets/error_banner.dart';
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
      backgroundColor: Colors.white,
      shape: const RoundedRectangleBorder(
        borderRadius: BorderRadius.vertical(top: Radius.circular(24)),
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
      backgroundColor: Colors.white,
      shape: const RoundedRectangleBorder(
        borderRadius: BorderRadius.vertical(top: Radius.circular(24)),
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
    final scheme = Theme.of(context).colorScheme;
    final email = AppScope.of(context).session.user?.email ?? '';
    return Scaffold(
      appBar: AppBar(
        title: Text(context.tr('钱包', 'Wallets')),
        actions: [
          IconButton(
            key: const Key('adopt-wallet-action'),
            tooltip: context.tr('关联已有钱包', 'Link existing wallet'),
            onPressed: _openAdopt,
            icon: const Icon(Icons.link),
          ),
          IconButton(
            tooltip: context.tr('刷新', 'Refresh'),
            onPressed: _load,
            icon: const Icon(Icons.refresh),
          ),
        ],
      ),
      body: RefreshIndicator(
        onRefresh: _load,
        child: ListView(
          physics: const AlwaysScrollableScrollPhysics(),
          padding: const EdgeInsets.fromLTRB(16, 4, 16, 24),
          children: [
            Padding(
              padding: const EdgeInsets.fromLTRB(4, 0, 4, 14),
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Text(
                    email.isEmpty
                        ? context.tr('我的钱包', 'My wallets')
                        : context.tr('你好，$email', 'Hello, $email'),
                    maxLines: 1,
                    overflow: TextOverflow.ellipsis,
                    style: const TextStyle(
                        fontSize: 15, fontWeight: FontWeight.w700),
                  ),
                  const SizedBox(height: 4),
                  Text(
                    _loading
                        ? context.tr('正在加载钱包…', 'Loading wallets…')
                        : context.tr('已开通 ${_items.length} 个钱包 · 下拉刷新余额',
                            '${_items.length} wallets · pull to refresh balances'),
                    style:
                        TextStyle(fontSize: 12, color: scheme.onSurfaceVariant),
                  ),
                ],
              ),
            ),
            if (_error.isNotEmpty) ...[
              ErrorBanner(message: _error),
              const SizedBox(height: 12),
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
              const SizedBox(height: 4),
              OutlinedButton.icon(
                onPressed: _openCreate,
                icon: const Icon(Icons.add),
                label: Text(context.tr('开通新币种钱包', 'Open another wallet')),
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

  static List<Color> _gradientFor(String currency) {
    switch (currency) {
      case 'USD':
        return const [Color(0xFF2358E8), Color(0xFF5B8CFF)];
      case 'EUR':
        return const [Color(0xFF6D28D9), Color(0xFF9F67FF)];
      case 'GBP':
        return const [Color(0xFF115E59), Color(0xFF0D9488)];
      case 'JPY':
        return const [Color(0xFF9F1239), Color(0xFFE11D48)];
      case 'KWD':
        return const [Color(0xFF92400E), Color(0xFFD97706)];
      default:
        return const [Color(0xFF334155), Color(0xFF64748B)];
    }
  }

  @override
  Widget build(BuildContext context) {
    final wallet = item.wallet;
    final balance = item.balance;
    final balanceText = balance != null
        ? formatMoney(balance)
        : (item.error.isNotEmpty ? '—' : context.tr('加载中…', 'Loading…'));
    final radius = BorderRadius.circular(22);
    return DecoratedBox(
      decoration: BoxDecoration(
        gradient: LinearGradient(
          colors: _gradientFor(wallet.currency),
          begin: Alignment.topLeft,
          end: Alignment.bottomRight,
        ),
        borderRadius: radius,
        boxShadow: const [
          BoxShadow(
              color: Color(0x1F1B2559), blurRadius: 20, offset: Offset(0, 10)),
        ],
      ),
      child: Material(
        color: Colors.transparent,
        child: InkWell(
          borderRadius: radius,
          onTap: onTap,
          child: Padding(
            padding: const EdgeInsets.all(20),
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Row(
                  children: [
                    Container(
                      padding: const EdgeInsets.symmetric(
                          horizontal: 10, vertical: 5),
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
                          letterSpacing: 0.5,
                        ),
                      ),
                    ),
                    const Spacer(),
                    const Icon(Icons.chevron_right, color: Colors.white70),
                  ],
                ),
                const SizedBox(height: 20),
                Text(
                  balanceText,
                  key: Key('wallet-balance-${wallet.id}'),
                  style: const TextStyle(
                    color: Colors.white,
                    fontSize: 30,
                    fontWeight: FontWeight.w800,
                    letterSpacing: -0.5,
                  ),
                ),
                if (item.error.isNotEmpty) ...[
                  const SizedBox(height: 4),
                  Row(
                    children: [
                      Expanded(
                        child: Text(
                          item.error,
                          style: const TextStyle(
                              color: Color(0xFFFFE0DD), fontSize: 12),
                        ),
                      ),
                      TextButton(
                        key: Key('wallet-retry-${wallet.id}'),
                        onPressed: onRetry,
                        style: TextButton.styleFrom(
                          foregroundColor: Colors.white,
                          minimumSize: const Size(44, 44),
                          padding: const EdgeInsets.symmetric(horizontal: 8),
                          tapTargetSize: MaterialTapTargetSize.padded,
                        ),
                        child: Text(
                          context.tr('重试', 'Retry'),
                          style: const TextStyle(
                              fontSize: 12, fontWeight: FontWeight.w600),
                        ),
                      ),
                    ],
                  ),
                ],
                const SizedBox(height: 14),
                Row(
                  children: [
                    const Icon(Icons.tag, size: 14, color: Colors.white70),
                    const SizedBox(width: 4),
                    Expanded(
                      child: Text(
                        shortId(wallet.id),
                        maxLines: 1,
                        overflow: TextOverflow.ellipsis,
                        style: const TextStyle(
                            color: Colors.white70, fontSize: 12),
                      ),
                    ),
                    const SizedBox(width: 8),
                    Flexible(
                      child: Text(
                        context.tr('查看明细', 'View details'),
                        textAlign: TextAlign.right,
                        style: const TextStyle(
                          color: Colors.white70,
                          fontSize: 12,
                          fontWeight: FontWeight.w600,
                        ),
                      ),
                    ),
                  ],
                ),
              ],
            ),
          ),
        ),
      ),
    );
  }
}
