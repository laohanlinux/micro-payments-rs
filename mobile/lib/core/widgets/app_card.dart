import 'package:flutter/material.dart';

import '../../theme.dart';

class AppCard extends StatelessWidget {
  const AppCard({
    super.key,
    required this.child,
    this.padding = const EdgeInsets.all(20),
    this.onTap,
    this.color,
    this.borderRadius = FocusRadii.card,
    this.borderColor = FocusColors.line,
    this.shadow = FocusShadows.soft,
  });

  final Widget child;
  final EdgeInsetsGeometry padding;
  final VoidCallback? onTap;
  final Color? color;
  final double borderRadius;
  final Color borderColor;
  final List<BoxShadow> shadow;

  @override
  Widget build(BuildContext context) {
    final radius = BorderRadius.circular(borderRadius);
    final content = Padding(padding: padding, child: child);
    return DecoratedBox(
      decoration: BoxDecoration(
        color: color ?? FocusColors.canvas,
        borderRadius: radius,
        border: Border.all(color: borderColor),
        boxShadow: shadow,
      ),
      child: onTap == null
          ? content
          : Material(
              color: Colors.transparent,
              child: InkWell(
                onTap: onTap,
                borderRadius: radius,
                splashColor: FocusColors.accent.withAlpha(18),
                highlightColor: FocusColors.accent.withAlpha(10),
                child: content,
              ),
            ),
    );
  }
}
