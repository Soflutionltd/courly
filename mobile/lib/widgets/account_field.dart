import 'package:material_ui/material_ui.dart';

bool usesFrenchAccountLabels(BuildContext context) =>
    View.of(context).platformDispatcher.locale.languageCode == 'fr';

InputDecoration accountFieldDecoration(
  BuildContext context, {
  required String labelText,
  Widget? suffixIcon,
}) {
  final colors = Theme.of(context).colorScheme;
  const border = OutlineInputBorder(
    borderRadius: BorderRadius.all(Radius.circular(18)),
    borderSide: BorderSide.none,
  );
  return InputDecoration(
    labelText: labelText,
    suffixIcon: suffixIcon,
    filled: true,
    fillColor: colors.brightness == Brightness.light
        ? const Color(0xFFF4F5F7)
        : colors.surfaceContainerHigh,
    contentPadding: const EdgeInsets.symmetric(horizontal: 16, vertical: 15),
    border: border,
    enabledBorder: border,
    disabledBorder: border,
    focusedBorder: border.copyWith(
      borderSide: BorderSide(color: colors.primary, width: 1.5),
    ),
  );
}
