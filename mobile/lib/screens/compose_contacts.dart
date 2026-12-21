import 'dart:async';

import 'package:flutter/foundation.dart'
    show TargetPlatform, defaultTargetPlatform;
import 'package:courly_mobile/mail_preferences.dart';

import 'package:courly_mobile/src/rust/api/contacts.dart';
import 'package:courly_mobile/src/rust/api/microsoft.dart';
import 'package:flutter/services.dart';
import 'package:flutter_web_auth_2/flutter_web_auth_2.dart';
import 'package:lucide_icons_flutter/lucide_icons.dart';
import 'package:material_ui/material_ui.dart';

Future<void> authorizeMicrosoftContacts(
  String directory,
  String accountId,
) async {
  final start = await microsoftContactsReconnectStart(
    dataDir: directory,
    accountId: accountId,
  );
  final callback = await FlutterWebAuth2.authenticate(
    url: start.authUrl,
    callbackUrlScheme: start.callbackScheme,
  );
  await microsoftSignInFinish(callbackUrl: callback);
}

enum _Directory { device, mailbox }

Future<String?> pickRecipient(
  BuildContext context, {
  required String accountId,
  required String email,
  required String dataDir,
  required bool french,
}) async {
  final ios = defaultTargetPlatform == TargetPlatform.iOS;
  final directory = ios
      ? _Directory.mailbox
      : await showModalBottomSheet<_Directory>(
          context: context,
          builder: (context) => SafeArea(
            child: ListView(
              shrinkWrap: true,
              padding: const EdgeInsets.all(14),
              children: [
                ListTile(
                  title: Text(
                    'Contacts',
                    style: Theme.of(context).textTheme.titleMedium,
                  ),
                ),
                ListTile(
                  leading: const Icon(LucideIcons.contactRound),
                  title: Text(
                    french ? 'Contacts du téléphone' : 'Device contacts',
                  ),
                  trailing: const Icon(LucideIcons.chevronRight),
                  onTap: () => Navigator.pop(context, _Directory.device),
                ),
                ListTile(
                  leading: const Icon(LucideIcons.mail),
                  title: const Text('Microsoft'),
                  subtitle: Text(email),
                  trailing: const Icon(LucideIcons.chevronRight),
                  onTap: () => Navigator.pop(context, _Directory.mailbox),
                ),
              ],
            ),
          ),
        );
  if (directory == null || !context.mounted) return null;
  if (directory == _Directory.device) {
    return const MethodChannel('courly/contacts')
        .invokeMethod<String>('pickEmail');
  }
  return showModalBottomSheet<String>(
    context: context,
    isScrollControlled: true,
    useSafeArea: true,
    builder: (_) => _MailboxDirectory(
      includeApple: ios,
      accountId: accountId,
      email: email,
      dataDir: dataDir,
      french: french,
    ),
  );
}

class _MailboxDirectory extends StatefulWidget {
  const _MailboxDirectory({
    required this.includeApple,
    required this.accountId,
    required this.email,
    required this.dataDir,
    required this.french,
  });
  final String accountId, email, dataDir;
  final bool french;
  final bool includeApple;
  @override
  State<_MailboxDirectory> createState() => _MailboxDirectoryState();
}

class _MailboxDirectoryState extends State<_MailboxDirectory> {
  Timer? _timer;
  String _term = '';
  int _revision = 0;
  List<MailboxContact> _apple = const [], _microsoft = const [];
  bool _loading = true;
  List<MailboxContact>? _merged;
  String? _appleError;
  String? _error;
  bool _connecting = false;

  Future<void> _connect() async {
    if (_connecting) return;
    setState(() => _connecting = true);
    try {
      await authorizeMicrosoftContacts(widget.dataDir, widget.accountId);
      if (mounted) _search(_term);
    } catch (error) {
      if (mounted &&
          !(error is PlatformException && error.code == 'CANCELED')) {
        setState(() => _error = 'connection');
      }
    } finally {
      if (mounted) setState(() => _connecting = false);
    }
  }

  String get _explanation {
    final french = widget.french;
    return switch (_error) {
      'contacts_reconnect_required' =>
        french
            ? 'Autorisez Courly à lire les contacts Microsoft de cette boîte.'
            : 'Allow Courly to read Microsoft contacts for this mailbox.',
      'contacts_unsupported' =>
        french
            ? 'Sélectionnez un expéditeur Microsoft pour accéder à ses contacts.'
            : 'Choose a Microsoft sender to access their contacts.',
      'connection' =>
        french
            ? 'Connexion impossible. Vérifiez le compte sélectionné.'
            : 'Could not connect. Check the selected account.',
      _ =>
        french
            ? 'Contacts Microsoft indisponibles pour le moment.'
            : 'Microsoft contacts are temporarily unavailable.',
    };
  }

  @override
  void initState() {
    super.initState();
    _load();
  }

  @override
  void dispose() {
    _timer?.cancel();
    super.dispose();
  }

  void _search(String term) {
    _timer?.cancel();
    _revision++;
    setState(() {
      _term = term.trim();
      _merged = null;
      _apple = _microsoft = const [];
      _appleError = null;
      _loading = true;
      _error = null;
    });
    _timer = Timer(const Duration(milliseconds: 280), _load);
  }

  Future<void> _load() async {
    final revision = ++_revision;
    final query = _term;
    bool current() => mounted && revision == _revision;
    Future<void> readApple() async {
      try {
        final rows = await const MethodChannel('courly/contacts')
            .invokeListMethod<Map<Object?, Object?>>('listEmails', query);
        if (!current()) return;
        _merged = null;
        setState(
          () => _apple = [
            for (final row in rows ?? const <Map<Object?, Object?>>[])
              MailboxContact(
                name: row['name'] as String,
                email: row['email'] as String,
              ),
          ],
        );
      } catch (error) {
        if (!current()) return;
        setState(
          () => _appleError =
              error is PlatformException && error.code == 'contacts_denied'
              ? 'denied'
              : 'unavailable',
        );
      }
    }

    Future<void> readMicrosoft() async {
      try {
        final rows = await mailboxContacts(
          dataDir: widget.dataDir,
          accountId: widget.accountId,
          query: query,
        );
        if (!current()) return;
        setState(() {
          _merged = null;
          _microsoft = rows;
        });
      } catch (error) {
        if (!current()) return;
        setState(
          () =>
              _error = error.toString().contains('contacts_reconnect_required')
              ? 'contacts_reconnect_required'
              : error.toString().contains('contacts_unsupported')
              ? 'contacts_unsupported'
              : 'unavailable',
        );
      }
    }

    await Future.wait([
      if (widget.includeApple && mailPreferences.appleContacts) readApple(),
      if (!widget.includeApple || mailPreferences.microsoftContacts)
        readMicrosoft(),
    ]);
    if (current()) setState(() => _loading = false);
  }

  @override
  Widget build(BuildContext context) {
    final contacts = _merged ??= mergedContacts(_apple, _microsoft);
    final needsAccess =
        _error == 'contacts_reconnect_required' || _error == 'connection';
    final french = widget.french;
    final unavailable =
        _error != null &&
        (!widget.includeApple ||
            !mailPreferences.appleContacts ||
            _error != 'contacts_unsupported');
    return Padding(
      padding: EdgeInsets.only(bottom: MediaQuery.viewInsetsOf(context).bottom),
      child: FractionallySizedBox(
        heightFactor: .88,
        child: SafeArea(
          child: Column(
            children: [
              ListTile(
                title: Text(widget.includeApple ? 'Contacts' : 'Microsoft'),
                subtitle: Text(widget.email),
                trailing: const CloseButton(),
              ),
              Padding(
                padding: const EdgeInsets.symmetric(horizontal: 16),
                child: TextField(
                  autocorrect: false,
                  enabled: !_connecting,
                  onChanged: _search,
                  decoration: InputDecoration(
                    hintText: french
                        ? 'Nom ou adresse e-mail'
                        : 'Name or email',
                    prefixIcon: const Icon(LucideIcons.search),
                    filled: true,
                    fillColor: Theme.of(context).colorScheme.surfaceContainer,
                    border: OutlineInputBorder(
                      borderRadius: BorderRadius.circular(18),
                      borderSide: BorderSide.none,
                    ),
                  ),
                ),
              ),
              if (_loading && contacts.isNotEmpty)
                const LinearProgressIndicator(),
              Expanded(
                child: Column(
                  children: [
                    if (_appleError != null)
                      ListTile(
                        dense: true,
                        title: Text(
                          _appleError == 'denied'
                              ? (french
                                    ? 'Autorisez les contacts dans les réglages iOS de Courly.'
                                    : 'Allow contacts in Courly’s iOS settings.')
                              : (french
                                    ? 'Contacts Apple indisponibles.'
                                    : 'Apple Contacts unavailable.'),
                        ),
                        trailing: IconButton(
                          icon: const Icon(LucideIcons.refreshCw),
                          tooltip: french ? 'Réessayer' : 'Retry',
                          onPressed: () => _search(_term),
                        ),
                      ),
                    if (unavailable)
                      ListTile(
                        dense: true,
                        title: Text(_explanation),
                        onTap: _connecting || _error == 'contacts_unsupported'
                            ? null
                            : needsAccess
                            ? _connect
                            : () => _search(_term),
                        trailing: _error == 'contacts_unsupported'
                            ? null
                            : Icon(
                                needsAccess
                                    ? LucideIcons.chevronRight
                                    : LucideIcons.refreshCw,
                              ),
                      ),
                    Expanded(
                      child:
                          contacts.isEmpty &&
                              !_loading &&
                              (unavailable || _appleError != null)
                          ? const SizedBox.shrink()
                          : _loading && contacts.isEmpty
                          ? const Center(child: CircularProgressIndicator())
                          : contacts.isEmpty
                          ? Center(
                              child: Text(
                                widget.includeApple &&
                                        !mailPreferences.appleContacts &&
                                        !mailPreferences.microsoftContacts
                                    ? (french
                                          ? 'Activez une source dans Réglages > Contacts.'
                                          : 'Enable a source in Settings > Contacts.')
                                    : (french
                                          ? 'Aucun résultat'
                                          : 'No results'),
                              ),
                            )
                          : ListView.builder(
                              keyboardDismissBehavior:
                                  ScrollViewKeyboardDismissBehavior.onDrag,
                              itemCount: contacts.length,
                              itemBuilder: (context, index) {
                                final contact = contacts[index];
                                return ListTile(
                                  title: Text(
                                    contact.name.isEmpty
                                        ? contact.email
                                        : contact.name,
                                  ),
                                  subtitle: contact.name.isEmpty
                                      ? null
                                      : Text(contact.email),
                                  onTap: () =>
                                      Navigator.pop(context, contact.email),
                                );
                              },
                            ),
                    ),
                  ],
                ),
              ),
            ],
          ),
        ),
      ),
    );
  }
}

List<MailboxContact> mergedContacts(
  List<MailboxContact> apple,
  List<MailboxContact> microsoft,
) {
  final valid = RegExp(r'^[^@,;<>\s]+@[^@,;<>\s]+\.[^@,;<>\s]+$');
  final unique = <String, MailboxContact>{};
  for (final source in [apple, microsoft]) {
    for (final contact in source) {
      final email = contact.email.trim();
      if (!valid.hasMatch(email)) continue;
      final key = email.toLowerCase();
      final previous = unique[key];
      final name = contact.name.trim();
      if (previous == null || (previous.name.isEmpty && name.isNotEmpty)) {
        unique[key] = MailboxContact(
          name: name.toLowerCase() == key ? '' : name,
          email: email,
        );
      }
    }
  }
  String label(MailboxContact item) =>
      (item.name.isEmpty ? item.email : item.name).toLowerCase();
  return unique.values.toList()..sort((a, b) {
    final byName = label(a).compareTo(label(b));
    return byName == 0 ? a.email.compareTo(b.email) : byName;
  });
}
