import 'package:flutter/material.dart';

/// Focus Walk — Cozy Diorama Style tokens for Micro Pay.
///
/// The palette follows the design note: white/cream paper surfaces, ink text,
/// one warm vermilion accent, calm sky blue, and pastel currency colours used
/// in small doses.
class FocusColors {
  const FocusColors._();

  static const canvas = Color(0xFFFFFFFF);
  static const paper = Color(0xFFF8F7F3);
  static const surface = Color(0xFFF6F7F9);
  static const ink = Color(0xFF111418);
  static const inkSoft = Color(0xFF5C636E);
  static const inkMuted = Color(0xFF636B76);
  static const inkFaint = Color(0xFF8A919C);
  static const line = Color(0xFFE6E8EC);
  static const lineStrong = Color(0xFFD6DAE1);

  static const accent = Color(0xFFD9573F);
  static const accentDeep = Color(0xFFB4452F);
  static const accentWash = Color(0xFFFBE8E2);

  static const sky = Color(0xFF4B8BD0);
  static const skyDeep = Color(0xFF2F6CAE);
  static const skyWash = Color(0xFFE6EFF9);

  static const teal = Color(0xFF5CC7D6);
  static const tealDeep = Color(0xFF237C89);
  static const tealWash = Color(0xFFE2F3F5);

  static const amber = Color(0xFFE29A42);
  static const amberDeep = Color(0xFF9A5A12);
  static const amberWash = Color(0xFFF9EFDF);

  static const green = Color(0xFF4EBE88);
  static const greenDeep = Color(0xFF1F6E4C);
  static const greenWash = Color(0xFFE4F4EB);

  static const purple = Color(0xFF9872CC);
  static const purpleDeep = Color(0xFF66479C);
  static const purpleWash = Color(0xFFEFE8F8);

  static const error = Color(0xFFB3453A);
  static const errorWash = Color(0xFFFBEAE6);
}

class FocusRadii {
  const FocusRadii._();

  static const double card = 28;
  static const double sheet = 28;
  static const double field = 20;
  static const double small = 16;
  static const double pill = 999;
}

class FocusShadows {
  const FocusShadows._();

  static const soft = [
    BoxShadow(color: Color(0x0D111418), blurRadius: 28, offset: Offset(0, 12)),
    BoxShadow(color: Color(0x07111418), blurRadius: 6, offset: Offset(0, 2)),
  ];

  static const subtle = [
    BoxShadow(color: Color(0x0A111418), blurRadius: 14, offset: Offset(0, 6)),
  ];
}

class CurrencyVisual {
  const CurrencyVisual({required this.ink, required this.wash});

  final Color ink;
  final Color wash;

  static CurrencyVisual of(String currency) {
    switch (currency) {
      case 'USD':
        return const CurrencyVisual(
            ink: FocusColors.skyDeep, wash: FocusColors.skyWash);
      case 'EUR':
        return const CurrencyVisual(
            ink: FocusColors.purpleDeep, wash: FocusColors.purpleWash);
      case 'GBP':
        return const CurrencyVisual(
            ink: FocusColors.greenDeep, wash: FocusColors.greenWash);
      case 'JPY':
        return const CurrencyVisual(
            ink: FocusColors.amberDeep, wash: FocusColors.amberWash);
      case 'KWD':
        return const CurrencyVisual(
            ink: FocusColors.accentDeep, wash: FocusColors.accentWash);
      default:
        return const CurrencyVisual(
            ink: FocusColors.inkSoft, wash: FocusColors.surface);
    }
  }
}

const String kFocusFontFamily = 'Nunito';
const List<String> kFocusFontFallback = [
  'SF Pro Rounded',
  'PingFang SC',
  'Noto Sans SC',
  'Noto Sans CJK SC',
  'sans-serif',
];

const Curve kFocusCurve = Cubic(0.22, 1, 0.36, 1);

ThemeData buildAppTheme() {
  final scheme = ColorScheme.fromSeed(
    seedColor: FocusColors.accent,
    brightness: Brightness.light,
  ).copyWith(
    primary: FocusColors.accentDeep,
    onPrimary: Colors.white,
    secondary: FocusColors.skyDeep,
    onSecondary: Colors.white,
    tertiary: FocusColors.tealDeep,
    onTertiary: Colors.white,
    surface: FocusColors.canvas,
    onSurface: FocusColors.ink,
    onSurfaceVariant: FocusColors.inkSoft,
    outline: FocusColors.inkFaint,
    outlineVariant: FocusColors.line,
    error: FocusColors.error,
    onError: Colors.white,
    errorContainer: FocusColors.errorWash,
    onErrorContainer: FocusColors.error,
    surfaceContainerHighest: FocusColors.surface,
    surfaceContainerHigh: FocusColors.surface,
    surfaceContainer: FocusColors.surface,
    surfaceContainerLow: FocusColors.canvas,
  );

  const textTheme = TextTheme(
    displayLarge: TextStyle(
      fontFamily: kFocusFontFamily,
      fontFamilyFallback: kFocusFontFallback,
      fontSize: 40,
      fontWeight: FontWeight.w800,
      height: 1.12,
      letterSpacing: -0.9,
      color: FocusColors.ink,
    ),
    displayMedium: TextStyle(
      fontFamily: kFocusFontFamily,
      fontFamilyFallback: kFocusFontFallback,
      fontSize: 34,
      fontWeight: FontWeight.w800,
      height: 1.14,
      letterSpacing: -0.7,
      color: FocusColors.ink,
    ),
    displaySmall: TextStyle(
      fontFamily: kFocusFontFamily,
      fontFamilyFallback: kFocusFontFallback,
      fontSize: 30,
      fontWeight: FontWeight.w800,
      height: 1.16,
      letterSpacing: -0.5,
      color: FocusColors.ink,
    ),
    headlineLarge: TextStyle(
      fontFamily: kFocusFontFamily,
      fontFamilyFallback: kFocusFontFallback,
      fontSize: 26,
      fontWeight: FontWeight.w800,
      height: 1.2,
      letterSpacing: -0.4,
      color: FocusColors.ink,
    ),
    headlineMedium: TextStyle(
      fontFamily: kFocusFontFamily,
      fontFamilyFallback: kFocusFontFallback,
      fontSize: 22,
      fontWeight: FontWeight.w800,
      height: 1.22,
      letterSpacing: -0.3,
      color: FocusColors.ink,
    ),
    headlineSmall: TextStyle(
      fontFamily: kFocusFontFamily,
      fontFamilyFallback: kFocusFontFallback,
      fontSize: 20,
      fontWeight: FontWeight.w800,
      height: 1.25,
      letterSpacing: -0.2,
      color: FocusColors.ink,
    ),
    titleLarge: TextStyle(
      fontFamily: kFocusFontFamily,
      fontFamilyFallback: kFocusFontFallback,
      fontSize: 18,
      fontWeight: FontWeight.w800,
      height: 1.3,
      color: FocusColors.ink,
    ),
    titleMedium: TextStyle(
      fontFamily: kFocusFontFamily,
      fontFamilyFallback: kFocusFontFallback,
      fontSize: 16,
      fontWeight: FontWeight.w700,
      height: 1.35,
      color: FocusColors.ink,
    ),
    titleSmall: TextStyle(
      fontFamily: kFocusFontFamily,
      fontFamilyFallback: kFocusFontFallback,
      fontSize: 14,
      fontWeight: FontWeight.w700,
      height: 1.4,
      color: FocusColors.ink,
    ),
    bodyLarge: TextStyle(
      fontFamily: kFocusFontFamily,
      fontFamilyFallback: kFocusFontFallback,
      fontSize: 15,
      fontWeight: FontWeight.w500,
      height: 1.55,
      color: FocusColors.inkSoft,
    ),
    bodyMedium: TextStyle(
      fontFamily: kFocusFontFamily,
      fontFamilyFallback: kFocusFontFallback,
      fontSize: 14,
      fontWeight: FontWeight.w500,
      height: 1.5,
      color: FocusColors.inkSoft,
    ),
    bodySmall: TextStyle(
      fontFamily: kFocusFontFamily,
      fontFamilyFallback: kFocusFontFallback,
      fontSize: 12,
      fontWeight: FontWeight.w500,
      height: 1.45,
      color: FocusColors.inkMuted,
    ),
    labelLarge: TextStyle(
      fontFamily: kFocusFontFamily,
      fontFamilyFallback: kFocusFontFallback,
      fontSize: 16,
      fontWeight: FontWeight.w800,
      height: 1.2,
      color: FocusColors.ink,
    ),
    labelMedium: TextStyle(
      fontFamily: kFocusFontFamily,
      fontFamilyFallback: kFocusFontFallback,
      fontSize: 13,
      fontWeight: FontWeight.w700,
      height: 1.2,
      color: FocusColors.ink,
    ),
    labelSmall: TextStyle(
      fontFamily: kFocusFontFamily,
      fontFamilyFallback: kFocusFontFallback,
      fontSize: 11,
      fontWeight: FontWeight.w700,
      height: 1.2,
      color: FocusColors.inkMuted,
    ),
  );

  final roundedField = OutlineInputBorder(
    borderRadius: BorderRadius.circular(FocusRadii.field),
    borderSide: const BorderSide(color: FocusColors.line),
  );

  return ThemeData(
    useMaterial3: true,
    colorScheme: scheme,
    fontFamily: kFocusFontFamily,
    fontFamilyFallback: kFocusFontFallback,
    textTheme: textTheme,
    scaffoldBackgroundColor: FocusColors.paper,
    canvasColor: FocusColors.paper,
    splashFactory: InkRipple.splashFactory,
    visualDensity: VisualDensity.standard,
    materialTapTargetSize: MaterialTapTargetSize.padded,
    iconTheme: const IconThemeData(color: FocusColors.ink, size: 22),
    appBarTheme: const AppBarTheme(
      backgroundColor: FocusColors.paper,
      foregroundColor: FocusColors.ink,
      surfaceTintColor: Colors.transparent,
      elevation: 0,
      scrolledUnderElevation: 0,
      centerTitle: false,
      toolbarHeight: 64,
      titleSpacing: 20,
      titleTextStyle: TextStyle(
        fontFamily: kFocusFontFamily,
        fontFamilyFallback: kFocusFontFallback,
        fontSize: 24,
        fontWeight: FontWeight.w800,
        letterSpacing: -0.4,
        color: FocusColors.ink,
      ),
      iconTheme: IconThemeData(color: FocusColors.ink, size: 22),
      actionsIconTheme: IconThemeData(color: FocusColors.ink, size: 22),
    ),
    inputDecorationTheme: InputDecorationTheme(
      filled: true,
      fillColor: FocusColors.surface,
      contentPadding: const EdgeInsets.symmetric(horizontal: 18, vertical: 18),
      border: roundedField,
      enabledBorder: roundedField,
      disabledBorder: roundedField,
      focusedBorder: roundedField.copyWith(
        borderSide: const BorderSide(color: FocusColors.accentDeep, width: 1.6),
      ),
      errorBorder: roundedField.copyWith(
        borderSide: const BorderSide(color: FocusColors.error),
      ),
      focusedErrorBorder: roundedField.copyWith(
        borderSide: const BorderSide(color: FocusColors.error, width: 1.6),
      ),
      labelStyle: const TextStyle(
        fontFamily: kFocusFontFamily,
        fontFamilyFallback: kFocusFontFallback,
        fontSize: 14,
        fontWeight: FontWeight.w600,
        color: FocusColors.inkSoft,
      ),
      floatingLabelStyle: const TextStyle(
        fontFamily: kFocusFontFamily,
        fontFamilyFallback: kFocusFontFallback,
        fontSize: 13,
        fontWeight: FontWeight.w700,
        color: FocusColors.accentDeep,
      ),
      hintStyle: const TextStyle(
        fontFamily: kFocusFontFamily,
        fontFamilyFallback: kFocusFontFallback,
        fontSize: 14,
        fontWeight: FontWeight.w500,
        color: FocusColors.inkFaint,
      ),
      prefixIconColor: FocusColors.inkFaint,
      suffixIconColor: FocusColors.inkSoft,
      suffixStyle: const TextStyle(
        fontFamily: kFocusFontFamily,
        fontFamilyFallback: kFocusFontFallback,
        fontSize: 14,
        fontWeight: FontWeight.w800,
        color: FocusColors.ink,
      ),
      helperStyle: const TextStyle(
        fontFamily: kFocusFontFamily,
        fontFamilyFallback: kFocusFontFallback,
        fontSize: 12,
        fontWeight: FontWeight.w500,
        color: FocusColors.inkMuted,
      ),
      errorStyle: const TextStyle(
        fontFamily: kFocusFontFamily,
        fontFamilyFallback: kFocusFontFallback,
        fontSize: 12,
        fontWeight: FontWeight.w600,
        color: FocusColors.error,
      ),
    ),
    filledButtonTheme: FilledButtonThemeData(
      style: FilledButton.styleFrom(
        minimumSize: const Size.fromHeight(56),
        backgroundColor: FocusColors.ink,
        foregroundColor: Colors.white,
        disabledBackgroundColor: const Color(0xFFDADDE2),
        disabledForegroundColor: FocusColors.inkMuted,
        elevation: 0,
        padding: const EdgeInsets.symmetric(horizontal: 24, vertical: 14),
        shape: const StadiumBorder(),
        textStyle: const TextStyle(
          fontFamily: kFocusFontFamily,
          fontFamilyFallback: kFocusFontFallback,
          fontSize: 16,
          fontWeight: FontWeight.w800,
          letterSpacing: 0.1,
        ),
      ),
    ),
    outlinedButtonTheme: OutlinedButtonThemeData(
      style: OutlinedButton.styleFrom(
        minimumSize: const Size.fromHeight(52),
        backgroundColor: FocusColors.canvas,
        foregroundColor: FocusColors.ink,
        side: const BorderSide(color: FocusColors.line),
        padding: const EdgeInsets.symmetric(horizontal: 20, vertical: 12),
        shape: const StadiumBorder(),
        textStyle: const TextStyle(
          fontFamily: kFocusFontFamily,
          fontFamilyFallback: kFocusFontFallback,
          fontSize: 15,
          fontWeight: FontWeight.w700,
        ),
      ),
    ),
    textButtonTheme: TextButtonThemeData(
      style: TextButton.styleFrom(
        foregroundColor: FocusColors.accentDeep,
        textStyle: const TextStyle(
          fontFamily: kFocusFontFamily,
          fontFamilyFallback: kFocusFontFallback,
          fontSize: 14,
          fontWeight: FontWeight.w700,
        ),
      ),
    ),
    chipTheme: ChipThemeData(
      backgroundColor: FocusColors.canvas,
      selectedColor: FocusColors.skyWash,
      disabledColor: FocusColors.surface,
      side: const BorderSide(color: FocusColors.line),
      shape: const StadiumBorder(),
      showCheckmark: false,
      padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 8),
      labelStyle: const TextStyle(
        fontFamily: kFocusFontFamily,
        fontFamilyFallback: kFocusFontFallback,
        fontSize: 13,
        fontWeight: FontWeight.w700,
        color: FocusColors.ink,
      ),
      secondaryLabelStyle: const TextStyle(
        fontFamily: kFocusFontFamily,
        fontFamilyFallback: kFocusFontFallback,
        fontSize: 13,
        fontWeight: FontWeight.w700,
        color: FocusColors.ink,
      ),
      elevation: 0,
      pressElevation: 0,
    ),
    segmentedButtonTheme: SegmentedButtonThemeData(
      style: ButtonStyle(
        minimumSize: const WidgetStatePropertyAll(Size.fromHeight(46)),
        shape: const WidgetStatePropertyAll(StadiumBorder()),
        side: const WidgetStatePropertyAll(BorderSide(color: FocusColors.line)),
        backgroundColor: WidgetStateProperty.resolveWith((states) {
          if (states.contains(WidgetState.selected)) {
            return FocusColors.ink;
          }
          return FocusColors.canvas;
        }),
        foregroundColor: WidgetStateProperty.resolveWith((states) {
          if (states.contains(WidgetState.selected)) {
            return Colors.white;
          }
          return FocusColors.ink;
        }),
        textStyle: const WidgetStatePropertyAll(TextStyle(
          fontFamily: kFocusFontFamily,
          fontFamilyFallback: kFocusFontFallback,
          fontSize: 13,
          fontWeight: FontWeight.w700,
        )),
      ),
    ),
    snackBarTheme: SnackBarThemeData(
      behavior: SnackBarBehavior.floating,
      backgroundColor: FocusColors.ink,
      contentTextStyle: const TextStyle(
        fontFamily: kFocusFontFamily,
        fontFamilyFallback: kFocusFontFallback,
        fontSize: 13,
        fontWeight: FontWeight.w600,
        color: Colors.white,
      ),
      shape: RoundedRectangleBorder(
        borderRadius: BorderRadius.circular(20),
      ),
      elevation: 0,
    ),
    dialogTheme: DialogTheme(
      backgroundColor: FocusColors.canvas,
      surfaceTintColor: Colors.transparent,
      shape: RoundedRectangleBorder(
        borderRadius: BorderRadius.circular(FocusRadii.card),
      ),
      titleTextStyle: const TextStyle(
        fontFamily: kFocusFontFamily,
        fontFamilyFallback: kFocusFontFallback,
        fontSize: 20,
        fontWeight: FontWeight.w800,
        color: FocusColors.ink,
      ),
      contentTextStyle: const TextStyle(
        fontFamily: kFocusFontFamily,
        fontFamilyFallback: kFocusFontFallback,
        fontSize: 14,
        fontWeight: FontWeight.w500,
        height: 1.5,
        color: FocusColors.inkSoft,
      ),
    ),
    bottomSheetTheme: const BottomSheetThemeData(
      backgroundColor: FocusColors.paper,
      modalBackgroundColor: FocusColors.paper,
      surfaceTintColor: Colors.transparent,
      elevation: 0,
      modalElevation: 0,
      showDragHandle: false,
      shape: RoundedRectangleBorder(
        borderRadius: BorderRadius.vertical(
          top: Radius.circular(FocusRadii.sheet),
        ),
      ),
    ),
    dividerTheme: const DividerThemeData(
      color: FocusColors.line,
      thickness: 1,
      space: 1,
    ),
    progressIndicatorTheme: const ProgressIndicatorThemeData(
      color: FocusColors.accentDeep,
      linearTrackColor: FocusColors.line,
      circularTrackColor: FocusColors.line,
    ),
    listTileTheme: const ListTileThemeData(
      iconColor: FocusColors.inkSoft,
      textColor: FocusColors.ink,
      contentPadding: EdgeInsets.symmetric(horizontal: 16, vertical: 4),
    ),
    tooltipTheme: TooltipThemeData(
      decoration: BoxDecoration(
        color: FocusColors.ink,
        borderRadius: BorderRadius.circular(12),
      ),
      textStyle: const TextStyle(
        fontFamily: kFocusFontFamily,
        fontFamilyFallback: kFocusFontFallback,
        fontSize: 12,
        fontWeight: FontWeight.w600,
        color: Colors.white,
      ),
    ),
    pageTransitionsTheme: const PageTransitionsTheme(
      builders: {
        TargetPlatform.android: _FocusPageTransitionsBuilder(),
        TargetPlatform.iOS: _FocusPageTransitionsBuilder(),
        TargetPlatform.macOS: _FocusPageTransitionsBuilder(),
        TargetPlatform.windows: _FocusPageTransitionsBuilder(),
        TargetPlatform.linux: _FocusPageTransitionsBuilder(),
        TargetPlatform.fuchsia: _FocusPageTransitionsBuilder(),
      },
    ),
  );
}

class _FocusPageTransitionsBuilder extends PageTransitionsBuilder {
  const _FocusPageTransitionsBuilder();

  @override
  Widget buildTransitions<T>(
    PageRoute<T> route,
    BuildContext context,
    Animation<double> animation,
    Animation<double> secondaryAnimation,
    Widget child,
  ) {
    final reduceMotion =
        MediaQuery.maybeOf(context)?.disableAnimations ?? false;
    if (reduceMotion) return child;
    final curved = CurvedAnimation(parent: animation, curve: kFocusCurve);
    return FadeTransition(
      opacity: Tween<double>(begin: 0.55, end: 1).animate(curved),
      child: SlideTransition(
        position: Tween<Offset>(
          begin: const Offset(0, 0.035),
          end: Offset.zero,
        ).animate(curved),
        child: child,
      ),
    );
  }
}
