import 'package:material_ui/material_ui.dart';

class MailField extends StatelessWidget {
  const MailField({super.key, required this.child});
  final Widget child;

  @override
  Widget build(BuildContext context) => Material(
    color: Theme.of(context).colorScheme.surfaceContainer,
    borderRadius: BorderRadius.circular(24),
    child: ConstrainedBox(
      constraints: const BoxConstraints(minHeight: 48),
      child: child,
    ),
  );
}
