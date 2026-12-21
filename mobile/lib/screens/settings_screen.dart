import 'package:courly_mobile/src/rust/api/thread.dart' show courlyDevice;
import 'package:courly_mobile/src/rust/api/push.dart' show configurePreviews;

import 'dart:io';

import 'package:courly_mobile/mail_push.dart';
import 'package:courly_mobile/mail_labels.dart';
import 'package:courly_mobile/mail_chime.dart';
import 'package:courly_mobile/mail_preferences.dart';
import 'package:courly_mobile/src/rust/api/mailbox.dart' show AccountSummary;
import 'package:courly_mobile/screens/add_account_screen.dart';
import 'package:courly_mobile/widgets/glass.dart';
import 'package:flutter/services.dart' show PlatformException;
import 'package:lucide_icons_flutter/lucide_icons.dart';
import 'package:material_ui/material_ui.dart';
import 'package:url_launcher/url_launcher.dart';

class SettingsScreen extends StatefulWidget {
  const SettingsScreen({super.key, this.directory, this.accounts = const []});

  final String? directory;
  final List<AccountSummary> accounts;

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
      _refreshPush();
      if (enabled) await MailChime.play();
    } on PlatformException {
      if (mounted) {
        ScaffoldMessenger.of(context)
            .showSnackBar(SnackBar(content: Text(_labels.soundError)));
      }
    }
  }

  Future<void> _pair(bool fr) async {
    final digest = await courlyDevice();
    if (!mounted || !RegExp(r'^[a-f0-9]{80}$').hasMatch(digest)) return;
    final platform = Platform.isAndroid
        ? 'Android'
        : (MediaQuery.sizeOf(context).shortestSide >= 600 ? 'iPad' : 'iPhone');
    final code = digest.substring(74).toUpperCase();
    final confirmed = await showDialog<bool>(
      context: context,
      builder: (context) => AlertDialog(
        title: Text(fr ? 'Autoriser cet appareil ?' : 'Authorize this device?'),
        content: Text(
          fr
              ? 'Synchroniser vos boîtes Microsoft actuelles et futures avec vos appareils autorisés ? Courly conservera les autorisations chiffrées.\n\nCode à saisir dans Courly Web : $code'
              : 'Sync current and future Microsoft mailboxes across authorized devices? Courly will store encrypted permissions.\n\nEnter this code in Courly Web: $code',
        ),
        actions: [
          TextButton(
            onPressed: () => Navigator.pop(context, false),
            child: Text(fr ? 'Annuler' : 'Cancel'),
          ),
          TextButton(
            onPressed: () => Navigator.pop(context, true),
            child: Text(
              fr ? 'Autoriser cet appareil' : 'Authorize this device',
            ),
          ),
        ],
      ),
    );
    if (confirmed == true &&
        !await launchUrl(
          Uri.parse(
            'https://courly-web.antoinep-templates.workers.dev/#mailboxes/$platform/${digest.substring(0, 74)}',
          ),
          mode: LaunchMode.externalApplication,
        )) {
      throw StateError('courly_link');
    }
  }

  void _refreshPush() {
    final directory = widget.directory;
    if (directory != null) {
      MailPush.instance.refresh(
        directory,
        widget.accounts.map((account) => account.id),
        force: true,
      );
    }
  }

  Widget _pushStatus(bool fr) {
    final push = MailPush.instance;
    return ListenableBuilder(
      listenable: push,
      builder: (context, _) {
        final detail = switch (push.state) {
          PushState.active =>
            fr
                ? 'Comptes actifs · ${push.covered}'
                : 'Active accounts · ${push.covered}',
          PushState.partial =>
            fr
                ? 'Comptes actifs · ${push.covered}. Touchez pour réessayer les autres.'
                : 'Active accounts · ${push.covered}. Tap to retry the others.',
          PushState.denied =>
            fr
                ? 'Autorisez les alertes dans iOS.'
                : 'Allow alerts in iOS Settings.',
          PushState.error =>
            fr
                ? 'Connexion impossible. Touchez pour réessayer.'
                : 'Could not connect. Tap to retry.',
          PushState.unsupported =>
            fr
                ? 'Ajoutez un compte pour recevoir les alertes.'
                : 'Add an account to receive alerts.',
          PushState.idle => fr ? 'Activer les alertes' : 'Enable alerts',
          PushState.connecting => fr ? 'Connexion en cours' : 'Connecting',
        };
        return ListTile(
          leading: const Icon(LucideIcons.bell),
          title: Text(fr ? 'Nouveaux messages' : 'New messages'),
          subtitle: Text(detail),
          onTap: switch (push.state) {
            PushState.denied => () => _notifications(preview: false),
            PushState.connecting || PushState.unsupported => null,
            _ => _refreshPush,
          },
        );
      },
    );
  }

  Future<void> _notifications({required bool preview}) async {
    final fr = _fr;
    String notice;
    try {
      if (!preview) {
        await MailChime.notificationSettings();
        return;
      }
      await MailChime.testNotification(fr);
      notice = fr
          ? 'Verrouillez votre iPhone. Alerte de test dans 10 secondes.'
          : 'Lock your iPhone. Test alert in 10 seconds.';
    } on PlatformException catch (error) {
      notice = error.code == 'denied'
          ? (fr
                ? 'Autorisez les notifications dans les réglages iOS.'
                : 'Allow notifications in iOS Settings.')
          : (fr
                ? 'Notifications indisponibles.'
                : 'Notifications unavailable.');
    }
    if (mounted) {
      ScaffoldMessenger.of(context)
          .showSnackBar(SnackBar(content: Text(notice)));
    }
  }

  Future<void> _addAccount() async {
    final added = await showAddAccountSheet(context);
    if (added == true && mounted) Navigator.of(context).pop();
  }

  String _query = '';
  bool _saving = false;

  Future<void> _save(Future<void> Function() change) async {
    if (_saving) return;
    setState(() => _saving = true);
    try {
      await change();
    } on Exception {
      if (mounted) {
        ScaffoldMessenger.of(context).showSnackBar(
          SnackBar(
            content: Text(
              _fr
                  ? 'Impossible d’enregistrer ce réglage.'
                  : 'Could not save this setting.',
            ),
          ),
        );
      }
    } finally {
      if (mounted) setState(() => _saving = false);
    }
  }

  bool get _fr =>
      View.of(context).platformDispatcher.locale.languageCode == 'fr';

  String _normalize(String value) => value
      .toLowerCase()
      .replaceAll(RegExp('[éèêë]'), 'e')
      .replaceAll('ç', 'c')
      .replaceAll('ô', 'o');

  @override
  Widget build(BuildContext context) => ListenableBuilder(
    listenable: mailPreferences,
    builder: (context, child) => _settings(context),
  );

  Widget _settings(BuildContext context) {
    final fr = _fr;
    final prefs = mailPreferences;
    final scheme = Theme.of(context).colorScheme;
    final accounts = fr ? 'Comptes' : 'Accounts';
    final mail = fr ? 'Courrier' : 'Mail';
    final appearance = fr ? 'Apparence' : 'Appearance';
    final preview = fr ? 'Aperçu' : 'Preview';
    final gestures = fr ? 'Gestes de balayage' : 'Swipe gestures';
    final suggestions = fr
        ? 'Suggestions de destinataires'
        : 'Recipient suggestions';
    final calendar = fr ? 'Calendrier' : 'Calendar';
    final replies = fr ? 'Réponses automatiques' : 'Automatic replies';
    final modes = {
      ThemeMode.system: fr ? 'Système' : 'System',
      ThemeMode.light: fr ? 'Clair' : 'Light',
      ThemeMode.dark: fr ? 'Sombre' : 'Dark',
    };
    bool matches(String text) => _normalize(text).contains(_query);
    final sections = <Widget>[];
    void group(String title, List<Widget> rows) {
      if (rows.isEmpty) return;
      sections.add(
        Column(
          key: ValueKey(title),
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Padding(
              padding: const EdgeInsets.fromLTRB(32, 0, 16, 8),
              child: Text(title, style: Theme.of(context).textTheme.titleSmall),
            ),
            _Section(children: rows),
          ],
        ),
      );
    }

    Widget toggle(
      String label,
      bool value,
      Future<void> Function(bool) change, {
      String? subtitle,
    }) => SwitchListTile.adaptive(
      title: Text(label),
      subtitle: subtitle == null ? null : Text(subtitle),
      value: value,
      onChanged: _saving ? null : (enabled) => _save(() => change(enabled)),
    );
    Widget choice<T extends Object>(
      String title,
      T current,
      Map<T, String> options,
      Future<void> Function(T) change,
    ) => PopupMenuButton<T>(
      enabled: !_saving,
      initialValue: current,
      onSelected: (value) => _save(() => change(value)),
      itemBuilder: (_) => [
        for (final entry in options.entries)
          PopupMenuItem(value: entry.key, child: Text(entry.value)),
      ],
      child: ListTile(
        title: Text(title),
        subtitle: Text(options[current]!),
        trailing: const Icon(LucideIcons.chevronDown, size: 18),
      ),
    );

    if (matches(accounts) ||
        matches(_labels.addAccount) ||
        widget.accounts.any(
          (account) => matches('${account.name} ${account.email}'),
        )) {
      sections.add(
        _Section(
          key: const Key('settings-accounts'),
          children: [
            ExpansionTile(
              leading: _RoundIcon(
                icon: LucideIcons.circleUserRound,
                color: scheme.onSurfaceVariant,
              ),
              title: Text(accounts),
              shape: const Border(),
              children: [
                if (widget.accounts.isEmpty)
                  ListTile(title: Text(fr ? 'Aucun compte' : 'No accounts')),
                for (final account in widget.accounts)
                  ListTile(
                    title: Text(account.email),
                    subtitle: account.name.isEmpty ? null : Text(account.name),
                  ),
              ],
            ),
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
          ],
        ),
      );
    }
    if (widget.directory != null && matches('Courly account compte')) {
      group(fr ? 'Compte Courly' : 'Courly account', [
        ListTile(
          leading: const Icon(Icons.devices),
          title: Text(fr ? 'Autoriser cet appareil' : 'Authorize this device'),
          onTap: _saving ? null : () => _save(() => _pair(fr)),
        ),
      ]);
    }
    group(mail, [
      if (matches('$mail $appearance ${modes.values.join(' ')}'))
        choice(
          appearance,
          prefs.themeMode,
          modes,
          (value) =>
              prefs.update(directory: widget.directory, themeMode: value),
        ),
      if (matches('$mail $preview ${fr ? "lignes" : "lines"}'))
        choice(
          preview,
          prefs.previewLines,
          {
            0: fr ? 'Aucun' : 'None',
            1: fr ? '1 ligne' : '1 line',
            for (final count in [2, 3])
              count: fr ? '$count lignes' : '$count lines',
          },
          (value) =>
              prefs.update(directory: widget.directory, previewLines: value),
        ),
      if (matches('$mail $gestures'))
        toggle(
          gestures,
          prefs.swipeEnabled,
          (value) =>
              prefs.update(directory: widget.directory, swipeEnabled: value),
        ),
      if (matches('$mail Signature'))
        toggle(
          'Signature',
          prefs.signatureEnabled,
          (value) => prefs.update(
            directory: widget.directory,
            signatureEnabled: value,
          ),
        ),
    ]);

    group('Notifications', [
      if (MailPush.previewSupported &&
          widget.directory != null &&
          matches(
            fr
                ? 'Notifications écran verrouillé aperçu message'
                : 'Notifications Lock Screen preview message',
          ))
        choice<bool>(
          fr ? 'Écran verrouillé' : 'Lock Screen',
          prefs.lockScreenPreview,
          {
            false: fr ? 'Nouveau message' : 'New message',
            true: fr
                ? 'Extrait du message (Microsoft)'
                : 'Message preview (Microsoft)',
          },
          (value) async {
            final directory = widget.directory!;
            await configurePreviews(dataDir: directory, enabled: value);
            try {
              await prefs.update(
                directory: directory,
                lockScreenPreview: value,
              );
            } catch (_) {
              await configurePreviews(
                dataDir: directory,
                enabled: prefs.lockScreenPreview,
              );
              rethrow;
            }
            _refreshPush();
          },
        ),
      if (matches(
        fr
            ? 'Notifications masquer expéditeur adresse confidentialité'
            : 'Notifications hide sender address privacy',
      ))
        toggle(
          fr ? 'Masquer l’expéditeur' : 'Hide sender',
          prefs.hideNotificationDetails,
          (value) => prefs.update(
            directory: widget.directory,
            hideNotificationDetails: value,
          ),
          subtitle: fr
              ? 'Dans les alertes quand Courly est ouvert.'
              : 'For alerts while Courly is open.',
        ),
      if (MailPush.supported &&
          matches(
            fr
                ? 'Notifications nouveaux messages Microsoft'
                : 'Notifications new messages Microsoft',
          ))
        _pushStatus(fr),
      if (matches('Notifications ${_labels.chime}'))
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
            subtitle: Text(
              MailPush.supported
                  ? (fr
                        ? 'Dans Courly et pour les alertes Microsoft'
                        : 'In Courly and for Microsoft alerts')
                  : _labels.foreground,
            ),
            value: _sound!,
            onChanged: _loading ? null : _toggleSound,
          ),
      if (MailChime.supported &&
          matches(
            fr
                ? 'Notifications Tester une notification Alerte locale son Plume'
                : 'Notifications Test a notification Local alert Plume sound',
          ))
        ListTile(
          leading: const Icon(LucideIcons.bellRing),
          title: Text(fr ? 'Tester une notification' : 'Test a notification'),
          subtitle: Text(
            fr
                ? 'Alerte locale dans 10 secondes.'
                : 'Local alert in 10 seconds.',
          ),
          onTap: () => _notifications(preview: true),
        ),
      if (MailChime.supported &&
          matches(
            fr
                ? 'Notifications dans iOS écran verrouillé autorisations'
                : 'iOS notification settings lock screen permissions',
          ))
        ListTile(
          leading: const Icon(LucideIcons.settings),
          title: Text(
            fr ? 'Notifications dans iOS' : 'iOS notification settings',
          ),
          trailing: const Icon(LucideIcons.externalLink, size: 18),
          onTap: () => _notifications(preview: false),
        ),
    ]);
    group('Contacts', [
      if (matches('Contacts Apple $suggestions'))
        toggle(
          'Apple',
          prefs.appleContacts,
          (value) =>
              prefs.update(directory: widget.directory, appleContacts: value),
          subtitle: suggestions,
        ),
      if (matches('Contacts Microsoft $suggestions'))
        toggle(
          'Microsoft',
          prefs.microsoftContacts,
          (value) => prefs.update(
            directory: widget.directory,
            microsoftContacts: value,
          ),
          subtitle: suggestions,
        ),
    ]);
    group('Microsoft Outlook', [
      for (final entry in {
        calendar: 'calendar/',
        replies: 'mail/options/mail/automaticReplies/automaticRepliesOption',
      }.entries)
        if (matches('Microsoft Outlook ${entry.key}'))
          ListTile(
            leading: _RoundIcon(
              icon: entry.key == calendar
                  ? LucideIcons.calendar
                  : LucideIcons.reply,
              color: scheme.onSurfaceVariant,
            ),
            title: Text(entry.key),
            subtitle: Text(
              fr
                  ? 'S’ouvre dans Outlook sur le Web, hors de Courly.'
                  : 'Opens in Outlook on the web outside Courly.',
            ),
            trailing: const Icon(LucideIcons.externalLink, size: 18),
            onTap: () => _openExternal(
              context,
              'https://outlook.office.com/${entry.value}',
              fr ? 'Impossible d’ouvrir Outlook.' : 'Could not open Outlook.',
            ),
          ),
    ]);
    final blockImages = fr
        ? 'Bloquer les images distantes'
        : 'Block remote images';
    group(fr ? 'Confidentialité' : 'Privacy', [
      if (matches(blockImages))
        toggle(
          blockImages,
          prefs.blockRemoteImages,
          (value) => prefs.update(
            directory: widget.directory,
            blockRemoteImages: value,
          ),
          subtitle: fr
              ? 'Le chargement des images peut signaler à l’expéditeur que vous avez ouvert son mail.'
              : 'Loading images can tell senders when you open their email.',
        ),
      if (matches(_PrivacyLabels.of(context).title))
        _SettingRow(
          key: const Key('courly-privacy'),
          leading: _RoundIcon(
            icon: LucideIcons.shieldCheck,
            color: scheme.onSurfaceVariant,
          ),
          title: _PrivacyLabels.of(context).title,
          onTap: () => _openExternal(
            context,
            _policyUrl,
            _PrivacyLabels.of(context).failure,
          ),
        ),
    ]);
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

          Padding(
            padding: const EdgeInsets.fromLTRB(16, 0, 16, 16),
            child: TextField(
              key: const Key('settings-search'),
              decoration: InputDecoration(
                hintText: fr ? 'Rechercher un réglage' : 'Search settings',
                prefixIcon: const Icon(LucideIcons.search),
                filled: true,
                fillColor: scheme.surface,
                border: OutlineInputBorder(
                  borderRadius: BorderRadius.circular(16),
                  borderSide: BorderSide.none,
                ),
              ),
              onChanged: (value) =>
                  setState(() => _query = _normalize(value.trim())),
            ),
          ),
          if (sections.isEmpty)
            Center(
              child: Text(fr ? 'Aucun réglage trouvé' : 'No settings found'),
            ),
          Column(children: sections),
        ],
      ),
    );
  }
}

/// A grouped, rounded section of rows, as in iOS Settings and Mail.
class _Section extends StatelessWidget {
  const _Section({super.key, required this.children});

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

Future<void> _openExternal(
  BuildContext context,
  String url,
  String failure,
) async {
  try {
    if (await launchUrl(Uri.parse(url), mode: LaunchMode.externalApplication)) {
      return;
    }
  } on PlatformException {
    // The operating system could not hand the URL to a browser.
  }
  if (!context.mounted) return;
  ScaffoldMessenger.of(context)
      .showSnackBar(SnackBar(content: Text('$failure $url')));
}
