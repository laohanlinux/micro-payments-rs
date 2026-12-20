import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../../app_services.dart';
import '../../core/api/api_exception.dart';
import '../../core/format.dart';
import '../../core/widgets/app_card.dart';
import '../../core/widgets/error_banner.dart';
import '../../core/widgets/info_note.dart';
import '../../core/widgets/primary_button.dart';
import 'models.dart';

class StatementSheet extends StatefulWidget {
  const StatementSheet({super.key, required this.wallet});

  final Wallet wallet;

  @override
  State<StatementSheet> createState() => _StatementSheetState();
}

class _StatementSheetState extends State<StatementSheet> {
  static const List<(int, String)> _ranges = [
    (7, '近 7 天'),
    (30, '近 30 天'),
    (90, '近 90 天'),
    (365, '近 1 年'),
  ];

  int _days = 30;
  bool _started = false;
  bool _loading = true;
  String _error = '';
  String _csv = '';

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
        _error = '账单生成失败，请稍后重试';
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
    });
    _fetch();
  }

  Future<void> _copyCsv() async {
    if (_csv.isEmpty) return;
    final messenger = ScaffoldMessenger.of(context);
    await Clipboard.setData(ClipboardData(text: _csv));
    if (!mounted) return;
    messenger.showSnackBar(const SnackBar(content: Text('CSV 已复制到剪贴板')));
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
    final scheme = Theme.of(context).colorScheme;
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
                width: 40,
                height: 4,
                decoration: BoxDecoration(
                  color: scheme.outlineVariant,
                  borderRadius: BorderRadius.circular(2),
                ),
              ),
            ),
            const SizedBox(height: 16),
            Row(
              children: [
                const Expanded(
                  child: Text(
                    '导出账单',
                    style: TextStyle(fontSize: 20, fontWeight: FontWeight.w700),
                  ),
                ),
                IconButton(
                  tooltip: '关闭',
                  onPressed: () => Navigator.of(context).pop(),
                  icon: const Icon(Icons.close),
                ),
              ],
            ),
            Text(
              '${widget.wallet.currency} 钱包 · ${shortId(widget.wallet.id)} · 账单区间最长 12 个月',
              style: TextStyle(fontSize: 13, color: scheme.onSurfaceVariant),
            ),
            const SizedBox(height: 14),
            Wrap(
              spacing: 8,
              runSpacing: 8,
              children: [
                for (final range in _ranges)
                  ChoiceChip(
                    key: Key('statement-range-${range.$1}'),
                    label: Text(range.$2),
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
              PrimaryButton(label: '重试', onPressed: _fetch),
            ] else ...[
              AppCard(
                padding: const EdgeInsets.all(14),
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Row(
                      children: [
                        Expanded(
                          child: Text(
                            '共 $_rowCount 笔流水',
                            maxLines: 1,
                            overflow: TextOverflow.ellipsis,
                            style: const TextStyle(
                                fontSize: 14, fontWeight: FontWeight.w700),
                          ),
                        ),
                        const SizedBox(width: 8),
                        Text(
                          'CSV 预览',
                          style: TextStyle(
                              fontSize: 12, color: scheme.onSurfaceVariant),
                        ),
                      ],
                    ),
                    const SizedBox(height: 10),
                    Container(
                      width: double.infinity,
                      padding: const EdgeInsets.all(10),
                      decoration: BoxDecoration(
                        color: const Color(0xFFF6F8FC),
                        borderRadius: BorderRadius.circular(12),
                      ),
                      child: SingleChildScrollView(
                        scrollDirection: Axis.horizontal,
                        child: SelectableText(
                          _rowCount == 0 ? '所选区间暂无流水' : _preview,
                          style: const TextStyle(
                            fontSize: 11,
                            height: 1.5,
                            fontFamily: 'monospace',
                          ),
                        ),
                      ),
                    ),
                  ],
                ),
              ),
              const SizedBox(height: 12),
              const InfoNote(
                  message: '网关通过附件响应返回 CSV，本应用展示预览并支持复制；接入文件分享插件后可直接保存文件。'),
              const SizedBox(height: 16),
              PrimaryButton(
                label: '复制 CSV',
                icon: Icons.copy,
                onPressed: _rowCount == 0 ? null : _copyCsv,
              ),
            ],
          ],
        ),
      ),
    );
  }
}
