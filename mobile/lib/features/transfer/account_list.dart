import 'package:flutter/material.dart';

import '../../core/format.dart';
import '../../core/localization/app_strings.dart';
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
    final scheme = Theme.of(context).colorScheme;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Row(
          children: [
            Expanded(
              child: Text(
                title ?? context.tr('账号列表', 'Accounts'),
                style:
                    const TextStyle(fontSize: 14, fontWeight: FontWeight.w700),
              ),
            ),
            const SizedBox(width: 8),
            Text(
              context.tr(
                  '${accounts.length} 个账号', '${accounts.length} accounts'),
              style: TextStyle(fontSize: 11, color: scheme.onSurfaceVariant),
            ),
          ],
        ),
        if ((subtitle ?? '').isNotEmpty) ...[
          const SizedBox(height: 4),
          Text(
            subtitle ??
                context.tr('点击账号快速填入收款钱包',
                    'Tap an account to fill the recipient wallet'),
            style: TextStyle(fontSize: 12, color: scheme.onSurfaceVariant),
          ),
        ],
        const SizedBox(height: 10),
        for (final account in accounts)
          Padding(
            padding: const EdgeInsets.only(bottom: 8),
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
    final scheme = Theme.of(context).colorScheme;
    final initial =
        account.name.isEmpty ? '?' : account.name.substring(0, 1).toUpperCase();
    return Material(
      color: selected ? scheme.primary.withAlpha(14) : const Color(0xFFF8FAFC),
      borderRadius: BorderRadius.circular(14),
      child: InkWell(
        key: Key('transfer-account-${account.walletId}'),
        onTap: onTap,
        borderRadius: BorderRadius.circular(14),
        child: Container(
          padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 10),
          decoration: BoxDecoration(
            borderRadius: BorderRadius.circular(14),
            border: Border.all(
              color: selected ? scheme.primary : const Color(0xFFE2E8F0),
            ),
          ),
          child: Row(
            children: [
              CircleAvatar(
                radius: 18,
                backgroundColor: scheme.primary.withAlpha(20),
                child: Text(
                  initial,
                  style: TextStyle(
                    fontSize: 14,
                    fontWeight: FontWeight.w700,
                    color: scheme.primary,
                  ),
                ),
              ),
              const SizedBox(width: 10),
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
                              fontSize: 14,
                              fontWeight: FontWeight.w700,
                            ),
                          ),
                        ),
                        const SizedBox(width: 6),
                        Container(
                          padding: const EdgeInsets.symmetric(
                            horizontal: 6,
                            vertical: 2,
                          ),
                          decoration: BoxDecoration(
                            color: scheme.primary.withAlpha(16),
                            borderRadius: BorderRadius.circular(6),
                          ),
                          child: Text(
                            account.currency,
                            style: TextStyle(
                              fontSize: 10,
                              fontWeight: FontWeight.w700,
                              color: scheme.primary,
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
                      style: TextStyle(
                        fontSize: 11,
                        color: scheme.onSurfaceVariant,
                      ),
                    ),
                  ],
                ),
              ),
              if (selected)
                Icon(Icons.check_circle, size: 20, color: scheme.primary)
              else
                Icon(Icons.chevron_right, color: scheme.onSurfaceVariant),
            ],
          ),
        ),
      ),
    );
  }
}
