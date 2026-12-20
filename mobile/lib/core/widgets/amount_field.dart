import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../../theme.dart';
import '../localization/app_strings.dart';
import '../money.dart';

class AmountField extends StatelessWidget {
  const AmountField({
    super.key,
    required this.controller,
    required this.currency,
    required this.validator,
    this.label,
    this.onChanged,
    this.enabled = true,
  });

  final TextEditingController controller;
  final String currency;
  final FormFieldValidator<String> validator;
  final String? label;
  final ValueChanged<String>? onChanged;
  final bool enabled;

  @override
  Widget build(BuildContext context) {
    final exponent = minorExponentFor(currency);
    final hint = exponent == 0 ? '0' : '0.${'0' * exponent}';
    return TextFormField(
      controller: controller,
      enabled: enabled,
      autovalidateMode: AutovalidateMode.onUserInteraction,
      keyboardType: TextInputType.numberWithOptions(decimal: exponent > 0),
      style: const TextStyle(
        fontFamily: kFocusFontFamily,
        fontFamilyFallback: kFocusFontFallback,
        fontSize: 20,
        fontWeight: FontWeight.w800,
        color: FocusColors.ink,
      ),
      inputFormatters: [
        LengthLimitingTextInputFormatter(20),
        FilteringTextInputFormatter.allow(RegExp(r'[0-9.,]')),
      ],
      decoration: InputDecoration(
        labelText: label ?? context.tr('金额', 'Amount'),
        hintText: hint,
        prefixIcon: const Icon(Icons.payments_rounded),
        suffixText: currency,
      ),
      validator: validator,
      onChanged: onChanged,
    );
  }
}
