import 'package:flutter/material.dart';

import '../core/localization/app_strings.dart';
import '../theme.dart';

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
    final destinations = [
      (Icons.account_balance_wallet_rounded, context.tr('钱包', 'Wallets')),
      (Icons.swap_horiz_rounded, context.tr('转账', 'Transfer')),
      (Icons.currency_exchange_rounded, context.tr('兑换', 'Exchange')),
      (Icons.person_rounded, context.tr('我的', 'Profile')),
    ];
    return Scaffold(
      body: IndexedStack(index: _index, children: pages),
      bottomNavigationBar: SafeArea(
        top: false,
        child: Padding(
          padding: const EdgeInsets.fromLTRB(16, 8, 16, 12),
          child: DecoratedBox(
            decoration: BoxDecoration(
              color: FocusColors.canvas,
              borderRadius: BorderRadius.circular(FocusRadii.card),
              border: Border.all(color: FocusColors.line),
              boxShadow: FocusShadows.soft,
            ),
            child: Padding(
              padding: const EdgeInsets.all(6),
              child: Row(
                children: [
                  for (var index = 0; index < destinations.length; index++)
                    Expanded(
                      child: _NavItem(
                        icon: destinations[index].$1,
                        label: destinations[index].$2,
                        selected: _index == index,
                        onTap: () => setState(() => _index = index),
                      ),
                    ),
                ],
              ),
            ),
          ),
        ),
      ),
    );
  }
}

class _NavItem extends StatelessWidget {
  const _NavItem({
    required this.icon,
    required this.label,
    required this.selected,
    required this.onTap,
  });

  final IconData icon;
  final String label;
  final bool selected;
  final VoidCallback onTap;

  @override
  Widget build(BuildContext context) {
    final reduceMotion =
        MediaQuery.maybeOf(context)?.disableAnimations ?? false;
    return Semantics(
      button: true,
      selected: selected,
      label: label,
      excludeSemantics: true,
      child: Material(
        color: Colors.transparent,
        child: InkWell(
          onTap: onTap,
          borderRadius: BorderRadius.circular(FocusRadii.pill),
          child: AnimatedContainer(
            duration: reduceMotion
                ? Duration.zero
                : const Duration(milliseconds: 240),
            curve: kFocusCurve,
            padding: const EdgeInsets.symmetric(vertical: 7, horizontal: 4),
            decoration: BoxDecoration(
              color: selected ? FocusColors.accentWash : Colors.transparent,
              borderRadius: BorderRadius.circular(FocusRadii.pill),
            ),
            child: Column(
              mainAxisSize: MainAxisSize.min,
              children: [
                Icon(
                  icon,
                  size: 22,
                  color:
                      selected ? FocusColors.accentDeep : FocusColors.inkMuted,
                ),
                const SizedBox(height: 2),
                Text(
                  label,
                  maxLines: 1,
                  overflow: TextOverflow.ellipsis,
                  style: TextStyle(
                    fontFamily: kFocusFontFamily,
                    fontFamilyFallback: kFocusFontFallback,
                    fontSize: 11,
                    fontWeight: selected ? FontWeight.w800 : FontWeight.w600,
                    color: selected ? FocusColors.ink : FocusColors.inkMuted,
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
