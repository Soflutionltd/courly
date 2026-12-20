import 'package:courly_mobile/src/rust/api/accounts.dart';
import 'package:courly_mobile/widgets/account_field.dart';
import 'package:courly_mobile/widgets/glass.dart';
import 'package:lucide_icons_flutter/lucide_icons.dart';
import 'package:material_ui/material_ui.dart';
import 'package:url_launcher/url_launcher.dart';

/// The password step for IMAP mailboxes. For Gmail it explains the app
/// password Google requires and links to the page that makes one. The
/// servers discovery found are shown folded and stay editable; when
/// nothing was found they are open and required.
class PasswordAccountScreen extends StatefulWidget {
  const PasswordAccountScreen({
    super.key,
    required this.email,
    required this.discovered,
  });

  final String email;
  final DiscoveredAccount discovered;

  @override
  State<PasswordAccountScreen> createState() => _PasswordAccountScreenState();
}

class _PasswordAccountScreenState extends State<PasswordAccountScreen> {
  static const _securities = ['tls', 'starttls'];

  final _password = TextEditingController();
  late final TextEditingController _imapHost;
  late final TextEditingController _imapPort;
  late final TextEditingController _smtpHost;
  late final TextEditingController _smtpPort;
  late final TextEditingController _username;
  late String _imapSecurity;
  late String _smtpSecurity;
  bool _isWorking = false;
  bool _isPasswordHidden = true;
  String? _error;

  @override
  void initState() {
    super.initState();
    final servers = widget.discovered.servers;
    _imapHost = TextEditingController(text: servers?.imapHost ?? '');
    _imapPort = TextEditingController(text: '${servers?.imapPort ?? 993}');
    _smtpHost = TextEditingController(text: servers?.smtpHost ?? '');
    _smtpPort = TextEditingController(text: '${servers?.smtpPort ?? 465}');
    _username = TextEditingController(text: servers?.username ?? widget.email);
    _imapSecurity = servers?.imapSecurity ?? 'tls';
    _smtpSecurity = servers?.smtpSecurity ?? 'tls';
    for (final controller in [
      _password,
      _imapHost,
      _imapPort,
      _smtpHost,
      _smtpPort,
      _username,
    ]) {
      controller.addListener(() => setState(() {}));
    }
  }

  @override
  void dispose() {
    for (final controller in [
      _password,
      _imapHost,
      _imapPort,
      _smtpHost,
      _smtpPort,
      _username,
    ]) {
      controller.dispose();
    }
    super.dispose();
  }

  bool get _isGmail => widget.discovered.appPasswordUrl != null;

  ImapServers? get _servers {
    final imapPort = int.tryParse(_imapPort.text.trim());
    final smtpPort = int.tryParse(_smtpPort.text.trim());
    final imapHost = _imapHost.text.trim();
    final smtpHost = _smtpHost.text.trim();
    final username = _username.text.trim();
    if (imapPort == null || smtpPort == null) return null;
    if (imapHost.isEmpty || smtpHost.isEmpty || username.isEmpty) return null;
    return ImapServers(
      imapHost: imapHost,
      imapPort: imapPort,
      imapSecurity: _imapSecurity,
      smtpHost: smtpHost,
      smtpPort: smtpPort,
      smtpSecurity: _smtpSecurity,
      username: username,
    );
  }

  bool get _canAdd =>
      !_isWorking && _password.text.isNotEmpty && _servers != null;

  Future<void> _openAppPasswords() async {
    final url = widget.discovered.appPasswordUrl;
    if (url == null) return;
    final opened = await launchUrl(
      Uri.parse(url),
      mode: LaunchMode.externalApplication,
    );
    if (!opened && mounted) {
      final fr = usesFrenchAccountLabels(context);
      setState(
        () => _error = fr
            ? 'La page Google n\'a pas pu s\'ouvrir : $url'
            : 'Could not open the Google page: $url',
      );
    }
  }

  Future<void> _add() async {
    final servers = _servers;
    if (servers == null) return;
    setState(() {
      _isWorking = true;
      _error = null;
    });
    try {
      final outcome = await addPasswordAccount(
        email: widget.email,
        password: _password.text,
        servers: servers,
      );
      if (!mounted) return;
      if (outcome.added != null) {
        Navigator.of(context).pop(true);
        return;
      }
      setState(() => _error = _failureText(outcome));
    } catch (_) {
      if (!mounted) return;
      final fr = usesFrenchAccountLabels(context);
      setState(
        () => _error = fr
            ? 'Le compte n\'a pas pu être ajouté.'
            : 'Could not add the account.',
      );
    } finally {
      if (mounted) setState(() => _isWorking = false);
    }
  }

  String _failureText(AddPasswordResult outcome) {
    final fr = usesFrenchAccountLabels(context);
    return switch (outcome.failure) {
      AddFailure.wrongPassword =>
        _isGmail
            ? fr
                  ? 'Google a refusé ce mot de passe. Utilisez un mot de passe d\'application, pas celui de votre compte Google.'
                  : 'Google rejected this password. Use an app password instead of your Google account password.'
            : fr
            ? 'Le serveur a refusé l\'adresse ou le mot de passe.'
            : 'The server rejected the email address or password.',
      AddFailure.unreachable =>
        fr
            ? 'Le serveur ne répond pas. Vérifiez les réglages du serveur ou votre connexion.'
            : 'The server is not responding. Check your server settings or connection.',
      AddFailure.other || null =>
        fr
            ? 'Le compte n\'a pas pu être ajouté.'
            : 'Could not add the account.',
    };
  }

  @override
  Widget build(BuildContext context) {
    final fr = usesFrenchAccountLabels(context);
    final theme = Theme.of(context);
    final isManual = widget.discovered.method == SignInMethod.manual;
    return GlassPage(
      title: widget.email,
      leading: GlassIconButton(
        symbol: 'chevron.left',
        icon: LucideIcons.chevronLeft,
        label: fr ? 'Retour' : 'Back',
        onPressed: () => Navigator.of(context).maybePop(),
      ),
      body: SafeArea(
        child: ListView(
          padding: const EdgeInsets.all(24),
          children: [
            if (_isGmail) ...[
              Card(
                child: Padding(
                  padding: const EdgeInsets.all(16),
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      Text(
                        fr
                            ? 'Mot de passe d\'application Google'
                            : 'Google app password',
                        style: theme.textTheme.titleMedium,
                      ),
                      const SizedBox(height: 8),
                      Text(
                        fr
                            ? 'Gmail demande un mot de passe d\'application, et non celui de votre compte. La validation en deux étapes doit être activée sur votre compte Google. Créez-en un, puis collez-le ci-dessous.'
                            : 'Gmail requires an app password instead of your account password. Enable two-step verification on your Google account, then create an app password and paste it below.',
                      ),
                      const SizedBox(height: 12),
                      OutlinedButton.icon(
                        key: const Key('open-app-passwords'),
                        onPressed: _openAppPasswords,
                        icon: const Icon(LucideIcons.externalLink, size: 18),
                        label: Text(
                          fr
                              ? 'Créer un mot de passe d\'application'
                              : 'Create an app password',
                        ),
                      ),
                    ],
                  ),
                ),
              ),
              const SizedBox(height: 24),
            ],
            TextField(
              key: const Key('password-field'),
              controller: _password,
              enabled: !_isWorking,
              autofocus: true,
              obscureText: _isPasswordHidden,
              autocorrect: false,
              enableSuggestions: false,
              autofillHints: const [AutofillHints.password],
              decoration: accountFieldDecoration(
                context,
                labelText: _isGmail
                    ? fr
                          ? 'Mot de passe d\'application'
                          : 'App password'
                    : fr
                    ? 'Mot de passe'
                    : 'Password',
                suffixIcon: IconButton(
                  tooltip: _isPasswordHidden
                      ? fr
                            ? 'Afficher'
                            : 'Show'
                      : fr
                      ? 'Masquer'
                      : 'Hide',
                  icon: Icon(
                    _isPasswordHidden ? LucideIcons.eye : LucideIcons.eyeOff,
                  ),
                  onPressed: () =>
                      setState(() => _isPasswordHidden = !_isPasswordHidden),
                ),
              ),
            ),
            const SizedBox(height: 16),
            ExpansionTile(
              initiallyExpanded: isManual,
              tilePadding: EdgeInsets.zero,
              title: Text(fr ? 'Réglages du serveur' : 'Server settings'),
              subtitle: isManual
                  ? Text(
                      fr
                          ? 'Courly n\'a pas trouvé ce serveur : saisissez ses réglages.'
                          : 'Courly could not find this server. Enter its settings manually.',
                    )
                  : null,
              children: [
                _ServerFields(
                  label: fr ? 'Réception (IMAP)' : 'Incoming (IMAP)',
                  host: _imapHost,
                  port: _imapPort,
                  security: _imapSecurity,
                  securities: _securities,
                  enabled: !_isWorking,
                  onSecurity: (value) => setState(() => _imapSecurity = value),
                ),
                const SizedBox(height: 16),
                _ServerFields(
                  label: fr ? 'Envoi (SMTP)' : 'Outgoing (SMTP)',
                  host: _smtpHost,
                  port: _smtpPort,
                  security: _smtpSecurity,
                  securities: _securities,
                  enabled: !_isWorking,
                  onSecurity: (value) => setState(() => _smtpSecurity = value),
                ),
                const SizedBox(height: 16),
                TextField(
                  controller: _username,
                  enabled: !_isWorking,
                  autocorrect: false,
                  decoration: accountFieldDecoration(
                    context,
                    labelText: fr ? 'Identifiant' : 'Username',
                  ),
                ),
                const SizedBox(height: 8),
              ],
            ),
            if (_error != null) ...[
              const SizedBox(height: 16),
              Text(
                _error!,
                key: const Key('add-error'),
                style: TextStyle(color: theme.colorScheme.error),
              ),
            ],
            const SizedBox(height: 32),
            FilledButton(
              key: const Key('add-password-account'),
              onPressed: _canAdd ? _add : null,
              child: _isWorking
                  ? const SizedBox.square(
                      dimension: 20,
                      child: CircularProgressIndicator(strokeWidth: 2),
                    )
                  : Text(fr ? 'Ajouter un compte' : 'Add account'),
            ),
          ],
        ),
      ),
    );
  }
}

class _ServerFields extends StatelessWidget {
  const _ServerFields({
    required this.label,
    required this.host,
    required this.port,
    required this.security,
    required this.securities,
    required this.enabled,
    required this.onSecurity,
  });

  final String label;
  final TextEditingController host;
  final TextEditingController port;
  final String security;
  final List<String> securities;
  final bool enabled;
  final ValueChanged<String> onSecurity;

  static String _securityLabel(String value) => switch (value) {
    'tls' => 'SSL/TLS',
    'starttls' => 'STARTTLS',
    _ => throw ArgumentError.value(value, 'security'),
  };

  @override
  Widget build(BuildContext context) {
    final fr = usesFrenchAccountLabels(context);
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Text(label, style: Theme.of(context).textTheme.labelLarge),
        const SizedBox(height: 8),
        TextField(
          controller: host,
          enabled: enabled,
          autocorrect: false,
          keyboardType: TextInputType.url,
          decoration: accountFieldDecoration(
            context,
            labelText: fr ? 'Serveur' : 'Server',
          ),
        ),
        const SizedBox(height: 8),
        Row(
          children: [
            SizedBox(
              width: 100,
              child: TextField(
                controller: port,
                enabled: enabled,
                keyboardType: TextInputType.number,
                decoration: accountFieldDecoration(context, labelText: 'Port'),
              ),
            ),
            const SizedBox(width: 12),
            Expanded(
              child: DropdownButtonFormField<String>(
                initialValue: security,
                decoration: accountFieldDecoration(
                  context,
                  labelText: fr ? 'Sécurité' : 'Security',
                ),
                items: [
                  for (final value in securities)
                    DropdownMenuItem(
                      value: value,
                      child: Text(_securityLabel(value)),
                    ),
                ],
                onChanged: enabled
                    ? (value) {
                        if (value != null) onSecurity(value);
                      }
                    : null,
              ),
            ),
          ],
        ),
      ],
    );
  }
}
