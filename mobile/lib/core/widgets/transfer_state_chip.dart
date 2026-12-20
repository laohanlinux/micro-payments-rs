import 'package:flutter/material.dart';

import '../../features/transfer/models.dart';
import '../../theme.dart';
import 'focus_ornaments.dart';

class TransferStateChip extends StatelessWidget {
  const TransferStateChip({super.key, required this.state});

  final TransferState state;

  @override
  Widget build(BuildContext context) {
    final colors = _colorsFor(state);
    return StampTag(
      text: state.label,
      foreground: colors.$1,
      background: colors.$2,
    );
  }

  static (Color, Color) _colorsFor(TransferState state) {
    switch (state) {
      case TransferState.pending:
        return (FocusColors.amberDeep, FocusColors.amberWash);
      case TransferState.inReview:
        return (FocusColors.skyDeep, FocusColors.skyWash);
      case TransferState.fundsHeld:
        return (FocusColors.purpleDeep, FocusColors.purpleWash);
      case TransferState.completed:
        return (FocusColors.greenDeep, FocusColors.greenWash);
      case TransferState.compensating:
        return (FocusColors.accentDeep, FocusColors.accentWash);
      case TransferState.failed:
        return (FocusColors.error, FocusColors.errorWash);
      case TransferState.reversed:
        return (FocusColors.inkSoft, FocusColors.surface);
      case TransferState.unknown:
        return (FocusColors.inkMuted, FocusColors.surface);
    }
  }
}
