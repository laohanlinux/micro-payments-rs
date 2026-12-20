import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../../app_services.dart';
import '../../core/format.dart';
import '../../core/localization/app_strings.dart';
import '../../core/localization/locale_controller.dart';
import '../../core/widgets/app_card.dart';
import '../../core/widgets/info_note.dart';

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
        shape: RoundedRectangleBorder(borderRadius: BorderRadius.circular(20)),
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
    final scheme = Theme.of(context).colorScheme;
    final initial =
        user.email.isEmpty ? '?' : user.email.substring(0, 1).toUpperCase();
    return Scaffold(
      appBar: AppBar(title: Text(context.tr('我的', 'Profile'))),
      body: ListView(
        padding: const EdgeInsets.fromLTRB(16, 4, 16, 28),
        children: [
          AppCard(
            padding: const EdgeInsets.all(20),
            child: Row(
              children: [
                Container(
                  width: 58,
                  height: 58,
                  alignment: Alignment.center,
                  decoration: const BoxDecoration(
                    gradient: LinearGradient(
                      colors: [Color(0xFF2358E8), Color(0xFF5B8CFF)],
                      begin: Alignment.topLeft,
                      end: Alignment.bottomRight,
                    ),
                    shape: BoxShape.circle,
                  ),
                  child: Text(
                    initial,
                    style: const TextStyle(
                      color: Colors.white,
                      fontSize: 24,
                      fontWeight: FontWeight.w800,
                    ),
                  ),
                ),
                const SizedBox(width: 14),
                Expanded(
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      Text(
                        user.email,
                        maxLines: 1,
                        overflow: TextOverflow.ellipsis,
                        style: const TextStyle(
                            fontSize: 16, fontWeight: FontWeight.w700),
                      ),
                      const SizedBox(height: 4),
                      Text(
                        context.tr('用户 ID · ${shortId(user.id)}',
                            'User ID · ${shortId(user.id)}'),
                        style: TextStyle(
                            fontSize: 12, color: scheme.onSurfaceVariant),
                      ),
                      const SizedBox(height: 2),
                      Text(
                        context.tr('注册于 ${formatDate(user.createdAt)}',
                            'Joined ${formatDate(user.createdAt)}'),
                        style: TextStyle(
                            fontSize: 12, color: scheme.onSurfaceVariant),
                      ),
                    ],
                  ),
                ),
                IconButton(
                  tooltip: context.tr('复制用户 ID', 'Copy user ID'),
                  onPressed: () =>
                      _copy(context, user.id, context.tr('用户 ID', 'User ID')),
                  icon: const Icon(Icons.copy_outlined),
                ),
              ],
            ),
          ),
          const SizedBox(height: 16),
          Text(
            context.tr('会话与连接', 'Session & connection'),
            style: TextStyle(
              fontSize: 13,
              fontWeight: FontWeight.w700,
              color: scheme.onSurfaceVariant,
            ),
          ),
          const SizedBox(height: 8),
          AppCard(
            padding: const EdgeInsets.symmetric(horizontal: 16, vertical: 4),
            child: Column(
              children: [
                _InfoRow(
                  icon: Icons.cloud_outlined,
                  label: context.tr('当前网关', 'Gateway'),
                  value: services.config.apiBaseUrl.toString(),
                ),
                const Divider(height: 1, color: Color(0xFFEDF0F6)),
                _InfoRow(
                  icon: Icons.verified_user_outlined,
                  label: context.tr('登录凭据', 'Credentials'),
                  value: context.tr('令牌保存在系统安全存储中，过期自动刷新',
                      'Tokens are stored in secure storage and refreshed automatically'),
                ),
                const Divider(height: 1, color: Color(0xFFEDF0F6)),
                _InfoRow(
                  icon: Icons.devices_outlined,
                  label: context.tr('本机数据', 'Local data'),
                  value: context.tr('钱包索引、转账跟踪与兑换历史缓存保存在本机',
                      'Wallet index, transfer tracking, and FX history cache stay on this device'),
                ),
              ],
            ),
          ),
          const SizedBox(height: 16),
          Text(
            context.tr('语言', 'Language'),
            style: TextStyle(
              fontSize: 13,
              fontWeight: FontWeight.w700,
              color: scheme.onSurfaceVariant,
            ),
          ),
          const SizedBox(height: 8),
          AppCard(
            padding: const EdgeInsets.all(12),
            child: ListenableBuilder(
              listenable: services.localeController,
              builder: (context, _) {
                final preference = services.localeController.preference;
                return Wrap(
                  spacing: 8,
                  runSpacing: 8,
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
          const SizedBox(height: 16),
          AppCard(
            padding: const EdgeInsets.symmetric(horizontal: 16, vertical: 4),
            child: ListTile(
              key: const Key('logout-button'),
              contentPadding: EdgeInsets.zero,
              leading: const Icon(Icons.logout, color: Color(0xFFB91C1C)),
              title: Text(
                context.tr('退出登录', 'Sign out'),
                style: const TextStyle(
                    color: Color(0xFFB91C1C), fontWeight: FontWeight.w600),
              ),
              trailing: const Icon(Icons.chevron_right),
              onTap: () => _confirmLogout(context),
            ),
          ),
          const SizedBox(height: 14),
          InfoNote(
            message: context.tr(
                '界面显示金额均以最小货币单位整数从服务端传输，客户端只负责按币种精度格式化，不进行浮点运算。',
                'Amounts are transferred as integer minor units and formatted by currency precision without floating point.'),
          ),
          const SizedBox(height: 8),
          Center(
            child: Text(
              context.tr('微付钱包 0.1.0', 'Micro Pay 0.1.0'),
              style: TextStyle(fontSize: 11, color: scheme.onSurfaceVariant),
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
  const _InfoRow(
      {required this.icon, required this.label, required this.value});

  final IconData icon;
  final String label;
  final String value;

  @override
  Widget build(BuildContext context) {
    final scheme = Theme.of(context).colorScheme;
    return Padding(
      padding: const EdgeInsets.symmetric(vertical: 12),
      child: Row(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Icon(icon, size: 20, color: scheme.primary),
          const SizedBox(width: 12),
          SizedBox(
            width: 76,
            child: Text(
              label,
              style: TextStyle(fontSize: 13, color: scheme.onSurfaceVariant),
            ),
          ),
          Expanded(
            child: Text(
              value,
              textAlign: TextAlign.right,
              style: const TextStyle(
                  fontSize: 12, fontWeight: FontWeight.w600, height: 1.4),
            ),
          ),
        ],
      ),
    );
  }
}
