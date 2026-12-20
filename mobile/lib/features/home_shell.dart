import 'package:flutter/material.dart';

import '../core/localization/app_strings.dart';

import 'fx/fx_screen.dart';
import 'profile/profile_screen.dart';
import 'transfer/transfer_list_screen.dart';
import 'wallet/wallet_list_screen.dart';

class HomeShell extends StatefulWidget {
  const HomeShell({super.key});

  @override
  State<HomeShell> createState() => _HomeShellState();
}

class _HomeShellState extends State<HomeShell> {
  int _index = 0;

  void _openWallets() {
    if (_index != 0) {
      setState(() => _index = 0);
    }
  }

  @override
  Widget build(BuildContext context) {
    final pages = [
      const WalletListScreen(),
      TransferListScreen(onOpenWallets: _openWallets),
      FxScreen(onOpenWallets: _openWallets),
      const ProfileScreen(),
    ];
    return Scaffold(
      body: IndexedStack(index: _index, children: pages),
      bottomNavigationBar: NavigationBar(
        selectedIndex: _index,
        onDestinationSelected: (index) => setState(() => _index = index),
        destinations: [
          NavigationDestination(
            icon: const Icon(Icons.account_balance_wallet_outlined),
            selectedIcon: const Icon(Icons.account_balance_wallet),
            label: context.tr('钱包', 'Wallets'),
          ),
          NavigationDestination(
            icon: const Icon(Icons.swap_horiz_outlined),
            selectedIcon: const Icon(Icons.swap_horiz),
            label: context.tr('转账', 'Transfer'),
          ),
          NavigationDestination(
            icon: const Icon(Icons.currency_exchange_outlined),
            selectedIcon: const Icon(Icons.currency_exchange),
            label: context.tr('兑换', 'Exchange'),
          ),
          NavigationDestination(
            icon: const Icon(Icons.person_outline),
            selectedIcon: const Icon(Icons.person),
            label: context.tr('我的', 'Profile'),
          ),
        ],
      ),
    );
  }
}
