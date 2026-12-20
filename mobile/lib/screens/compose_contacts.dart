import 'dart:async';
import 'dart:io' show Platform;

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
  final directory = await showModalBottomSheet<_Directory>(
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
              Platform.isIOS
                  ? (french ? 'Contacts Apple' : 'Apple Contacts')
                  : (french ? 'Contacts du téléphone' : 'Device contacts'),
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
      accountId: accountId,
      email: email,
      dataDir: dataDir,
      french: french,
    ),
  );
}

class _MailboxDirectory extends StatefulWidget {
  const _MailboxDirectory({
    required this.accountId,
    required this.email,
    required this.dataDir,
    required this.french,
  });
  final String accountId, email, dataDir;
  final bool french;
  @override
  State<_MailboxDirectory> createState() => _MailboxDirectoryState();
}

class _MailboxDirectoryState extends State<_MailboxDirectory> {
  Timer? _timer;
  String _term = '';
  int _revision = 0;
  List<MailboxContact>? _contacts;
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
            ? 'Autorise Courly à lire les contacts Microsoft de cette boîte.'
            : 'Allow Courly to read Microsoft contacts for this mailbox.',
      'contacts_unsupported' =>
        french
            ? 'Sélectionne un expéditeur Microsoft pour accéder à ses contacts.'
            : 'Choose a Microsoft sender to access their contacts.',
      'connection' =>
        french
            ? 'Connexion impossible. Vérifie le compte sélectionné.'
            : 'Could not connect. Check the selected account.',
      _ =>
        french
            ? 'Contacts indisponibles pour le moment.'
            : 'Contacts are temporarily unavailable.',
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
      _contacts = null;
      _error = null;
    });
    _timer = Timer(const Duration(milliseconds: 280), _load);
  }

  Future<void> _load() async {
    final revision = ++_revision;
    try {
      final contacts = await mailboxContacts(
        dataDir: widget.dataDir,
        accountId: widget.accountId,
        query: _term,
      );
      if (!mounted || revision != _revision) return;
      setState(() => _contacts = contacts);
    } catch (error) {
      if (!mounted || revision != _revision) return;
      setState(
        () => _error = error.toString().contains('contacts_reconnect_required')
            ? 'contacts_reconnect_required'
            : error.toString().contains('contacts_unsupported')
            ? 'contacts_unsupported'
            : 'unavailable',
      );
    }
  }

  @override
  Widget build(BuildContext context) {
    final contacts = _contacts;
    final needsAccess =
        _error == 'contacts_reconnect_required' || _error == 'connection';
    final french = widget.french;
    return Padding(
      padding: EdgeInsets.only(bottom: MediaQuery.viewInsetsOf(context).bottom),
      child: FractionallySizedBox(
        heightFactor: .88,
        child: SafeArea(
          child: Column(
            children: [
              ListTile(
                title: const Text('Microsoft'),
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
              Expanded(
                child: _error != null
                    ? ListView(
                        padding: const EdgeInsets.all(24),
                        children: [
                          Text(_explanation, textAlign: TextAlign.center),
                          if (_error != 'contacts_unsupported')
                            TextButton(
                              onPressed: _connecting
                                  ? null
                                  : needsAccess
                                  ? _connect
                                  : () => _search(_term),
                              child: Text(
                                needsAccess
                                    ? (french
                                          ? 'Se connecter à Microsoft'
                                          : 'Connect to Microsoft')
                                    : french
                                    ? 'Réessayer'
                                    : 'Retry',
                              ),
                            ),
                        ],
                      )
                    : contacts == null
                    ? const Center(child: CircularProgressIndicator())
                    : contacts.isEmpty
                    ? Center(
                        child: Text(french ? 'Aucun résultat' : 'No results'),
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
                            onTap: () => Navigator.pop(context, contact.email),
                          );
                        },
                      ),
              ),
            ],
          ),
        ),
      ),
    );
  }
}
