import 'package:flutter/material.dart';

import '../../theme.dart';

class InfoNote extends StatelessWidget {
  const InfoNote({super.key, required this.message});

  final String message;

  @override
  Widget build(BuildContext context) {
    return Row(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        const Padding(
          padding: EdgeInsets.only(top: 1),
          child: Icon(Icons.info_outline_rounded,
              size: 16, color: FocusColors.inkFaint),
        ),
        const SizedBox(width: 7),
        Expanded(
          child: Text(
            message,
            style: const TextStyle(
              fontFamily: kFocusFontFamily,
              fontFamilyFallback: kFocusFontFallback,
              fontSize: 12,
              fontWeight: FontWeight.w500,
              height: 1.5,
              color: FocusColors.inkMuted,
            ),
          ),
        ),
      ],
    );
  }
}
