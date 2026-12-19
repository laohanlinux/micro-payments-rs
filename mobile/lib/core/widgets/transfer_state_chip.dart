import 'package:flutter/material.dart';

import '../../features/transfer/models.dart';

class TransferStateChip extends StatelessWidget {
  const TransferStateChip({super.key, required this.state});

  final TransferState state;

  @override
  Widget build(BuildContext context) {
    final colors = _colorsFor(state);
    return Container(
      padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 5),
      decoration: BoxDecoration(
        color: colors.$1,
        borderRadius: BorderRadius.circular(999),
      ),
      child: Text(
        state.label,
        style: TextStyle(
            color: colors.$2, fontSize: 12, fontWeight: FontWeight.w700),
      ),
    );
  }

  static (Color, Color) _colorsFor(TransferState state) {
    switch (state) {
      case TransferState.pending:
        return (const Color(0xFFFFF3E0), const Color(0xFFE65100));
      case TransferState.inReview:
        return (const Color(0xFFE8F1FF), const Color(0xFF2358E8));
      case TransferState.fundsHeld:
        return (const Color(0xFFEDE9FE), const Color(0xFF5B21B6));
      case TransferState.completed:
        return (const Color(0xFFE7F6EC), const Color(0xFF15803D));
      case TransferState.compensating:
        return (const Color(0xFFFFF3E0), const Color(0xFFC2410C));
      case TransferState.failed:
        return (const Color(0xFFFDECEC), const Color(0xFFB91C1C));
      case TransferState.reversed:
        return (const Color(0xFFF1F5F9), const Color(0xFF475569));
      case TransferState.unknown:
        return (const Color(0xFFF1F5F9), const Color(0xFF64748B));
    }
  }
}
