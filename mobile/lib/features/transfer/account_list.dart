import 'package:flutter/material.dart';

import '../../core/format.dart';
import '../../core/localization/app_strings.dart';
import '../../theme.dart';
import 'demo_accounts.dart';

class TransferAccountList extends StatelessWidget {
  const TransferAccountList({
    super.key,
    required this.accounts,
    required this.onSelected,
    this.selectedWalletId,
    this.title,
    this.subtitle,
  });

  final List<TransferAccount> accounts;
  final ValueChanged<TransferAccount>? onSelected;
  final String? selectedWalletId;
  final String? title;
  final String? subtitle;

  @override
  Widget build(BuildContext context) {
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Row(
          children: [
            Expanded(
              child: Text(
                title ?? context.tr('账号列表', 'Accounts'),
                style: Theme.of(context).textTheme.titleLarge,
              ),
            ),
            const SizedBox(width: 8),
            Container(
              padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 4),
              decoration: BoxDecoration(
                color: FocusColors.canvas,
                borderRadius: BorderRadius.circular(FocusRadii.pill),
                border: Border.all(color: FocusColors.line),
              ),
              child: Text(
                context.tr(
                    '${accounts.length} 个账号', '${accounts.length} accounts'),
                style: const TextStyle(
                  fontFamily: kFocusFontFamily,
                  fontFamilyFallback: kFocusFontFallback,
                  fontSize: 11,
                  fontWeight: FontWeight.w700,
                  color: FocusColors.inkMuted,
                ),
              ),
            ),
          ],
        ),
        if ((subtitle ?? '').isNotEmpty) ...[
          const SizedBox(height: 2),
          Text(
            subtitle ??
                context.tr('点击账号快速填入收款钱包',
                    'Tap an account to fill the recipient wallet'),
            style: Theme.of(context).textTheme.bodySmall,
          ),
        ],
        const SizedBox(height: 8),
        for (final account in accounts)
          Padding(
            padding: const EdgeInsets.only(bottom: 6),
            child: TransferAccountTile(
              account: account,
              selected: selectedWalletId == account.walletId,
              onTap: onSelected == null ? null : () => onSelected!(account),
            ),
          ),
      ],
    );
  }
}

class TransferAccountTile extends StatelessWidget {
  const TransferAccountTile({
    super.key,
    required this.account,
    required this.selected,
    this.onTap,
  });

  final TransferAccount account;
  final bool selected;
  final VoidCallback? onTap;

  @override
  Widget build(BuildContext context) {
    final visual = CurrencyVisual.of(account.currency);
    final initial =
        account.name.isEmpty ? '?' : account.name.substring(0, 1).toUpperCase();
    final radius = BorderRadius.circular(22);
    return DecoratedBox(
      decoration: BoxDecoration(
        color: selected ? FocusColors.skyWash : FocusColors.canvas,
        borderRadius: radius,
        border: Border.all(
          color:
              selected ? FocusColors.skyDeep.withAlpha(90) : FocusColors.line,
        ),
        boxShadow: FocusShadows.subtle,
      ),
      child: Material(
        color: Colors.transparent,
        child: InkWell(
          key: Key('transfer-account-${account.walletId}'),
          onTap: onTap,
          borderRadius: radius,
          child: Padding(
            padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 9),
            child: Row(
              children: [
                Container(
                  width: 38,
                  height: 38,
                  alignment: Alignment.center,
                  decoration: BoxDecoration(
                    color: visual.wash,
                    shape: BoxShape.circle,
                    border: Border.all(color: visual.ink.withAlpha(40)),
                  ),
                  child: Text(
                    initial,
                    style: TextStyle(
                      fontFamily: kFocusFontFamily,
                      fontFamilyFallback: kFocusFontFallback,
                      fontSize: 15,
                      fontWeight: FontWeight.w800,
                      color: visual.ink,
                    ),
                  ),
                ),
                const SizedBox(width: 11),
                Expanded(
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      Row(
                        children: [
                          Flexible(
                            child: Text(
                              account.name,
                              maxLines: 1,
                              overflow: TextOverflow.ellipsis,
                              style: const TextStyle(
                                fontFamily: kFocusFontFamily,
                                fontFamilyFallback: kFocusFontFallback,
                                fontSize: 14,
                                fontWeight: FontWeight.w800,
                                color: FocusColors.ink,
                              ),
                            ),
                          ),
                          const SizedBox(width: 6),
                          Container(
                            padding: const EdgeInsets.symmetric(
                              horizontal: 7,
                              vertical: 2,
                            ),
                            decoration: BoxDecoration(
                              color: visual.wash,
                              borderRadius:
                                  BorderRadius.circular(FocusRadii.pill),
                            ),
                            child: Text(
                              account.currency,
                              style: TextStyle(
                                fontFamily: kFocusFontFamily,
                                fontFamilyFallback: kFocusFontFallback,
                                fontSize: 10,
                                fontWeight: FontWeight.w800,
                                color: visual.ink,
                              ),
                            ),
                          ),
                        ],
                      ),
                      const SizedBox(height: 2),
                      Text(
                        '${account.email} · ${shortId(account.walletId)}',
                        maxLines: 1,
                        overflow: TextOverflow.ellipsis,
                        style: Theme.of(context).textTheme.bodySmall,
                      ),
                    ],
                  ),
                ),
                const SizedBox(width: 6),
                Icon(
                  selected
                      ? Icons.check_circle_rounded
                      : Icons.chevron_right_rounded,
                  size: 20,
                  color:
                      selected ? FocusColors.accentDeep : FocusColors.inkFaint,
                ),
              ],
            ),
          ),
        ),
      ),
    );
  }
}
