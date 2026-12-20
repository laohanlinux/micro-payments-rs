import 'package:flutter/material.dart';

import '../../core/localization/app_strings.dart';
import '../../core/widgets/focus_ornaments.dart';
import '../../theme.dart';

class SplashScreen extends StatelessWidget {
  const SplashScreen({super.key});

  @override
  Widget build(BuildContext context) {
    return Scaffold(
      body: SafeArea(
        child: Center(
          child: SingleChildScrollView(
            padding: const EdgeInsets.all(24),
            child: Column(
              mainAxisSize: MainAxisSize.min,
              children: [
                const KeepsakeHero(compact: true),
                const SizedBox(height: 8),
                Row(
                  mainAxisAlignment: MainAxisAlignment.center,
                  children: [
                    const BrandMark(size: 36),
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
                  context.tr(
                    '把每一笔钱，收进一本小旅行手账',
                    'A small travel journal for your money',
                  ),
                  textAlign: TextAlign.center,
                  style: Theme.of(context).textTheme.bodyMedium,
                ),
                const SizedBox(height: 24),
                const SizedBox(
                  width: 22,
                  height: 22,
                  child: CircularProgressIndicator(
                    strokeWidth: 2.4,
                    color: FocusColors.accentDeep,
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
