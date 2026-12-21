import 'dart:io';
import 'dart:ui' show ImageFilter;
import 'dart:typed_data';

import 'package:courly_mobile/widgets/mail_field.dart';
import 'package:courly_mobile/mail_preferences.dart';

import 'dart:async';

import 'package:flutter/foundation.dart'
    show TargetPlatform, defaultTargetPlatform;
import 'package:flutter/services.dart' show MethodChannel, PlatformException;

import 'package:courly_mobile/src/rust/api/contacts.dart';
import 'package:courly_mobile/screens/compose_contacts.dart';
import 'package:courly_mobile/src/rust/api/mailbox.dart';
import 'package:courly_mobile/src/rust/api/compose.dart';
import 'package:courly_mobile/src/rust/api/thread.dart';
import 'package:courly_mobile/widgets/message_card.dart';
import 'package:courly_mobile/widgets/glass.dart';
import 'package:lucide_icons_flutter/lucide_icons.dart';
import 'package:material_ui/material_ui.dart';
import 'package:webview_flutter/webview_flutter.dart';

/// Writes a new message or a reply. The reply arrives addressed and with
/// its subject, the original collapsed below the signature. Pops
/// with `true` once the engine has taken the mail.
class ComposeScreen extends StatefulWidget {
  const ComposeScreen({
    super.key,
    required this.dataDir,
    required this.mode,
    required this.accountId,
    this.replySource,
    this.forwardAsAttachment = false,
    this.forwardSubject = '',
    this.history = const [],
    this.historyAttachments = const {},
  });

  final String dataDir;
  final ComposeMode mode;
  final String accountId;
  final ReplySource? replySource;
  final bool forwardAsAttachment;
  final String forwardSubject;
  final List<MessageView> history;
  final Map<String, List<AttachmentView>> historyAttachments;

  @override
  State<ComposeScreen> createState() => _ComposeScreenState();
}

class _ComposeScreenState extends State<ComposeScreen> {
  final _to = TextEditingController();
  final _cc = TextEditingController();
  final _bcc = TextEditingController();
  final _subject = TextEditingController();
  final _body = TextEditingController();

  ComposeDraft? _draft;
  final _opened = <String>{};
  AccountSummary? _sender;
  bool get _fr =>
      View.of(context).platformDispatcher.locale.languageCode == 'fr';
  String _text(String english, String french) => _fr ? french : english;

  Future<void> _chooseSender() async {
    if (_sending) return;
    final activeId = _sender?.id ?? _draft!.accountId;
    FocusScope.of(context).unfocus();
    try {
      final accounts = await listAccounts(dataDir: widget.dataDir);
      if (!mounted || _sending) return;
      var filter = '';
      final selected = await showModalBottomSheet<AccountSummary>(
        isScrollControlled: true,
        useSafeArea: true,
        context: context,
        builder: (context) => StatefulBuilder(
          builder: (context, update) {
            final visible = accounts
                .where(
                  (account) =>
                      account.canSend &&
                      (account.email.toLowerCase().contains(filter) ||
                          account.name.toLowerCase().contains(filter)),
                )
                .toList();
            return SafeArea(
              child: Padding(
                padding: EdgeInsets.only(
                  bottom: MediaQuery.viewInsetsOf(context).bottom,
                ),
                child: ListView(
                  shrinkWrap: true,
                  padding: const EdgeInsets.all(12),
                  children: [
                    ListTile(
                      title: Text(
                        _text('Send from', 'Envoyer depuis'),
                        style: Theme.of(context).textTheme.titleMedium,
                      ),
                    ),
                    TextField(
                      key: const Key('sender-filter'),
                      keyboardType: TextInputType.emailAddress,
                      autocorrect: false,
                      enableSuggestions: false,
                      onChanged: (value) =>
                          update(() => filter = value.trim().toLowerCase()),
                      decoration: InputDecoration(
                        hintText: _text(
                          'Name or email',
                          'Nom ou adresse e-mail',
                        ),
                        prefixIcon: const Icon(LucideIcons.search),
                        filled: true,
                        border: OutlineInputBorder(
                          borderRadius: BorderRadius.circular(16),
                          borderSide: BorderSide.none,
                        ),
                      ),
                    ),
                    if (visible.isEmpty)
                      ListTile(
                        title: Text(_text('No results', 'Aucun résultat')),
                      ),
                    for (final account in visible)
                      ListTile(
                        title: Text(account.email),
                        selected: account.id == activeId,
                        trailing: account.id == activeId
                            ? const Icon(LucideIcons.check)
                            : null,
                        onTap: () => Navigator.pop(context, account),
                      ),
                  ],
                ),
              ),
            );
          },
        ),
      );
      if (mounted && selected != null && !_sending) {
        setState(() => _sender = selected);
        _refreshSignature();
      }
    } catch (_) {
      if (!mounted) return;
      _tell(
        _text('Unable to load accounts.', 'Impossible de charger les comptes.'),
      );
    }
  }

  Future<void> _pick(TextEditingController field) async {
    if (_sending) return;
    FocusScope.of(context).unfocus();
    try {
      final selected = await pickRecipient(
        context,
        dataDir: widget.dataDir,
        french: _fr,
        accountId: _sender?.id ?? _draft!.accountId,
        email: _sender?.email ?? _draft!.fromEmail,
      );
      if (!mounted || selected == null || _sending) return;
      final email = selected.trim();
      if (!_address.hasMatch(email)) {
        _tell(_text('Invalid email address.', 'Adresse e-mail invalide.'));
        return;
      }
      final existing = _addresses(field.text);
      if (existing.any(
        (address) => address.toLowerCase() == email.toLowerCase(),
      )) {
        return;
      }
      final value = [...existing, email].join(', ');
      field.value = TextEditingValue(
        text: value,
        selection: TextSelection.collapsed(offset: value.length),
      );
    } catch (_) {
      if (!mounted) return;
      _tell(
        _text('Unable to open contacts.', 'Impossible d’ouvrir les contacts.'),
      );
    }
  }

  Widget _recipient(String label, String key, TextEditingController field) {
    final primary = field == _to;
    return _AddressSuggestions(
      controller: field,
      accountId: _sender?.id ?? _draft!.accountId,
      directory: widget.dataDir,
      otherFields: [_to, _cc, _bcc].where((item) => item != field),
      french: _fr,
      child: _Line(
        label: label,
        trailing: Row(
          mainAxisSize: MainAxisSize.min,
          children: [
            if (primary && !_showCopies)
              TextButton(
                key: const Key('show-copies'),
                onPressed: () => setState(() => _showCopies = true),
                child: Text(_text('Cc/Bcc', 'Cc/Cci')),
              ),
            IconButton(
              key: Key('$key-contacts'),
              tooltip: _text(
                'Add contact to $label',
                'Ajouter un contact dans $label',
              ),
              icon: const Icon(LucideIcons.circleUserRound, size: 23),
              color: Theme.of(context).colorScheme.primary,
              onPressed: _sending ? null : () => _pick(field),
            ),
          ],
        ),
        child: _RecipientLine(
          fieldKey: Key('$key-field'),
          french: _fr,
          controller: field,
          autofocus:
              primary &&
              (widget.mode == ComposeMode.new_ ||
                  widget.mode == ComposeMode.forward),
        ),
      ),
    );
  }

  String? _loadError;
  bool _showCopies = false;
  bool _sending = false;

  SignaturePreview? _signature;
  bool _signatureFailed = false;
  int _signatureRequest = 0;
  Timer? _signatureTimer;
  Timer? _signatureSync;
  (String, bool)? _lastRecipients;
  bool get _hasCopies =>
      _addresses(_cc.text).isNotEmpty || _addresses(_bcc.text).isNotEmpty;

  void _recipientChanged() {
    if ((_to.text, _hasCopies) == _lastRecipients) return;
    _lastRecipients = (_to.text, _hasCopies);
    _signatureTimer?.cancel();
    _signatureRequest++;
    _signatureTimer = Timer(
      const Duration(milliseconds: 180),
      () => _refreshSignature(background: true),
    );
  }

  Future<void> _refreshSignature({bool background = false}) async {
    final draft = _draft;
    if (draft == null || _sending) return;
    _signatureTimer?.cancel();
    final request = ++_signatureRequest;
    if (!background && (_signature != null || _signatureFailed)) {
      setState(() {
        _signature = null;
        _signatureFailed = false;
      });
    }
    try {
      final preview = await previewSignature(
        dataDir: widget.dataDir,
        mode: widget.mode,
        accountId: _sender?.id ?? draft.accountId,
        to: _addresses(_to.text),
        hasCopies: _hasCopies,
      );
      if (!mounted || request != _signatureRequest || _sending) return;
      if (_signature != preview || _signatureFailed) {
        setState(() {
          _signature = preview;
          _signatureFailed = false;
        });
      }
    } catch (_) {
      if (!mounted || request != _signatureRequest || _sending) return;
      setState(() {
        _signature = null;
        _signatureFailed = true;
      });
    }
  }

  @override
  void initState() {
    super.initState();
    _load();
  }

  @override
  void dispose() {
    _signatureTimer?.cancel();
    _signatureSync?.cancel();
    for (final controller in [_to, _cc, _bcc, _subject, _body]) {
      controller.dispose();
    }
    super.dispose();
  }

  Future<List<LocalAttachment>> _forwardFiles() async {
    if (widget.forwardAsAttachment) {
      final source = widget.replySource!;
      return [
        await originalMessageFile(
          dataDir: widget.dataDir,
          accountId: source.accountId,
          messageId: source.messageId,
        ),
      ];
    }
    if (widget.mode != ComposeMode.forward) return const [];
    final source = widget.replySource!;
    final files = <LocalAttachment>[];
    var remaining = 20 * 1024 * 1024;
    for (final file
        in widget.historyAttachments[source.messageId] ??
            const <AttachmentView>[]) {
      if (!mounted) break;
      final path = await fetchAttachment(
        accountId: source.accountId,
        messageId: source.messageId,
        attachmentId: file.id,
      );
      if (!RegExp(r'^attachment_fetch_tmp/[a-zA-Z0-9_-]+$').hasMatch(path)) {
        throw const FormatException('Invalid attachment path');
      }
      final original = File('${widget.dataDir}/$path');
      try {
        remaining -= await original.length();
        if (remaining < 0) {
          throw Exception(
            _text(
              'Attachments exceed 20 MB',
              'Les pièces jointes dépassent 20 Mo',
            ),
          );
        }
        files.add(
          LocalAttachment(
            filename: file.filename.trim().isEmpty
                ? 'attachment'
                : file.filename.replaceAll(RegExp(r'[/\\"\x00-\x1f\x7f]'), '_'),
            mime:
                RegExp(r'^[a-zA-Z0-9.+_-]+/[a-zA-Z0-9.+_-]+$')
                    .hasMatch(file.mimeType.split(';').first.trim())
                ? file.mimeType.split(';').first.trim()
                : 'application/octet-stream',
            bytes: await original.readAsBytes(),
          ),
        );
      } finally {
        await original.delete();
      }
    }
    return files;
  }

  Future<void> _load() async {
    try {
      final draft = await composeDraft(
        dataDir: widget.dataDir,
        mode: widget.mode,
        accountId: widget.accountId,
        replySource: widget.replySource,
      );
      final files = await _forwardFiles();
      if (!mounted) return;
      setState(() {
        _files.addAll(files);
        _draft = draft;
        _to.text = draft.to.join(', ');
        _cc.text = draft.cc.join(', ');
        final subject = widget.forwardAsAttachment
            ? widget.forwardSubject
            : draft.subject;
        _subject.text =
            widget.forwardAsAttachment || widget.mode == ComposeMode.forward
            ? '${_text("Fwd:", "TR :")} $subject'
            : subject;
        _showCopies = draft.cc.isNotEmpty;
      });
      _lastRecipients = (_to.text, _hasCopies);
      for (final field in [_to, _cc, _bcc]) {
        field.addListener(_recipientChanged);
      }
      unawaited(_refreshSignature());
      _signatureSync = Timer.periodic(const Duration(seconds: 20), (_) {
        if (ModalRoute.of(context)?.isCurrent == true &&
            !(_signatureTimer?.isActive ?? false)) {
          unawaited(_refreshSignature(background: true));
        }
      });
    } catch (error) {
      if (!mounted) return;
      setState(() => _loadError = '$error');
    }
  }

  static List<String> _addresses(String field) => field
      .split(RegExp(r'[,;\s]+'))
      .where((address) => address.isNotEmpty)
      .toList();

  static final _address = RegExp(r'^[^@\s]+@[^@\s]+\.[^@\s]+$');

  final _files = <LocalAttachment>[];
  bool _picking = false;

  Future<void> _attach(String source) async {
    if (_sending || _picking) return;
    if (source == 'hide') {
      FocusScope.of(context).unfocus();
      return;
    }
    setState(() => _picking = true);
    try {
      final remaining = _files.fold<int>(
        20 * 1024 * 1024,
        (budget, file) => budget - file.bytes.length,
      );
      final file = await const MethodChannel('courly/attachments')
          .invokeMapMethod<String, dynamic>(source, remaining);
      if (mounted && file != null) {
        setState(
          () => _files.add(
            LocalAttachment(
              filename: file['filename'] as String,
              mime: file['mime'] as String,
              bytes: file['bytes'] as Uint8List,
            ),
          ),
        );
      }
    } on PlatformException catch (error) {
      if (!mounted) return;
      _tell(
        error.code == 'size'
            ? _text(
                'Attachments cannot exceed 20 MB in total.',
                'Les pièces jointes sont limitées à 20 Mo au total.',
              )
            : _text(
                'Could not attach the file. Check access and try again.',
                'Ajout impossible. Vérifiez les autorisations et réessayez.',
              ),
      );
    } finally {
      if (mounted) setState(() => _picking = false);
    }
  }

  Widget _attachmentBar(BuildContext context) {
    final scheme = Theme.of(context).colorScheme;
    Widget action(String source, IconData icon, String label) => IconButton(
      key: Key('attach-$source'),
      tooltip: label,
      icon: Icon(icon, size: 22),
      onPressed: () => _attach(source),
    );
    return SafeArea(
      top: false,
      minimum: const EdgeInsets.fromLTRB(16, 4, 16, 8),
      child: Align(
        alignment: Alignment.centerLeft,
        heightFactor: 1,
        child: DecoratedBox(
          decoration: const BoxDecoration(
            borderRadius: BorderRadius.all(Radius.circular(28)),
            boxShadow: [
              BoxShadow(
                color: Color(0x190c2744),
                blurRadius: 16,
                offset: Offset(0, 4),
              ),
            ],
          ),
          child: ClipRRect(
            borderRadius: BorderRadius.circular(28),
            child: BackdropFilter(
              filter: ImageFilter.blur(sigmaX: 16, sigmaY: 16),
              child: Material(
                color: scheme.surface.withValues(alpha: .82),
                shape: StadiumBorder(
                  side: BorderSide(color: scheme.outlineVariant, width: .6),
                ),
                child: Padding(
                  padding: const EdgeInsets.symmetric(
                    horizontal: 6,
                    vertical: 2,
                  ),
                  child: Row(
                    mainAxisSize: MainAxisSize.min,
                    children: [
                      action(
                        'file',
                        LucideIcons.paperclip,
                        _text('Attach a file', 'Joindre un fichier'),
                      ),
                      action(
                        'photo',
                        LucideIcons.image,
                        _text('Photo library', 'Photothèque'),
                      ),
                      action(
                        'camera',
                        LucideIcons.camera,
                        _text('Take a photo', 'Prendre une photo'),
                      ),
                      PopupMenuButton<String>(
                        tooltip: _text('More options', 'Autres options'),
                        icon: const Icon(LucideIcons.ellipsis),
                        onSelected: _attach,
                        itemBuilder: (_) => [
                          PopupMenuItem(
                            value: 'scan',
                            child: Text(
                              _text('Scan a document', 'Numériser un document'),
                            ),
                          ),
                          PopupMenuItem(
                            value: 'hide',
                            child: Text(
                              _text('Hide keyboard', 'Masquer le clavier'),
                            ),
                          ),
                        ],
                      ),
                    ],
                  ),
                ),
              ),
            ),
          ),
        ),
      ),
    );
  }

  bool get _dirty =>
      _files.isNotEmpty ||
      _body.text.trim().isNotEmpty ||
      ((widget.mode == ComposeMode.new_ ||
              widget.mode == ComposeMode.forward) &&
          [
            _to,
            _cc,
            _bcc,
            _subject,
          ].any((field) => field.text.trim().isNotEmpty));

  Future<void> _send() async {
    final draft = _draft;
    if (draft == null || _sending || _picking) return;
    if (_signatureTimer?.isActive == true || _signature == null) {
      final previous = _signature?.revision ?? '';
      final request = _signatureRequest + 1;
      await _refreshSignature(background: true);
      if (!mounted ||
          _sending ||
          _picking ||
          _signature == null ||
          request != _signatureRequest) {
        return;
      }
      if (_signature!.revision != previous) {
        _tell(
          _text(
            'Check the signature, then tap Send again.',
            'Vérifiez la signature, puis touchez à nouveau Envoyer.',
          ),
        );
        return;
      }
    }
    final to = _addresses(_to.text);
    final cc = _addresses(_cc.text);
    final bcc = _addresses(_bcc.text);
    final all = [...to, ...cc, ...bcc];
    if (all.isEmpty) {
      _tell(
        _text(
          'Add at least one recipient.',
          'Ajoutez au moins un destinataire.',
        ),
      );
      return;
    }
    final invalid = all.where((address) => !_address.hasMatch(address));
    if (invalid.isNotEmpty) {
      _tell(
        _text(
          'Invalid address: ${invalid.first}',
          'Adresse invalide : ${invalid.first}',
        ),
      );
      return;
    }
    setState(() => _sending = true);
    try {
      await sendMail(
        dataDir: widget.dataDir,
        mail: OutgoingMail(
          mode: widget.mode,
          accountId: _sender?.id ?? draft.accountId,
          to: to,
          cc: cc,
          bcc: bcc,
          subject: _subject.text,
          bodyText: _body.text,
          files: _files.toList(),
          signatureRevision: _signature!.revision,
          replySource: widget.replySource,
        ),
      );
      if (!mounted) return;
      Navigator.of(context).pop(true);
    } catch (error) {
      if (!mounted) return;
      setState(() => _sending = false);
      if (error.toString().contains('signature_changed')) {
        await _refreshSignature();
        if (mounted) {
          _tell(
            _text(
              'Signature changed. Review it before sending again.',
              'La signature a changé. Vérifiez-la avant l’envoi.',
            ),
          );
        }
        return;
      }
      _tell(_text('Unable to send message.', 'Le message n\'a pas pu partir.'));
    }
  }

  void _tell(String text) {
    ScaffoldMessenger.of(context).showSnackBar(SnackBar(content: Text(text)));
  }

  Future<void> _close() async {
    if (!_dirty) {
      Navigator.of(context).pop(false);
      return;
    }
    final discard = await showDialog<bool>(
      context: context,
      builder: (context) => AlertDialog(
        title: Text(_text('Discard this message?', 'Abandonner ce message ?')),
        content: Text(
          _text('Your changes will be lost.', 'Le texte écrit sera perdu.'),
        ),
        actions: [
          TextButton(
            onPressed: () => Navigator.of(context).pop(false),
            child: Text(_text('Keep writing', 'Continuer')),
          ),
          TextButton(
            key: const Key('discard-mail'),
            onPressed: () => Navigator.of(context).pop(true),
            child: Text(_text('Discard', 'Abandonner')),
          ),
        ],
      ),
    );
    if (discard == true && mounted) Navigator.of(context).pop(false);
  }

  String get _title => switch (widget.mode) {
    ComposeMode.new_ => _text('New message', 'Nouveau message'),
    ComposeMode.forward => _text('Forward', 'Transférer'),
    ComposeMode.reply => _text('Reply', 'Répondre'),
    ComposeMode.replyAll => _text('Reply all', 'Répondre à tous'),
  };

  @override
  Widget build(BuildContext context) {
    return PopScope(
      canPop: false,
      onPopInvokedWithResult: (didPop, _) {
        if (!didPop) _close();
      },
      child: GlassPage(
        title: _title,
        leading: GlassIconButton(
          key: const Key('close-compose'),
          symbol: 'xmark',
          icon: LucideIcons.x,
          label: _text('Close', 'Fermer'),
          onPressed: _close,
        ),
        actions: [
          AdaptiveAppBarAction(
            iosSymbol: 'arrow.up',
            icon: LucideIcons.send,
            label: _text('Send', 'Envoyer'),
            prominent: true,
            tintColor: Theme.of(context).colorScheme.primary,
            onPressed: _send,
          ),
        ],
        // Built inside the page, where the padding includes the glass bar.
        body: Builder(
          builder: (context) => Column(
            children: [
              if (_sending)
                Padding(
                  padding: EdgeInsets.only(
                    top: MediaQuery.paddingOf(context).top,
                  ),
                  child: const LinearProgressIndicator(minHeight: 2),
                ),
              Expanded(
                child: MediaQuery.removePadding(
                  context: context,
                  removeTop: _sending,
                  child: _bodyView(context),
                ),
              ),
              if (_picking) const LinearProgressIndicator(),
              if (!_sending &&
                  !_picking &&
                  _draft != null &&
                  defaultTargetPlatform == TargetPlatform.iOS)
                _attachmentBar(context),
            ],
          ),
        ),
      ),
    );
  }

  Widget _bodyView(BuildContext context) {
    final error = _loadError;
    if (error != null) {
      return Center(
        child: Padding(
          padding: const EdgeInsets.all(24),
          child: Text(
            _text(
              'Unable to prepare message.',
              'Le message n\'a pas pu être préparé.',
            ),
            textAlign: TextAlign.center,
          ),
        ),
      );
    }
    final draft = _draft;
    if (draft == null) {
      return const Center(child: CircularProgressIndicator());
    }
    final theme = Theme.of(context);
    return ListView(
      children: [
        _Line(
          label: _text('From', 'De'),
          child: InkWell(
            key: const Key('change-sender'),
            onTap: _sending ? null : _chooseSender,
            child: ConstrainedBox(
              constraints: const BoxConstraints(minHeight: 48),
              child: Row(
                children: [
                  Expanded(
                    child: Text(
                      _sender?.email ?? draft.fromEmail,
                      maxLines: 1,
                      overflow: TextOverflow.ellipsis,
                      style: theme.textTheme.bodyLarge,
                    ),
                  ),
                  Padding(
                    padding: const EdgeInsets.symmetric(horizontal: 14),
                    child: Icon(
                      LucideIcons.chevronDown,
                      size: 18,
                      color: theme.colorScheme.primary,
                    ),
                  ),
                ],
              ),
            ),
          ),
        ),
        _recipient(_text('To', 'À'), 'to', _to),
        if (_showCopies) ...[
          _recipient('Cc', 'cc', _cc),
          _recipient(_text('Bcc', 'Cci'), 'bcc', _bcc),
        ],
        _Line(
          label: _text('Subject', 'Objet'),
          child: TextField(
            key: const Key('subject-field'),
            controller: _subject,
            textCapitalization: TextCapitalization.sentences,
            minLines: 1,
            maxLines: 2,
            decoration: _bareField,
          ),
        ),
        const Padding(
          padding: EdgeInsets.fromLTRB(18, 12, 18, 0),
          child: Divider(height: 1, thickness: .5),
        ),
        if (_files.isNotEmpty)
          Padding(
            padding: const EdgeInsets.symmetric(horizontal: 18),
            child: Wrap(
              spacing: 6,
              children: [
                for (final file in _files)
                  InputChip(
                    label: Text(file.filename, overflow: TextOverflow.ellipsis),
                    onDeleted: _sending
                        ? null
                        : () => setState(() => _files.remove(file)),
                  ),
              ],
            ),
          ),
        if (widget.mode == ComposeMode.forward) ...[
          ..._editor(),
          Padding(
            padding: const EdgeInsets.all(16),
            child: Text(
              _text(
                'Forwarded content, including quoted messages',
                'Contenu transféré, y compris les messages cités',
              ),
              style: Theme.of(context).textTheme.labelMedium,
            ),
          ),
          _HtmlPreview(html: draft.quotePreviewHtml),
        ] else if (widget.history.isNotEmpty) ...[
          const SizedBox(height: 12),
          MessageCardFrame(
            open: true,
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: _editor(),
            ),
          ),
          for (final message in widget.history.reversed)
            MessageCard(
              accountId: widget.replySource!.accountId,
              key: ValueKey(message.id),
              message: message,
              attachments: widget.historyAttachments[message.id] ?? const [],
              terms: const [],
              showChevron: true,
              open: _opened.contains(message.id),
              onToggle: () => setState(() {
                if (!_opened.remove(message.id)) _opened.add(message.id);
              }),
            ),
        ] else
          ..._editor(),
      ],
    );
  }

  bool get _hasSignature => _signature?.html.isNotEmpty ?? false;

  List<Widget> _editor() => [
    Padding(
      // Keep visual breathing room out of the transmitted message.
      padding: EdgeInsets.fromLTRB(20, 14, 20, _hasSignature ? 32 : 16),
      child: TextField(
        key: const Key('body-field'),
        controller: _body,
        autofocus:
            widget.mode != ComposeMode.new_ &&
            widget.mode != ComposeMode.forward,
        minLines: _hasSignature ? 5 : 2,
        maxLines: null,
        keyboardType: TextInputType.multiline,
        textCapitalization: TextCapitalization.sentences,
        decoration: _bareField.copyWith(
          hintText: _text('Your message', 'Votre message'),
        ),
      ),
    ),
    if (_signatureFailed)
      TextButton.icon(
        onPressed: _refreshSignature,
        icon: const Icon(LucideIcons.refreshCw, size: 16),
        label: Text(
          _text(
            'Could not load signature. Retry',
            'Signature indisponible. Réessayer',
          ),
        ),
      ),
    if (_signature case final preview? when preview.html.isNotEmpty)
      _HtmlPreview(key: ValueKey(preview.revision), html: preview.html),
  ];
}

class _Line extends StatelessWidget {
  const _Line({required this.label, required this.child, this.trailing});

  final String label;
  final Widget child;
  final Widget? trailing;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    return Padding(
      padding: const EdgeInsets.fromLTRB(18, 8, 18, 0),
      child: MailField(
        child: Padding(
          padding: const EdgeInsets.only(left: 16, right: 4),
          child: Row(
            children: [
              SizedBox(
                width: trailing == null ? 58 : 30,
                child: Text(
                  label,
                  style: theme.textTheme.bodyMedium?.copyWith(
                    color: theme.colorScheme.onSurfaceVariant,
                  ),
                ),
              ),
              Expanded(child: child),
              ?trailing,
            ],
          ),
        ),
      ),
    );
  }
}

class _RecipientLine extends StatefulWidget {
  const _RecipientLine({
    required this.fieldKey,
    required this.controller,
    required this.autofocus,
    required this.french,
  });
  final Key fieldKey;
  final TextEditingController controller;
  final bool autofocus;
  final bool french;

  @override
  State<_RecipientLine> createState() => _RecipientLineState();
}

class _RecipientLineState extends State<_RecipientLine> {
  final _focus = FocusNode();
  final _scroll = ScrollController();

  @override
  void dispose() {
    _scroll.dispose();
    _focus.dispose();
    super.dispose();
  }

  void _edit({int? index}) {
    final field = widget.controller;
    final tokens = RegExp(r'[^,;\s]+').allMatches(field.text).toList();
    if (index != null) {
      final match = tokens[index];
      field.selection = TextSelection(
        baseOffset: match.start,
        extentOffset: match.end,
      );
    } else {
      final value =
          '${_ComposeScreenState._addresses(field.text).join(', ')}, ';
      field.value = TextEditingValue(
        text: value,
        selection: TextSelection.collapsed(offset: value.length),
      );
    }
    setState(() => _editing = true);
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (mounted) _focus.requestFocus();
    });
  }

  bool _editing = false;
  Future<void> _showAddress(int index, String address) async {
    final original = widget.controller.text;
    final action = await showDialog<String>(
      context: context,
      builder: (context) => AlertDialog(
        content: SelectableText(address),
        actions: [
          TextButton(
            onPressed: () => Navigator.pop(context, 'edit'),
            child: Text(widget.french ? 'Modifier' : 'Edit'),
          ),
          TextButton(
            onPressed: () => Navigator.pop(context, 'remove'),
            child: Text(widget.french ? 'Retirer' : 'Remove'),
          ),
          TextButton(
            onPressed: () => Navigator.pop(context),
            child: Text(widget.french ? 'Fermer' : 'Close'),
          ),
        ],
      ),
    );
    if (!mounted || original != widget.controller.text) return;
    if (action == 'edit') _edit(index: index);
    if (action == 'remove') {
      final remaining = _ComposeScreenState._addresses(original)
        ..removeAt(index);
      widget.controller.text = remaining.join(', ');
    }
  }

  @override
  Widget build(BuildContext context) {
    return Focus(
      canRequestFocus: false,
      onFocusChange: (focused) {
        if (mounted && _editing != focused) setState(() => _editing = focused);
      },
      child: ValueListenableBuilder<TextEditingValue>(
        valueListenable: widget.controller,
        builder: (context, value, _) {
          final addresses = _ComposeScreenState._addresses(value.text);
          if (_editing ||
              addresses.isEmpty ||
              !addresses.every(_ComposeScreenState._address.hasMatch)) {
            return TextField(
              key: widget.fieldKey,
              controller: widget.controller,
              focusNode: _focus,
              keyboardType: TextInputType.emailAddress,
              autocorrect: false,
              autofocus: widget.autofocus,
              maxLines: 1,
              decoration: _bareField,
            );
          }
          final scheme = Theme.of(context).colorScheme;
          return LayoutBuilder(
            builder: (context, constraints) {
              return ScrollConfiguration(
                behavior: ScrollConfiguration.of(context)
                    .copyWith(scrollbars: false),
                child: SingleChildScrollView(
                  controller: _scroll,
                  scrollDirection: Axis.horizontal,
                  child: Row(
                    children: [
                      for (final (index, address) in addresses.indexed)
                        Semantics(
                          button: true,
                          label: address,
                          excludeSemantics: true,
                          onTap: () => _showAddress(index, address),
                          child: InkWell(
                            key: ValueKey(
                              '${widget.fieldKey}-recipient-$index',
                            ),
                            onTap: () => _showAddress(index, address),
                            child: Container(
                              height: 44,
                              alignment: Alignment.center,
                              padding: const EdgeInsets.only(right: 4),
                              child: Container(
                                constraints: BoxConstraints(
                                  maxWidth: (constraints.maxWidth - 38).clamp(
                                    72.0,
                                    170.0,
                                  ),
                                ),
                                padding: const EdgeInsets.symmetric(
                                  horizontal: 9,
                                  vertical: 5,
                                ),
                                decoration: BoxDecoration(
                                  color: scheme.primary.withValues(alpha: .09),
                                  borderRadius: BorderRadius.circular(14),
                                ),
                                child: Text(
                                  address,
                                  maxLines: 1,
                                  softWrap: false,
                                  overflow: TextOverflow.ellipsis,
                                  style: TextStyle(
                                    fontSize: 13,
                                    color: scheme.primary,
                                  ),
                                ),
                              ),
                            ),
                          ),
                        ),
                      IconButton(
                        icon: const Icon(LucideIcons.plus, size: 17),
                        tooltip: widget.french
                            ? 'Ajouter une adresse'
                            : 'Add address',
                        onPressed: () => _edit(),
                        constraints: const BoxConstraints(
                          minHeight: 44,
                          minWidth: 34,
                        ),
                        padding: EdgeInsets.zero,
                      ),
                    ],
                  ),
                ),
              );
            },
          );
        },
      ),
    );
  }
}

/// Read-only signature, separate from the editable body.
class _HtmlPreview extends StatefulWidget {
  const _HtmlPreview({super.key, required this.html});

  final String html;

  @override
  State<_HtmlPreview> createState() => _HtmlPreviewState();
}

class _HtmlPreviewState extends State<_HtmlPreview> {
  late final WebViewController _controller;
  double _height = 120;

  @override
  void initState() {
    super.initState();
    _controller = WebViewController()
      ..setJavaScriptMode(JavaScriptMode.disabled)
      ..setBackgroundColor(Colors.white)
      ..setNavigationDelegate(
        NavigationDelegate(
          onNavigationRequest: (request) => request.url.startsWith('about:')
              ? NavigationDecision.navigate
              : NavigationDecision.prevent,
          onPageFinished: (_) => _measure(),
        ),
      )
      ..loadHtmlString(widget.html);
  }

  Future<void> _measure() async {
    final result = await _controller.runJavaScriptReturningResult('''
        (() => {
          const body = document.body;
          body.style.zoom = '';
          const width = document.documentElement.scrollWidth;
          if (width > window.innerWidth + 1) body.style.zoom = window.innerWidth / width;
          return Math.ceil(body.getBoundingClientRect().height);
        })()
      ''');
    final height = result is num
        ? result.toDouble()
        : double.tryParse('$result');
    if (height == null || !mounted) return;
    setState(() => _height = height);
  }

  @override
  Widget build(BuildContext context) {
    return SizedBox(
      height: _height,
      child: WebViewWidget(controller: _controller),
    );
  }
}

/// The row provides the rounded background for the entire field.
const _bareField = InputDecoration(
  isCollapsed: true,
  filled: false,
  border: InputBorder.none,
  enabledBorder: InputBorder.none,
  focusedBorder: InputBorder.none,
  disabledBorder: InputBorder.none,
);

class _AddressSuggestions extends StatefulWidget {
  const _AddressSuggestions({
    required this.controller,
    required this.directory,
    required this.accountId,
    required this.otherFields,
    required this.french,
    required this.child,
  });
  final TextEditingController controller;
  final Iterable<TextEditingController> otherFields;
  final String directory;
  final String accountId;
  final bool french;
  final Widget child;

  @override
  State<_AddressSuggestions> createState() => _AddressSuggestionsState();
}

class _AddressSuggestionsState extends State<_AddressSuggestions> {
  Timer? _timer;
  bool _focused = false;
  late String _previousText;
  static const _channel = MethodChannel('courly/contacts');
  bool _failed = false;
  bool _needsApple = false;
  bool _needsMicrosoft = false;
  bool _authorizing = false;
  int _revision = 0;
  List<MailboxContact> _options = const [];

  @override
  void initState() {
    super.initState();
    _previousText = widget.controller.text;
    widget.controller.addListener(_changed);
  }

  @override
  void dispose() {
    _timer?.cancel();
    widget.controller.removeListener(_changed);
    super.dispose();
  }

  @override
  void didUpdateWidget(_AddressSuggestions oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (widget.accountId != oldWidget.accountId) _changed();
  }

  // Only replace the address under the caret. Preserve later recipients.
  TextRange? get _token {
    final value = widget.controller.value;
    if (!value.selection.isValid ||
        !value.selection.isCollapsed ||
        !value.composing.isCollapsed) {
      return null;
    }
    final caret = value.selection.extentOffset;
    for (final match in RegExp(r'[^,;\s]+').allMatches(value.text)) {
      if (match.start < caret && caret <= match.end) {
        return TextRange(start: match.start, end: match.end);
      }
    }
    return null;
  }

  void _changed() {
    final edited = _previousText != widget.controller.text;
    _previousText = widget.controller.text;
    _timer?.cancel();
    final revision = ++_revision;
    if (_options.isNotEmpty || _failed || _needsApple || _needsMicrosoft) {
      setState(() {
        _options = const [];
        _failed = false;
        _needsApple = false;
        _needsMicrosoft = false;
      });
    }
    final range = _token;
    if (!_focused || range == null) return;
    final text = widget.controller.text;
    final query = range.textInside(text);
    // Restoring focus after switching senders must not reopen an existing address.
    if (!edited && _ComposeScreenState._address.hasMatch(query)) return;
    final used =
        [
              range.textBefore(text),
              range.textAfter(text),
              for (final field in widget.otherFields) field.text,
            ]
            .expand(_ComposeScreenState._addresses)
            .map((item) => item.toLowerCase())
            .toSet();
    _timer = Timer(const Duration(milliseconds: 125), () {
      // Show local matches immediately, even when Microsoft is offline.
      final prefix = query.toLowerCase();
      final batches = <List<MailboxContact>>[];
      Future<void> include(
        Future<List<MailboxContact>> source, {
        bool apple = false,
      }) async {
        try {
          final contacts = await source;
          if (!mounted || revision != _revision) return;
          final batch = <MailboxContact>[];
          for (final item in contacts) {
            if (batch.length == 50) break;
            final email = item.email.toLowerCase();
            if (email == prefix ||
                used.contains(email) ||
                !_ComposeScreenState._address.hasMatch(email) ||
                email.contains(RegExp(r'[,;<>]'))) {
              continue;
            }
            final name = item.name.toLowerCase();
            if (!apple &&
                !email.startsWith(prefix) &&
                !name
                    .split(RegExp(r'[\s-]+'))
                    .any((word) => word.startsWith(prefix))) {
              continue;
            }
            batch.add(item);
          }
          setState(() {
            batches.add(batch);
            final matches = <String, MailboxContact>{};
            // Reserve room for each source even with a long local history.
            for (var index = 0; index < 50 && matches.length < 5; index++) {
              for (final rows in batches) {
                if (index >= rows.length) continue;
                final item = rows[index];
                matches.putIfAbsent(item.email.toLowerCase(), () => item);
              }
            }
            _options = matches.values.take(5).toList();
          });
        } catch (error) {
          if (!mounted || revision != _revision) return;
          if (error.toString().contains('contacts_unsupported')) return;
          setState(() {
            if (error is PlatformException && error.code == 'needs_access') {
              _needsApple = true;
            } else if (error.toString().contains(
              'contacts_reconnect_required',
            )) {
              _needsMicrosoft = true;
            } else {
              _failed = true;
            }
          });
        }
      }

      unawaited(
        include(
          recipientSuggestions(
            accountId: widget.accountId,
            dataDir: widget.directory,
            query: query,
          ),
        ),
      );
      if (mailPreferences.appleContacts &&
          defaultTargetPlatform == TargetPlatform.iOS) {
        unawaited(include(_appleMatches(query), apple: true));
      }
      if (mailPreferences.microsoftContacts) {
        unawaited(
          include(
            mailboxContacts(
              dataDir: widget.directory,
              accountId: widget.accountId,
              query: query,
            ),
          ),
        );
      }
    });
  }

  Future<List<MailboxContact>> _appleMatches(String query) async {
    final rows = await _channel.invokeListMethod<Map<Object?, Object?>>(
      'suggestEmails',
      query,
    );
    return [
      for (final row in rows ?? const <Map<Object?, Object?>>[])
        MailboxContact(
          name: row['name'] as String,
          email: row['email'] as String,
        ),
    ];
  }

  Future<void> _authorize({required bool apple}) async {
    if (_authorizing) return;
    final account = widget.accountId;
    setState(() => _authorizing = true);
    try {
      if (apple) {
        await _channel.invokeMethod<bool>('requestContactAccess');
      } else {
        await authorizeMicrosoftContacts(widget.directory, account);
      }
      if (mounted && widget.accountId == account) _changed();
    } catch (error) {
      if (mounted &&
          !(error is PlatformException && error.code == 'CANCELED')) {
        setState(() => _failed = true);
      }
    } finally {
      if (mounted) setState(() => _authorizing = false);
    }
  }

  void _select(MailboxContact contact) {
    final range = _token;
    if (range == null) return;
    final text = widget.controller.text;
    final replacement = range.end == text.length
        ? '${contact.email}, '
        : contact.email;
    widget.controller.value = TextEditingValue(
      text: text.replaceRange(range.start, range.end, replacement),
      selection: TextSelection.collapsed(
        offset: range.start + replacement.length,
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    return TextFieldTapRegion(
      child: Focus(
        canRequestFocus: false,
        onFocusChange: (focused) {
          _focused = focused;
          _changed();
        },
        child: Column(
          children: [
            widget.child,
            if (_options.isNotEmpty)
              Semantics(
                liveRegion: true,
                label: 'Suggestions, ${_options.length}',
                child: const SizedBox.shrink(),
              ),
            for (final item in _options)
              ListTile(
                key: ValueKey(item.email.toLowerCase()),
                contentPadding: const EdgeInsets.symmetric(horizontal: 24),
                dense: true,
                title: Text(
                  item.name.isEmpty ? item.email : item.name,
                  maxLines: 1,
                  overflow: TextOverflow.ellipsis,
                ),
                subtitle: item.name.isEmpty ? null : Text(item.email),
                onTap: () => _select(item),
              ),
            if (_needsApple)
              TextButton(
                onPressed: _authorizing ? null : () => _authorize(apple: true),
                child: Text(
                  widget.french
                      ? 'Inclure les contacts Apple'
                      : 'Include Apple contacts',
                ),
              ),
            if (_needsMicrosoft)
              TextButton(
                onPressed: _authorizing ? null : () => _authorize(apple: false),
                child: Text(
                  widget.french
                      ? 'Inclure les contacts Microsoft'
                      : 'Include Microsoft contacts',
                ),
              ),
            if (_failed)
              Semantics(
                liveRegion: true,
                child: Text(
                  widget.french
                      ? 'Certaines suggestions sont indisponibles.'
                      : 'Some suggestions are unavailable.',
                ),
              ),
          ],
        ),
      ),
    );
  }
}
