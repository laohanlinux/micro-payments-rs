import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../../app_services.dart';
import '../../core/api/api_exception.dart';
import '../../core/format.dart';
import '../../core/localization/app_strings.dart';
import '../../core/widgets/app_card.dart';
import '../../core/widgets/error_banner.dart';
import '../../core/widgets/focus_ornaments.dart';
import '../../core/widgets/info_note.dart';
import '../../core/widgets/primary_button.dart';
import '../../theme.dart';
import 'models.dart';

class StatementSheet extends StatefulWidget {
  const StatementSheet({super.key, required this.wallet});

  final Wallet wallet;

  @override
  State<StatementSheet> createState() => _StatementSheetState();
}

class _StatementSheetState extends State<StatementSheet> {
  static const List<(int, String, String)> _ranges = [
    (7, '近 7 天', 'Last 7 days'),
    (30, '近 30 天', 'Last 30 days'),
    (90, '近 90 天', 'Last 90 days'),
    (365, '近 1 年', 'Last year'),
  ];

  int _days = 30;
  bool _started = false;
  bool _loading = true;
  String _error = '';
  String _csv = '';
  bool _copied = false;

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    if (_started) return;
    _started = true;
    _fetch();
  }

  Future<void> _fetch() async {
    final services = AppScope.of(context);
    final now = DateTime.now();
    final today = DateTime(now.year, now.month, now.day);
    final from = today.subtract(Duration(days: _days - 1));
    try {
      final csv = await services.walletRepository.statementCsv(
        walletId: widget.wallet.id,
        from: from,
        to: today,
      );
      if (!mounted) return;
      setState(() {
        _csv = csv;
        _loading = false;
        _error = '';
      });
    } on ApiException catch (error) {
      if (!mounted) return;
      setState(() {
        _error = error.displayMessage;
        _loading = false;
      });
    } catch (_) {
      if (!mounted) return;
      setState(() {
        _error = AppStrings.current
            .t('账单生成失败，请稍后重试', 'Failed to build statement; please try again');
        _loading = false;
      });
    }
  }

  void _selectRange(int days) {
    if (_loading || _days == days) return;
    setState(() {
      _days = days;
      _loading = true;
      _error = '';
      _csv = '';
      _copied = false;
    });
    _fetch();
  }

  Future<void> _copyCsv() async {
    if (_csv.isEmpty) return;
    await Clipboard.setData(ClipboardData(text: _csv));
    if (!mounted) return;
    setState(() => _copied = true);
  }

  int get _rowCount {
    final lines = _csv
        .trim()
        .split('\n')
        .where((line) => line.trim().isNotEmpty)
        .toList();
    return lines.length <= 1 ? 0 : lines.length - 1;
  }

  String get _preview {
    final lines = _csv
        .trim()
        .split('\n')
        .where((line) => line.trim().isNotEmpty)
        .toList();
    return lines.take(8).join('\n');
  }

  @override
  Widget build(BuildContext context) {
    return Padding(
      padding: EdgeInsets.fromLTRB(
          20, 12, 20, 20 + MediaQuery.viewInsetsOf(context).bottom),
      child: SingleChildScrollView(
        child: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            Center(
              child: Container(
                width: 44,
                height: 4,
                decoration: BoxDecoration(
                  color: FocusColors.lineStrong,
                  borderRadius: BorderRadius.circular(FocusRadii.pill),
                ),
              ),
            ),
            const SizedBox(height: 16),
            Row(
              children: [
                Expanded(
                  child: Text(
                    context.tr('导出账单', 'Export statement'),
                    style: Theme.of(context).textTheme.headlineMedium,
                  ),
                ),
                SoftIconButton(
                  tooltip: context.tr('关闭', 'Close'),
                  onPressed: () => Navigator.of(context).pop(),
                  icon: Icons.close_rounded,
                ),
              ],
            ),
            Text(
              context.tr(
                  '${widget.wallet.currency} 钱包 · ${shortId(widget.wallet.id)} · 账单区间最长 12 个月',
                  '${widget.wallet.currency} wallet · ${shortId(widget.wallet.id)} · up to 12 months'),
              style: Theme.of(context).textTheme.bodyMedium,
            ),
            const SizedBox(height: 14),
            Wrap(
              spacing: 8,
              runSpacing: 8,
              children: [
                for (final range in _ranges)
                  ChoiceChip(
                    key: Key('statement-range-${range.$1}'),
                    label: Text(context.tr(range.$2, range.$3)),
                    selected: _days == range.$1,
                    onSelected: _loading ? null : (_) => _selectRange(range.$1),
                  ),
              ],
            ),
            const SizedBox(height: 16),
            if (_loading)
              const Padding(
                padding: EdgeInsets.symmetric(vertical: 40),
                child: Center(child: CircularProgressIndicator()),
              )
            else if (_error.isNotEmpty) ...[
              ErrorBanner(message: _error),
              const SizedBox(height: 12),
              PrimaryButton(
                  label: context.tr('重试', 'Retry'), onPressed: _fetch),
            ] else ...[
              AppCard(
                color: FocusColors.paper,
                padding: const EdgeInsets.all(16),
                borderRadius: 22,
                shadow: FocusShadows.subtle,
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Row(
                      children: [
                        Expanded(
                          child: Text(
                            context.tr(
                                '共 $_rowCount 笔流水', '$_rowCount entries'),
                            maxLines: 1,
                            overflow: TextOverflow.ellipsis,
                            style: Theme.of(context).textTheme.titleSmall,
                          ),
                        ),
                        const SizedBox(width: 8),
                        Text(
                          context.tr('CSV 预览', 'CSV preview'),
                          style: Theme.of(context).textTheme.bodySmall,
                        ),
                      ],
                    ),
                    const SizedBox(height: 8),
                    const DashedDivider(height: 12),
                    const SizedBox(height: 8),
                    Container(
                      width: double.infinity,
                      padding: const EdgeInsets.all(12),
                      decoration: BoxDecoration(
                        color: FocusColors.canvas,
                        borderRadius: BorderRadius.circular(14),
                        border: Border.all(color: FocusColors.line),
                      ),
                      child: SingleChildScrollView(
                        scrollDirection: Axis.horizontal,
                        child: SelectableText(
                          _rowCount == 0
                              ? context.tr(
                                  '所选区间暂无流水', 'No entries in this range')
                              : _preview,
                          style: const TextStyle(
                            fontFamily: 'monospace',
                            fontSize: 11,
                            height: 1.5,
                            color: FocusColors.inkSoft,
                          ),
                        ),
                      ),
                    ),
                  ],
                ),
              ),
              const SizedBox(height: 12),
              InfoNote(
                  message: context.tr(
                      '网关通过附件响应返回 CSV，本应用展示预览并支持复制；接入文件分享插件后可直接保存文件。',
                      'The gateway returns CSV as an attachment; this app previews and copies it. A share plugin can save it as a file.')),
              const SizedBox(height: 16),
              PrimaryButton(
                label: context.tr('复制 CSV', 'Copy CSV'),
                icon: Icons.copy_rounded,
                onPressed: _rowCount == 0 ? null : _copyCsv,
              ),
              if (_copied) ...[
                const SizedBox(height: 10),
                Row(
                  mainAxisAlignment: MainAxisAlignment.center,
                  children: [
                    const Icon(Icons.check_circle_rounded,
                        size: 16, color: FocusColors.greenDeep),
                    const SizedBox(width: 6),
                    Flexible(
                      child: Text(
                        context.tr('CSV 已复制到剪贴板', 'CSV copied to clipboard'),
                        style: const TextStyle(
                          fontFamily: kFocusFontFamily,
                          fontFamilyFallback: kFocusFontFallback,
                          fontSize: 12,
                          fontWeight: FontWeight.w700,
                          color: FocusColors.greenDeep,
                        ),
                      ),
                    ),
                  ],
                ),
              ],
            ],
          ],
        ),
      ),
    );
  }
}
