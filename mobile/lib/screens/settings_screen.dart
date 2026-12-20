import 'package:courly_mobile/mail_labels.dart';
import 'package:courly_mobile/mail_chime.dart';
import 'package:courly_mobile/screens/add_account_screen.dart';
import 'package:courly_mobile/widgets/glass.dart';
import 'package:flutter/services.dart' show PlatformException;
import 'package:lucide_icons_flutter/lucide_icons.dart';
import 'package:material_ui/material_ui.dart';
import 'package:url_launcher/url_launcher.dart';

class SettingsScreen extends StatefulWidget {
  const SettingsScreen({super.key});

  @override
  State<SettingsScreen> createState() => _SettingsScreenState();
}

class _SettingsScreenState extends State<SettingsScreen> {
  bool? _sound;
  bool _loading = true;

  @override
  void initState() {
    super.initState();
    _readSound();
  }

  Future<void> _readSound() async {
    if (!_loading) setState(() => _loading = true);
    try {
      final enabled = await MailChime.enabled();
      if (mounted) setState(() => _sound = enabled);
    } on PlatformException {
      if (mounted) setState(() => _sound = null);
    } finally {
      if (mounted) setState(() => _loading = false);
    }
  }

  MailLabels get _labels =>
      MailLabels(View.of(context).platformDispatcher.locale.languageCode);

  Future<void> _toggleSound(bool enabled) async {
    try {
      await MailChime.setEnabled(enabled);
      if (mounted) setState(() => _sound = enabled);
      if (enabled) await MailChime.play();
    } on PlatformException {
      if (mounted) {
        ScaffoldMessenger.of(context)
            .showSnackBar(SnackBar(content: Text(_labels.soundError)));
      }
    }
  }

  Future<void> _addAccount() async {
    final added = await showAddAccountSheet(context);
    if (added == true && mounted) Navigator.of(context).pop();
  }

  @override
  Widget build(BuildContext context) {
    final scheme = Theme.of(context).colorScheme;
    return GlassPage(
      title: _labels.settings,
      leading: GlassIconButton(
        key: const Key('settings-back'),
        symbol: 'chevron.left',
        icon: LucideIcons.chevronLeft,
        label: _labels.back,
        onPressed: () => Navigator.of(context).pop(),
      ),
      backgroundColor: scheme.surfaceContainer,
      body: ListView(
        key: const Key('settings'),
        children: [
          const SizedBox(height: 16),
          _Section(
            children: [
              _SettingRow(
                key: const Key('drawer-add-account'),
                leading: _RoundIcon(
                  icon: LucideIcons.plus,
                  color: scheme.onSurfaceVariant,
                ),
                title: _labels.addAccount,
                onTap: _addAccount,
                showChevron: false,
              ),
              if (MailChime.supported && _sound == null)
                ListTile(
                  title: Text(_labels.chime),
                  subtitle: _loading ? null : Text(_labels.soundError),
                  trailing: _loading
                      ? const CircularProgressIndicator.adaptive()
                      : const Icon(LucideIcons.refreshCw),
                  onTap: _loading ? null : _readSound,
                )
              else if (MailChime.supported)
                SwitchListTile(
                  title: Text(_labels.chime),
                  subtitle: Text(_labels.foreground),
                  value: _sound!,
                  onChanged: _loading ? null : _toggleSound,
                ),
              _SettingRow(
                key: const Key('courly-privacy'),
                leading: _RoundIcon(
                  icon: LucideIcons.shieldCheck,
                  color: scheme.onSurfaceVariant,
                ),
                title: _PrivacyLabels.of(context).title,
                onTap: () => _openPrivacyPolicy(context),
              ),
            ],
          ),
        ],
      ),
    );
  }
}

/// A grouped, rounded section of rows, as in iOS Settings and Mail.
class _Section extends StatelessWidget {
  const _Section({required this.children});

  final List<Widget> children;

  @override
  Widget build(BuildContext context) {
    final scheme = Theme.of(context).colorScheme;
    final rows = <Widget>[];
    for (var index = 0; index < children.length; index++) {
      if (index > 0) {
        rows.add(
          Padding(
            padding: const EdgeInsets.only(left: 64),
            child: Divider(height: 0.6, color: scheme.outlineVariant),
          ),
        );
      }
      rows.add(children[index]);
    }
    return Padding(
      padding: const EdgeInsets.fromLTRB(16, 0, 16, 24),
      child: ClipRRect(
        borderRadius: BorderRadius.circular(16),
        child: Material(
          color: scheme.surface,
          child: Column(children: rows),
        ),
      ),
    );
  }
}

class _SettingRow extends StatelessWidget {
  const _SettingRow({
    super.key,
    required this.leading,
    required this.title,
    required this.onTap,
    this.showChevron = true,
  });

  final Widget leading;
  final String title;
  final VoidCallback onTap;
  final bool showChevron;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final scheme = theme.colorScheme;
    return InkWell(
      onTap: onTap,
      child: ConstrainedBox(
        constraints: const BoxConstraints(minHeight: 56),
        child: Padding(
          padding: const EdgeInsets.fromLTRB(16, 10, 12, 10),
          child: Row(
            children: [
              SizedBox(width: 36, child: Center(child: leading)),
              const SizedBox(width: 12),
              Expanded(child: Text(title, style: theme.textTheme.titleMedium)),
              if (showChevron)
                Icon(
                  LucideIcons.chevronRight,
                  size: 18,
                  color: scheme.onSurfaceVariant,
                ),
            ],
          ),
        ),
      ),
    );
  }
}

class _RoundIcon extends StatelessWidget {
  const _RoundIcon({required this.icon, required this.color});

  final IconData icon;
  final Color color;

  @override
  Widget build(BuildContext context) {
    return Container(
      width: 32,
      height: 32,
      decoration: BoxDecoration(
        color: color.withValues(alpha: 0.12),
        shape: BoxShape.circle,
      ),
      child: Icon(icon, size: 17, color: color),
    );
  }
}

const _policyUrl =
    'https://github.com/Soflutionltd/privacy/blob/wip/courly-mobile/courly-mobile.md';

enum _PrivacyLabels {
  en('Privacy policy', 'Could not open the privacy policy.'),
  fr(
    'Politique de confidentialité',
    'Impossible d’ouvrir la politique de confidentialité.',
  );

  const _PrivacyLabels(this.title, this.failure);
  final String title;
  final String failure;

  static _PrivacyLabels of(BuildContext context) {
    final language = View.of(context).platformDispatcher.locale.languageCode;
    return language == 'fr' ? fr : en;
  }
}

Future<void> _openPrivacyPolicy(BuildContext context) async {
  try {
    if (await launchUrl(
      Uri.parse(_policyUrl),
      mode: LaunchMode.externalApplication,
    )) {
      return;
    }
  } on PlatformException {
    // The operating system could not hand the URL to a browser.
  }
  if (!context.mounted) return;
  ScaffoldMessenger.of(context).showSnackBar(
    SnackBar(
      content: Text('${_PrivacyLabels.of(context).failure} $_policyUrl'),
    ),
  );
}
