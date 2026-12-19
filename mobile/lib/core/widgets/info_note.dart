import 'package:flutter/material.dart';

class InfoNote extends StatelessWidget {
  const InfoNote({super.key, required this.message});

  final String message;

  @override
  Widget build(BuildContext context) {
    final scheme = Theme.of(context).colorScheme;
    return Row(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Icon(Icons.info_outline, size: 16, color: scheme.onSurfaceVariant),
        const SizedBox(width: 6),
        Expanded(
          child: Text(
            message,
            style: TextStyle(
                fontSize: 12, height: 1.45, color: scheme.onSurfaceVariant),
          ),
        ),
      ],
    );
  }
}
