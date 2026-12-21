import 'dart:math' as math;

import 'package:flutter/material.dart';

import '../../theme.dart';

/// A 44pt round action button used in app bars and sheet headers.
class SoftIconButton extends StatelessWidget {
  const SoftIconButton({
    super.key,
    required this.icon,
    required this.onPressed,
    this.tooltip,
    this.iconSize = 20,
    this.background = FocusColors.canvas,
    this.foreground = FocusColors.ink,
  });

  final IconData icon;
  final VoidCallback? onPressed;
  final String? tooltip;
  final double iconSize;
  final Color background;
  final Color foreground;

  @override
  Widget build(BuildContext context) {
    return Container(
      width: 46,
      height: 46,
      decoration: BoxDecoration(
        color: background,
        shape: BoxShape.circle,
        border: Border.all(color: FocusColors.line),
        boxShadow: FocusShadows.subtle,
      ),
      child: IconButton(
        tooltip: tooltip,
        onPressed: onPressed,
        padding: EdgeInsets.zero,
        constraints: const BoxConstraints.tightFor(width: 44, height: 44),
        iconSize: iconSize,
        color: foreground,
        disabledColor: FocusColors.inkFaint,
        icon: Icon(icon),
      ),
    );
  }
}

/// A round rubber-stamp badge carrying a currency code.
class CurrencyStamp extends StatelessWidget {
  const CurrencyStamp({
    super.key,
    required this.currency,
    this.size = 44,
    this.angle = -0.06,
  });

  final String currency;
  final double size;
  final double angle;

  @override
  Widget build(BuildContext context) {
    final visual = CurrencyVisual.of(currency);
    return Transform.rotate(
      angle: angle,
      child: Container(
        width: size,
        height: size,
        padding: EdgeInsets.all(size * 0.07),
        decoration: BoxDecoration(
          shape: BoxShape.circle,
          border: Border.all(
            color: visual.ink.withAlpha(120),
            width: math.max(1, size * 0.028),
          ),
        ),
        child: Container(
          alignment: Alignment.center,
          decoration: BoxDecoration(
            shape: BoxShape.circle,
            color: visual.wash,
            border: Border.all(
              color: visual.ink.withAlpha(200),
              width: math.max(1, size * 0.03),
            ),
          ),
          child: FittedBox(
            fit: BoxFit.scaleDown,
            child: Padding(
              padding: EdgeInsets.symmetric(horizontal: size * 0.1),
              child: Text(
                currency,
                style: TextStyle(
                  fontFamily: kFocusFontFamily,
                  fontFamilyFallback: kFocusFontFallback,
                  fontSize: size * 0.3,
                  fontWeight: FontWeight.w800,
                  letterSpacing: 0.2,
                  color: visual.ink,
                ),
              ),
            ),
          ),
        ),
      ),
    );
  }
}

/// A small coloured pill with a currency dot and code.
class CurrencyPill extends StatelessWidget {
  const CurrencyPill({super.key, required this.currency});

  final String currency;

  @override
  Widget build(BuildContext context) {
    final visual = CurrencyVisual.of(currency);
    return Container(
      padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 7),
      decoration: BoxDecoration(
        color: visual.wash,
        borderRadius: BorderRadius.circular(FocusRadii.pill),
        border: Border.all(color: visual.ink.withAlpha(40)),
      ),
      child: Row(
        mainAxisSize: MainAxisSize.min,
        children: [
          Container(
            width: 8,
            height: 8,
            decoration: BoxDecoration(
              color: visual.ink,
              shape: BoxShape.circle,
            ),
          ),
          const SizedBox(width: 6),
          Text(
            currency,
            style: TextStyle(
              fontFamily: kFocusFontFamily,
              fontFamilyFallback: kFocusFontFallback,
              fontSize: 12,
              fontWeight: FontWeight.w800,
              color: visual.ink,
            ),
          ),
        ],
      ),
    );
  }
}

/// A pastel circular bubble carrying an icon.
class IconBubble extends StatelessWidget {
  const IconBubble({
    super.key,
    required this.icon,
    this.size = 42,
    this.background = FocusColors.skyWash,
    this.foreground = FocusColors.skyDeep,
  });

  final IconData icon;
  final double size;
  final Color background;
  final Color foreground;

  @override
  Widget build(BuildContext context) {
    return Container(
      width: size,
      height: size,
      decoration: BoxDecoration(
        color: background,
        shape: BoxShape.circle,
      ),
      child: Icon(icon, size: size * 0.48, color: foreground),
    );
  }
}

/// A small stamp-like status tag with a leading dot.
class StampTag extends StatelessWidget {
  const StampTag({
    super.key,
    required this.text,
    required this.foreground,
    required this.background,
  });

  final String text;
  final Color foreground;
  final Color background;

  @override
  Widget build(BuildContext context) {
    return Container(
      padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 5),
      decoration: BoxDecoration(
        color: background,
        borderRadius: BorderRadius.circular(FocusRadii.pill),
        border: Border.all(color: foreground.withAlpha(45)),
      ),
      child: Row(
        mainAxisSize: MainAxisSize.min,
        children: [
          Container(
            width: 6,
            height: 6,
            decoration: BoxDecoration(
              color: foreground,
              shape: BoxShape.circle,
            ),
          ),
          const SizedBox(width: 5),
          Text(
            text,
            style: TextStyle(
              fontFamily: kFocusFontFamily,
              fontFamilyFallback: kFocusFontFallback,
              fontSize: 11,
              fontWeight: FontWeight.w800,
              color: foreground,
            ),
          ),
        ],
      ),
    );
  }
}

/// A perforated dashed rule used on tickets and postcards.
class DashedDivider extends StatelessWidget {
  const DashedDivider({
    super.key,
    this.color = FocusColors.lineStrong,
    this.dash = 5,
    this.gap = 4,
    this.thickness = 1,
    this.height = 12,
  });

  final Color color;
  final double dash;
  final double gap;
  final double thickness;
  final double height;

  @override
  Widget build(BuildContext context) {
    return SizedBox(
      height: height,
      width: double.infinity,
      child: CustomPaint(
        painter: _DashedLinePainter(
          color: color,
          dash: dash,
          gap: gap,
          thickness: thickness,
        ),
      ),
    );
  }
}

class _DashedLinePainter extends CustomPainter {
  const _DashedLinePainter({
    required this.color,
    required this.dash,
    required this.gap,
    required this.thickness,
  });

  final Color color;
  final double dash;
  final double gap;
  final double thickness;

  @override
  void paint(Canvas canvas, Size size) {
    final paint = Paint()
      ..color = color
      ..strokeWidth = thickness
      ..strokeCap = StrokeCap.round;
    final y = size.height / 2;
    var x = 0.0;
    while (x < size.width) {
      final end = math.min(x + dash, size.width);
      canvas.drawLine(Offset(x, y), Offset(end, y), paint);
      x += dash + gap;
    }
  }

  @override
  bool shouldRepaint(_DashedLinePainter oldDelegate) =>
      oldDelegate.color != color ||
      oldDelegate.dash != dash ||
      oldDelegate.gap != gap ||
      oldDelegate.thickness != thickness;
}

/// A gently curved dotted route with start and end pins.
class RouteLine extends StatelessWidget {
  const RouteLine({
    super.key,
    this.color = FocusColors.inkFaint,
    this.endColor = FocusColors.accent,
    this.height = 30,
  });

  final Color color;
  final Color endColor;
  final double height;

  @override
  Widget build(BuildContext context) {
    return SizedBox(
      height: height,
      width: double.infinity,
      child: CustomPaint(
        painter: _RouteLinePainter(color: color, endColor: endColor),
      ),
    );
  }
}

class _RouteLinePainter extends CustomPainter {
  const _RouteLinePainter({required this.color, required this.endColor});

  final Color color;
  final Color endColor;

  @override
  void paint(Canvas canvas, Size size) {
    final start = Offset(10, size.height * 0.72);
    final end = Offset(size.width - 10, size.height * 0.28);
    final path = Path()
      ..moveTo(start.dx, start.dy)
      ..cubicTo(
        size.width * 0.34,
        size.height * 0.05,
        size.width * 0.66,
        size.height * 0.95,
        end.dx,
        end.dy,
      );
    final paint = Paint()
      ..color = color
      ..strokeWidth = 1.8
      ..strokeCap = StrokeCap.round;
    for (final metric in path.computeMetrics()) {
      var distance = 0.0;
      while (distance < metric.length) {
        final tangent = metric.getTangentForOffset(distance);
        if (tangent != null) {
          canvas.drawCircle(tangent.position, 1.6, paint);
        }
        distance += 7;
      }
    }
    canvas.drawCircle(start, 4, Paint()..color = FocusColors.canvas);
    canvas.drawCircle(
      start,
      4,
      Paint()
        ..color = color
        ..style = PaintingStyle.stroke
        ..strokeWidth = 1.6,
    );
    canvas.drawCircle(end, 4.5, Paint()..color = endColor);
    canvas.drawCircle(end, 7.5, Paint()..color = endColor.withAlpha(36));
  }

  @override
  bool shouldRepaint(_RouteLinePainter oldDelegate) =>
      oldDelegate.color != color || oldDelegate.endColor != endColor;
}

/// Micro Pay's geometric wallet-and-stamp brand mark.
class BrandMark extends StatelessWidget {
  const BrandMark({super.key, this.size = 40});

  final double size;

  @override
  Widget build(BuildContext context) {
    return SizedBox(
      width: size,
      height: size,
      child: CustomPaint(painter: _BrandMarkPainter()),
    );
  }
}

class _BrandMarkPainter extends CustomPainter {
  @override
  void paint(Canvas canvas, Size size) {
    final scale = size.width / 40;
    final ink = Paint()..color = FocusColors.ink;
    final card = Paint()..color = FocusColors.paper;
    final accent = Paint()..color = FocusColors.accent;
    final line = Paint()
      ..color = FocusColors.ink
      ..strokeWidth = 2 * scale
      ..strokeCap = StrokeCap.round;

    final bg = RRect.fromRectAndRadius(
      Rect.fromLTWH(0, 0, size.width, size.height),
      Radius.circular(13 * scale),
    );
    canvas.drawRRect(bg, ink);

    final cardRect = RRect.fromRectAndRadius(
      Rect.fromLTWH(7 * scale, 12 * scale, 25 * scale, 17 * scale),
      Radius.circular(6 * scale),
    );
    canvas.drawRRect(cardRect, card);
    canvas.drawLine(
      Offset(9 * scale, 19 * scale),
      Offset(30 * scale, 19 * scale),
      line,
    );
    canvas.drawCircle(Offset(29 * scale, 11 * scale), 5.5 * scale, accent);
    canvas.drawCircle(
      Offset(29 * scale, 11 * scale),
      5.5 * scale,
      Paint()
        ..color = FocusColors.ink
        ..style = PaintingStyle.stroke
        ..strokeWidth = 1.6 * scale,
    );
  }

  @override
  bool shouldRepaint(_BrandMarkPainter oldDelegate) => false;
}

/// A composed keepsake still life: postcard, ticket, stamp, and coin.
///
/// Crisp geometric paper objects rather than a rendered scene, so it stays
/// sharp at every density and reads as part of the travel-journal world.
class KeepsakeHero extends StatelessWidget {
  const KeepsakeHero({super.key, this.compact = false});

  final bool compact;

  @override
  Widget build(BuildContext context) {
    final reduceMotion =
        MediaQuery.maybeOf(context)?.disableAnimations ?? false;
    final hero = SizedBox(
      width: 280,
      height: 176,
      child: Stack(
        clipBehavior: Clip.none,
        children: [
          Positioned(
            right: 6,
            top: 2,
            child: Container(
              width: 118,
              height: 118,
              decoration: const BoxDecoration(
                color: FocusColors.skyWash,
                shape: BoxShape.circle,
              ),
            ),
          ),
          Positioned(
            left: 2,
            bottom: 0,
            child: Container(
              width: 82,
              height: 82,
              decoration: const BoxDecoration(
                color: FocusColors.amberWash,
                shape: BoxShape.circle,
              ),
            ),
          ),
          Positioned(
            left: 38,
            top: 16,
            child: Transform.rotate(
              angle: -0.09,
              child: Container(
                width: 206,
                height: 124,
                padding: const EdgeInsets.all(14),
                decoration: BoxDecoration(
                  color: FocusColors.canvas,
                  borderRadius: BorderRadius.circular(20),
                  border: Border.all(color: FocusColors.line),
                  boxShadow: FocusShadows.soft,
                ),
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Row(
                      children: [
                        const CurrencyStamp(currency: 'USD', size: 34),
                        const SizedBox(width: 8),
                        const CurrencyStamp(currency: 'EUR', size: 30),
                        const Spacer(),
                        Container(
                          width: 34,
                          height: 34,
                          decoration: BoxDecoration(
                            color: FocusColors.accentWash,
                            borderRadius: BorderRadius.circular(10),
                            border: Border.all(
                              color: FocusColors.accent.withAlpha(80),
                            ),
                          ),
                          child: const Icon(
                            Icons.flight_takeoff_rounded,
                            size: 17,
                            color: FocusColors.accentDeep,
                          ),
                        ),
                      ],
                    ),
                    const Spacer(),
                    const _PaperLine(width: 128),
                    const SizedBox(height: 7),
                    const _PaperLine(width: 96),
                    const SizedBox(height: 7),
                    const _PaperLine(width: 150),
                  ],
                ),
              ),
            ),
          ),
          Positioned(
            right: 22,
            bottom: 8,
            child: Transform.rotate(
              angle: 0.08,
              child: Container(
                width: 118,
                height: 66,
                decoration: BoxDecoration(
                  color: FocusColors.skyWash,
                  borderRadius: BorderRadius.circular(16),
                  border: Border.all(
                    color: FocusColors.skyDeep.withAlpha(40),
                  ),
                  boxShadow: FocusShadows.subtle,
                ),
                child: Row(
                  children: [
                    const SizedBox(width: 10),
                    const Icon(
                      Icons.swap_horiz_rounded,
                      size: 20,
                      color: FocusColors.skyDeep,
                    ),
                    const SizedBox(width: 8),
                    Expanded(
                      child: Column(
                        mainAxisAlignment: MainAxisAlignment.center,
                        crossAxisAlignment: CrossAxisAlignment.start,
                        children: const [
                          _PaperLine(width: 48, color: FocusColors.skyDeep),
                          SizedBox(height: 6),
                          _PaperLine(width: 34, color: FocusColors.sky),
                        ],
                      ),
                    ),
                    const SizedBox(width: 10),
                  ],
                ),
              ),
            ),
          ),
          Positioned(
            left: 16,
            top: 10,
            child: Container(
              width: 42,
              height: 42,
              decoration: BoxDecoration(
                color: FocusColors.canvas,
                shape: BoxShape.circle,
                border: Border.all(color: FocusColors.line),
                boxShadow: FocusShadows.subtle,
              ),
              child: const Icon(
                Icons.currency_exchange_rounded,
                size: 20,
                color: FocusColors.accentDeep,
              ),
            ),
          ),
        ],
      ),
    );
    final scaled = FittedBox(fit: BoxFit.scaleDown, child: hero);
    if (reduceMotion) {
      return SizedBox(height: compact ? 104 : 176, child: scaled);
    }
    return TweenAnimationBuilder<double>(
      tween: Tween(begin: 0, end: 1),
      duration: const Duration(milliseconds: 380),
      curve: kFocusCurve,
      builder: (context, value, child) => Opacity(
        opacity: value,
        child: Transform.translate(
          offset: Offset(0, 12 * (1 - value)),
          child: child,
        ),
      ),
      child: SizedBox(height: compact ? 104 : 176, child: scaled),
    );
  }
}

class _PaperLine extends StatelessWidget {
  const _PaperLine({
    required this.width,
    this.color = FocusColors.lineStrong,
  });

  final double width;
  final Color color;

  @override
  Widget build(BuildContext context) {
    return Container(
      width: width,
      height: 5,
      decoration: BoxDecoration(
        color: color,
        borderRadius: BorderRadius.circular(FocusRadii.pill),
      ),
    );
  }
}

/// A small white feature pill for the onboarding hero.
class FeaturePill extends StatelessWidget {
  const FeaturePill({
    super.key,
    required this.icon,
    required this.label,
    required this.iconColor,
    required this.iconBackground,
  });

  final IconData icon;
  final String label;
  final Color iconColor;
  final Color iconBackground;

  @override
  Widget build(BuildContext context) {
    return Container(
      padding: const EdgeInsets.fromLTRB(6, 5, 12, 5),
      decoration: BoxDecoration(
        color: FocusColors.canvas,
        borderRadius: BorderRadius.circular(FocusRadii.pill),
        border: Border.all(color: FocusColors.line),
        boxShadow: FocusShadows.subtle,
      ),
      child: Row(
        mainAxisSize: MainAxisSize.min,
        children: [
          IconBubble(
            icon: icon,
            size: 26,
            background: iconBackground,
            foreground: iconColor,
          ),
          const SizedBox(width: 7),
          Flexible(
            child: Text(
              label,
              maxLines: 1,
              overflow: TextOverflow.ellipsis,
              style: const TextStyle(
                fontFamily: kFocusFontFamily,
                fontFamilyFallback: kFocusFontFallback,
                fontSize: 12,
                fontWeight: FontWeight.w700,
                color: FocusColors.ink,
              ),
            ),
          ),
        ],
      ),
    );
  }
}
