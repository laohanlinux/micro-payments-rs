import 'package:flutter/material.dart';

import '../../core/localization/app_strings.dart';
import '../../core/widgets/focus_ornaments.dart';

class BrandHeader extends StatelessWidget {
  const BrandHeader({
    super.key,
    required this.subtitle,
    this.compact = false,
  });

  final String subtitle;
  final bool compact;

  @override
  Widget build(BuildContext context) {
    final shortViewport = MediaQuery.sizeOf(context).height < 720;
    final useCompact = compact || shortViewport;
    return Column(
      children: [
        KeepsakeHero(compact: useCompact),
        const SizedBox(height: 6),
        Row(
          mainAxisAlignment: MainAxisAlignment.center,
          children: [
            const BrandMark(size: 34),
            const SizedBox(width: 10),
            Flexible(
              child: Text(
                context.tr('微付钱包', 'Micro Pay'),
                maxLines: 1,
                overflow: TextOverflow.ellipsis,
                style: Theme.of(context).textTheme.headlineLarge,
              ),
            ),
          ],
        ),
        const SizedBox(height: 8),
        Text(
          subtitle,
          textAlign: TextAlign.center,
          style: Theme.of(context).textTheme.bodyMedium,
        ),
      ],
    );
  }
}
