import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../../app_services.dart';
import '../../core/format.dart';
import '../../core/localization/app_strings.dart';
import '../../core/localization/locale_controller.dart';
import '../../core/widgets/app_card.dart';
import '../../core/widgets/info_note.dart';
import '../../theme.dart';

class ProfileScreen extends StatelessWidget {
  const ProfileScreen({super.key});

  Future<void> _copy(BuildContext context, String value, String label) async {
    final messenger = ScaffoldMessenger.of(context);
    await Clipboard.setData(ClipboardData(text: value));
    if (!context.mounted) return;
    messenger.showSnackBar(
        SnackBar(content: Text(context.tr('$label 已复制', '$label copied'))));
  }

  Future<void> _confirmLogout(BuildContext context) async {
    final session = AppScope.of(context).session;
    final confirmed = await showDialog<bool>(
      context: context,
      builder: (dialogContext) => AlertDialog(
        title: Text(context.tr('退出登录', 'Sign out')),
        content: Text(context.tr('退出后需要重新输入邮箱和密码。本机记录的钱包列表会保留，方便下次登录查看。',
            'You will need to enter your email and password again. Locally saved wallets stay on this device.')),
        actions: [
          TextButton(
            onPressed: () => Navigator.of(dialogContext).pop(false),
            child: Text(context.tr('取消', 'Cancel')),
          ),
          FilledButton(
            key: const Key('logout-confirm'),
            style: FilledButton.styleFrom(
              backgroundColor: FocusColors.error,
              minimumSize: const Size(96, 44),
            ),
            onPressed: () => Navigator.of(dialogContext).pop(true),
            child: Text(context.tr('退出', 'Sign out')),
          ),
        ],
      ),
    );
    if (confirmed == true) {
      await session.logout();
    }
  }

  @override
  Widget build(BuildContext context) {
    final services = AppScope.of(context);
    final user = services.session.user;
    if (user == null) return const SizedBox.shrink();
    final initial =
        user.email.isEmpty ? '?' : user.email.substring(0, 1).toUpperCase();
    return Scaffold(
      appBar: AppBar(title: Text(context.tr('我的', 'Profile'))),
      body: ListView(
        padding: const EdgeInsets.fromLTRB(20, 6, 20, 24),
        children: [
          AppCard(
            padding: const EdgeInsets.all(14),
            child: Row(
              children: [
                Container(
                  width: 54,
                  height: 54,
                  alignment: Alignment.center,
                  decoration: BoxDecoration(
                    color: FocusColors.accentWash,
                    shape: BoxShape.circle,
                    border: Border.all(
                      color: FocusColors.accentDeep.withAlpha(60),
                      width: 1.4,
                    ),
                  ),
                  child: Text(
                    initial,
                    style: const TextStyle(
                      fontFamily: kFocusFontFamily,
                      fontFamilyFallback: kFocusFontFallback,
                      color: FocusColors.accentDeep,
                      fontSize: 22,
                      fontWeight: FontWeight.w800,
                    ),
                  ),
                ),
                const SizedBox(width: 12),
                Expanded(
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      Text(
                        user.email,
                        maxLines: 1,
                        overflow: TextOverflow.ellipsis,
                        style: const TextStyle(
                          fontFamily: kFocusFontFamily,
                          fontFamilyFallback: kFocusFontFallback,
                          fontSize: 16,
                          fontWeight: FontWeight.w800,
                          color: FocusColors.ink,
                        ),
                      ),
                      const SizedBox(height: 3),
                      Text(
                        context.tr('用户 ID · ${shortId(user.id)}',
                            'User ID · ${shortId(user.id)}'),
                        maxLines: 1,
                        overflow: TextOverflow.ellipsis,
                        style: Theme.of(context).textTheme.bodySmall,
                      ),
                      const SizedBox(height: 2),
                      Text(
                        context.tr('注册于 ${formatDate(user.createdAt)}',
                            'Joined ${formatDate(user.createdAt)}'),
                        style: Theme.of(context).textTheme.bodySmall,
                      ),
                    ],
                  ),
                ),
                IconButton(
                  tooltip: context.tr('复制用户 ID', 'Copy user ID'),
                  onPressed: () =>
                      _copy(context, user.id, context.tr('用户 ID', 'User ID')),
                  icon: const Icon(Icons.copy_outlined, size: 18),
                ),
              ],
            ),
          ),
          const SizedBox(height: 12),
          Padding(
            padding: const EdgeInsets.symmetric(horizontal: 2),
            child: Text(
              context.tr('会话与连接', 'Session & connection'),
              style: const TextStyle(
                fontFamily: kFocusFontFamily,
                fontFamilyFallback: kFocusFontFallback,
                fontSize: 13,
                fontWeight: FontWeight.w800,
                color: FocusColors.ink,
              ),
            ),
          ),
          const SizedBox(height: 6),
          AppCard(
            padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 2),
            borderRadius: 24,
            shadow: FocusShadows.subtle,
            child: Column(
              children: [
                _InfoRow(
                  icon: Icons.cloud_outlined,
                  iconColor: FocusColors.skyDeep,
                  label: context.tr('当前网关', 'Gateway'),
                  value: services.config.apiBaseUrl.toString(),
                ),
                const Divider(height: 1),
                _InfoRow(
                  icon: Icons.verified_user_outlined,
                  iconColor: FocusColors.greenDeep,
                  label: context.tr('登录凭据', 'Credentials'),
                  value: context.tr('令牌保存在系统安全存储中，过期自动刷新',
                      'Tokens are stored in secure storage and refreshed automatically'),
                ),
                const Divider(height: 1),
                _InfoRow(
                  icon: Icons.devices_outlined,
                  iconColor: FocusColors.amberDeep,
                  label: context.tr('本机数据', 'Local data'),
                  value: context.tr('钱包索引、转账跟踪与兑换历史缓存保存在本机',
                      'Wallet index, transfer tracking, and FX history cache stay on this device'),
                ),
              ],
            ),
          ),
          const SizedBox(height: 12),
          Padding(
            padding: const EdgeInsets.symmetric(horizontal: 2),
            child: Text(
              context.tr('语言', 'Language'),
              style: const TextStyle(
                fontFamily: kFocusFontFamily,
                fontFamilyFallback: kFocusFontFallback,
                fontSize: 13,
                fontWeight: FontWeight.w800,
                color: FocusColors.ink,
              ),
            ),
          ),
          const SizedBox(height: 6),
          AppCard(
            padding: const EdgeInsets.all(8),
            borderRadius: 24,
            shadow: FocusShadows.subtle,
            child: ListenableBuilder(
              listenable: services.localeController,
              builder: (context, _) {
                final preference = services.localeController.preference;
                return Wrap(
                  spacing: 6,
                  runSpacing: 6,
                  children: [
                    for (final option in AppLanguage.values)
                      ChoiceChip(
                        key: Key('language-${option.name}'),
                        label: Text(_languageLabel(context, option)),
                        selected: preference == option,
                        onSelected: (_) =>
                            services.localeController.setPreference(option),
                      ),
                  ],
                );
              },
            ),
          ),
          const SizedBox(height: 10),
          AppCard(
            padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 2),
            borderRadius: 24,
            shadow: FocusShadows.subtle,
            child: ListTile(
              key: const Key('logout-button'),
              contentPadding: const EdgeInsets.symmetric(horizontal: 8),
              leading:
                  const Icon(Icons.logout_rounded, color: FocusColors.error),
              title: Text(
                context.tr('退出登录', 'Sign out'),
                style: const TextStyle(
                  fontFamily: kFocusFontFamily,
                  fontFamilyFallback: kFocusFontFallback,
                  color: FocusColors.error,
                  fontWeight: FontWeight.w700,
                ),
              ),
              trailing: const Icon(Icons.chevron_right_rounded),
              onTap: () => _confirmLogout(context),
            ),
          ),
          const SizedBox(height: 10),
          InfoNote(
            message: context.tr(
                '界面显示金额均以最小货币单位整数从服务端传输，客户端只负责按币种精度格式化，不进行浮点运算。',
                'Amounts are transferred as integer minor units and formatted by currency precision without floating point.'),
          ),
          const SizedBox(height: 6),
          Center(
            child: Text(
              context.tr('微付钱包 0.1.0', 'Micro Pay 0.1.0'),
              style: Theme.of(context).textTheme.bodySmall,
            ),
          ),
        ],
      ),
    );
  }
}

String _languageLabel(BuildContext context, AppLanguage language) {
  switch (language) {
    case AppLanguage.system:
      return context.tr('跟随系统', 'System');
    case AppLanguage.zh:
      return '简体中文';
    case AppLanguage.en:
      return 'English';
  }
}

class _InfoRow extends StatelessWidget {
  const _InfoRow({
    required this.icon,
    required this.iconColor,
    required this.label,
    required this.value,
  });

  final IconData icon;
  final Color iconColor;
  final String label;
  final String value;

  @override
  Widget build(BuildContext context) {
    return Padding(
      padding: const EdgeInsets.symmetric(vertical: 9),
      child: Row(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Padding(
            padding: const EdgeInsets.only(top: 1),
            child: Icon(icon, size: 18, color: iconColor),
          ),
          const SizedBox(width: 10),
          SizedBox(
            width: 78,
            child: Text(
              label,
              style: const TextStyle(
                fontFamily: kFocusFontFamily,
                fontFamilyFallback: kFocusFontFallback,
                fontSize: 12,
                fontWeight: FontWeight.w600,
                color: FocusColors.inkMuted,
              ),
            ),
          ),
          Expanded(
            child: Text(
              value,
              textAlign: TextAlign.right,
              style: const TextStyle(
                fontFamily: kFocusFontFamily,
                fontFamilyFallback: kFocusFontFallback,
                fontSize: 12,
                fontWeight: FontWeight.w700,
                height: 1.4,
                color: FocusColors.ink,
              ),
            ),
          ),
        ],
      ),
    );
  }
}
