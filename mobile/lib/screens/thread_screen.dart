import 'package:courly_mobile/screens/compose_screen.dart';
import 'package:courly_mobile/src/rust/api/actions.dart';
import 'package:courly_mobile/src/rust/api/compose.dart';
import 'package:courly_mobile/src/rust/api/thread.dart';
import 'package:courly_mobile/translator.dart';
import 'package:courly_mobile/widgets/glass.dart';
import 'package:courly_mobile/widgets/search_highlight.dart';
import 'package:courly_mobile/widgets/sender_avatar.dart';
import 'package:lucide_icons_flutter/lucide_icons.dart';
import 'package:material_ui/material_ui.dart';
import 'package:url_launcher/url_launcher.dart';
import 'package:webview_flutter/webview_flutter.dart';

/// What became of a conversation the reader left from its screen.
enum ThreadOutcome { archived, deleted }

/// One conversation, opened from the inbox: its messages newest first, the
/// latest one open and the earlier ones folded to a line, as in Outlook.
/// Archiving or deleting it pops the screen with the [ThreadOutcome].
class ThreadScreen extends StatefulWidget {
  const ThreadScreen({
    super.key,
    required this.dataDir,
    required this.accountId,
    required this.threadId,
    this.matchedMessageId,
    this.searchTerms = const [],
    required this.markRead,
    required this.canFile,
  });

  final String dataDir;
  final String accountId;
  final String threadId;
  final String? matchedMessageId;
  final List<String> searchTerms;

  /// Whether opening the conversation should mark it read.
  final bool markRead;

  /// Whether the conversation can be archived or deleted from here.
  final bool canFile;

  @override
  State<ThreadScreen> createState() => _ThreadScreenState();
}

class _ThreadScreenState extends State<ThreadScreen> {
  ThreadView? _thread;
  String? _loadError;
  bool _loadRemoteImages = false;

  /// Messages the reader unfolded, on top of the latest one.
  final Set<String> _opened = {};

  @override
  void initState() {
    super.initState();
    _load();
    if (widget.markRead) _markRead();
  }

  Future<void> _load() async {
    try {
      final thread = await threadDetail(
        dataDir: widget.dataDir,
        accountId: widget.accountId,
        threadId: widget.threadId,
        loadRemoteImages: _loadRemoteImages,
      );
      if (!mounted) return;
      setState(() {
        _thread = thread;
        _loadError = null;
      });
    } catch (error) {
      if (!mounted) return;
      setState(() => _loadError = '$error');
    }
  }

  Future<void> _markRead() async {
    try {
      await markThreadRead(
        accountId: widget.accountId,
        threadId: widget.threadId,
      );
    } catch (error) {
      if (!mounted) return;
      ScaffoldMessenger.of(context).showSnackBar(
        SnackBar(content: Text('Le mail n\'a pas pu être marqué lu : $error')),
      );
    }
  }

  Future<void> _act(ThreadOutcome outcome) async {
    try {
      final run = outcome == ThreadOutcome.archived
          ? archiveThread
          : trashThread;
      await run(accountId: widget.accountId, threadId: widget.threadId);
      if (!mounted) return;
      Navigator.of(context).pop(outcome);
    } catch (error) {
      if (!mounted) return;
      ScaffoldMessenger.of(context)
          .showSnackBar(SnackBar(content: Text('L\'action a échoué : $error')));
    }
  }

  Future<void> _reply(ComposeMode mode) async {
    final thread = _thread;
    if (thread == null || thread.messages.isEmpty) return;
    final target = widget.matchedMessageId == null
        ? thread.messages.last
        : thread.messages
              .where((item) => item.id == widget.matchedMessageId)
              .firstOrNull;
    if (target == null) return;
    final sent = await Navigator.of(context).push<bool>(
      MaterialPageRoute(
        fullscreenDialog: true,
        builder: (_) => ComposeScreen(
          dataDir: widget.dataDir,
          mode: mode,
          accountId: widget.accountId,
          replySource: ReplySource(
            accountId: widget.accountId,
            threadId: widget.threadId,
            messageId: target.id,
            utcOffsetMinutes: DateTime.fromMillisecondsSinceEpoch(
              target.dateMs.toInt(),
            ).timeZoneOffset.inMinutes,
          ),
        ),
      ),
    );
    if (sent == true && mounted) {
      ScaffoldMessenger.of(context)
          .showSnackBar(const SnackBar(content: Text('Message envoyé')));
    }
  }

  void _showRemoteImages() {
    setState(() => _loadRemoteImages = true);
    _load();
  }

  @override
  Widget build(BuildContext context) {
    final thread = _thread;
    return GlassPage(
      leading: GlassIconButton(
        key: const Key('back'),
        symbol: 'chevron.left',
        icon: LucideIcons.chevronLeft,
        label: 'Retour',
        onPressed: () => Navigator.of(context).maybePop(),
      ),
      actions: [
        if (widget.canFile) ...[
          AdaptiveAppBarAction(
            iosSymbol: 'archivebox',
            icon: LucideIcons.archive,
            label: 'Archiver',
            onPressed: () => _act(ThreadOutcome.archived),
          ),
          AdaptiveAppBarAction(
            iosSymbol: 'trash',
            icon: LucideIcons.trash2,
            label: 'Supprimer',
            onPressed: () => _act(ThreadOutcome.deleted),
          ),
        ],
      ],
      // Built inside the page, where the padding includes the glass bar.
      body: Builder(builder: (context) => _body(context, thread)),
      bottom:
          thread == null ||
              thread.messages.isEmpty ||
              (widget.matchedMessageId != null &&
                  !thread.messages.any(
                    (item) => item.id == widget.matchedMessageId,
                  ))
          ? null
          : Row(
              children: [
                Expanded(
                  child: GlassLabelButton(
                    key: const Key('reply'),
                    label: 'Répondre',
                    icon: LucideIcons.reply,
                    onPressed: () => _reply(ComposeMode.reply),
                  ),
                ),
                const SizedBox(width: 12),
                Expanded(
                  child: GlassLabelButton(
                    key: const Key('reply-all'),
                    label: 'Répondre à tous',
                    icon: LucideIcons.replyAll,
                    onPressed: () => _reply(ComposeMode.replyAll),
                  ),
                ),
              ],
            ),
    );
  }

  Widget _body(BuildContext context, ThreadView? thread) {
    final error = _loadError;
    if (error != null) {
      return Center(
        child: Padding(
          padding: const EdgeInsets.all(24),
          child: Text(
            'La conversation n\'a pas pu être ouverte : $error',
            textAlign: TextAlign.center,
          ),
        ),
      );
    }
    if (thread == null) {
      return const Center(child: CircularProgressIndicator());
    }
    final theme = Theme.of(context);
    final targetId = widget.matchedMessageId ?? thread.messages.lastOrNull?.id;
    return ListView(
      key: const Key('thread-view'),
      // Starts below the glass bar and ends above the reply buttons.
      padding: EdgeInsets.only(
        top: MediaQuery.paddingOf(context).top,
        bottom: MediaQuery.paddingOf(context).bottom + 88,
      ),
      children: [
        Padding(
          padding: const EdgeInsets.fromLTRB(16, 4, 16, 12),
          child: SearchHighlight(
            thread.subject.isEmpty ? '(sans objet)' : thread.subject,
            terms: widget.searchTerms,
            style: theme.textTheme.titleLarge,
          ),
        ),
        if (thread.remoteImagesBlocked)
          _RemoteImagesNotice(onShow: _showRemoteImages),
        for (final message in thread.messages.reversed)
          _MessageCard(
            key: ValueKey('${message.id}-$_loadRemoteImages'),
            message: message,
            terms: widget.searchTerms,
            open: message.id == targetId || _opened.contains(message.id),
            onToggle: message.id == targetId
                ? null
                : () => setState(() {
                    if (!_opened.remove(message.id)) _opened.add(message.id);
                  }),
          ),
        if (thread.attachments.isNotEmpty)
          _Attachments(attachments: thread.attachments),
      ],
    );
  }
}

class _RemoteImagesNotice extends StatelessWidget {
  const _RemoteImagesNotice({required this.onShow});

  final VoidCallback onShow;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    return Container(
      margin: const EdgeInsets.fromLTRB(16, 0, 16, 12),
      padding: const EdgeInsets.fromLTRB(12, 4, 4, 4),
      decoration: BoxDecoration(
        color: theme.colorScheme.surfaceContainerHighest,
        borderRadius: BorderRadius.circular(8),
      ),
      child: Row(
        children: [
          const Icon(LucideIcons.imageOff, size: 20),
          const SizedBox(width: 8),
          const Expanded(
            child: Text(
              'Images distantes bloquées pour protéger votre vie privée.',
            ),
          ),
          TextButton(
            key: const Key('show-remote-images'),
            onPressed: onShow,
            child: const Text('Afficher'),
          ),
        ],
      ),
    );
  }
}

class _MessageCard extends StatefulWidget {
  const _MessageCard({
    super.key,
    required this.message,
    required this.terms,
    required this.open,
    required this.onToggle,
  });

  final MessageView message;
  final List<String> terms;
  final bool open;
  final VoidCallback? onToggle;

  @override
  State<_MessageCard> createState() => _MessageCardState();
}

class _MessageCardState extends State<_MessageCard> {
  static const _translator = Translator();

  /// The language the message is written in, once asked for. Null until
  /// then, and for the reader's own messages, which are never asked about.
  MailLanguage? _language;
  bool _languageAsked = false;

  /// The translated document, kept so going back and forth costs nothing.
  String? _translated;
  bool _showTranslated = false;
  bool _translating = false;

  MessageView get message => widget.message;
  bool get open => widget.open;
  VoidCallback? get onToggle => widget.onToggle;

  @override
  void initState() {
    super.initState();
    _askLanguage();
  }

  @override
  void didUpdateWidget(_MessageCard oldWidget) {
    super.didUpdateWidget(oldWidget);
    _askLanguage();
  }

  /// Ask which language the message is in the first time it is unfolded.
  Future<void> _askLanguage() async {
    if (!open || _languageAsked || message.isOwnMessage) return;
    _languageAsked = true;
    final language = await _translator.detect(message.html);
    if (!mounted) return;
    setState(() => _language = language);
  }

  Future<void> _translate(String source) async {
    if (_translated != null) {
      setState(() => _showTranslated = true);
      return;
    }
    setState(() => _translating = true);
    try {
      final translated = await _translator.translate(message.html, source);
      if (!mounted) return;
      setState(() {
        _translated = translated;
        _showTranslated = true;
        _translating = false;
      });
    } on TranslationFailure {
      if (!mounted) return;
      setState(() => _translating = false);
      _say('La traduction n\'a pas abouti. Touchez le bouton pour réessayer.');
    }
  }

  void _say(String text) {
    ScaffoldMessenger.of(context)
      ..hideCurrentSnackBar()
      ..showSnackBar(SnackBar(content: Text(text)));
  }

  /// The translate button in the header of a message written in another
  /// language. It sits with the sender, so nothing is added above the
  /// message, where the notices that must not be missed go.
  Widget? _translateButton(ThemeData theme) {
    final language = _language;
    switch (language) {
      case null || NoTranslation():
        return null;
      case LanguageToDownload(:final name):
        return IconButton(
          key: const Key('translate'),
          icon: const Icon(LucideIcons.languages, size: 20),
          tooltip: 'Traduire ce message',
          onPressed: () => _say(
            'Ce message est en $name. Pour le traduire, téléchargez cette '
            'langue dans Réglages, Apps, Traduire.',
          ),
        );
      case TranslatableLanguage(:final code, :final name):
        if (_translating) {
          return const SizedBox.square(
            dimension: 48,
            child: Center(
              child: SizedBox.square(
                dimension: 18,
                child: CircularProgressIndicator(strokeWidth: 2),
              ),
            ),
          );
        }
        if (_showTranslated) {
          return IconButton(
            key: const Key('show-original'),
            icon: const Icon(LucideIcons.languages, size: 20),
            color: theme.colorScheme.primary,
            tooltip: 'Afficher l\'original ($name)',
            onPressed: () => setState(() => _showTranslated = false),
          );
        }
        return IconButton(
          key: const Key('translate'),
          icon: const Icon(LucideIcons.languages, size: 20),
          color: theme.colorScheme.onSurfaceVariant,
          tooltip: 'Traduire ce message, écrit en $name',
          onPressed: () => _translate(code),
        );
    }
  }

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final translated = _showTranslated ? _translated : null;
    final translate = open ? _translateButton(theme) : null;
    final header = InkWell(
      onTap: onToggle,
      child: Padding(
        // The translate button brings its own touch margin on the right.
        padding: EdgeInsets.fromLTRB(14, 12, translate == null ? 14 : 2, 8),
        child: Row(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            SenderAvatar(name: message.sender, size: 36),
            const SizedBox(width: 12),
            Expanded(
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Row(
                    children: [
                      Expanded(
                        child: SearchHighlight(
                          message.sender.isEmpty
                              ? '(sans expéditeur)'
                              : message.sender,
                          terms: widget.terms,
                          maxLines: 1,
                          overflow: TextOverflow.ellipsis,
                          style: theme.textTheme.titleSmall,
                        ),
                      ),
                      Text(
                        _when(message.dateMs.toInt()),
                        style: theme.textTheme.bodySmall,
                      ),
                    ],
                  ),
                  SearchHighlight(
                    open
                        ? (message.recipients.isEmpty
                              ? ''
                              : 'À : ${message.recipients.join(', ')}')
                        : message.preview,
                    terms: widget.terms,
                    maxLines: open ? 2 : 1,
                    overflow: TextOverflow.ellipsis,
                    style: theme.textTheme.bodySmall,
                  ),
                ],
              ),
            ),
            ?translate,
          ],
        ),
      ),
    );
    // One card per message, as the desktop draws a conversation.
    return Container(
      margin: const EdgeInsets.fromLTRB(12, 0, 12, 10),
      clipBehavior: Clip.antiAlias,
      decoration: BoxDecoration(
        color: theme.colorScheme.surface,
        borderRadius: BorderRadius.circular(16),
        boxShadow: open
            ? [
                BoxShadow(
                  color: Colors.black.withValues(
                    alpha: theme.brightness == Brightness.dark ? 0.26 : 0.09,
                  ),
                  blurRadius: 12,
                  offset: const Offset(0, 4),
                ),
              ]
            : const [],
        border: Border.all(color: theme.colorScheme.outline, width: 0.6),
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          header,
          if (open)
            // A new key gives the other document its own web view.
            _MailBody(
              key: ValueKey(translated != null),
              html: translated ?? message.html,
              terms: widget.terms,
            ),
        ],
      ),
    );
  }

  static String _when(int dateMs) {
    final date = DateTime.fromMillisecondsSinceEpoch(dateMs);
    String two(int value) => value.toString().padLeft(2, '0');
    return '${two(date.day)}/${two(date.month)}/${date.year} '
        '${two(date.hour)}:${two(date.minute)}';
  }
}

/// One message body in the system web view, as tall as its content so the
/// conversation scrolls as one page. Scripts in the mail never run; links
/// open outside the app.
class _MailBody extends StatefulWidget {
  const _MailBody({super.key, required this.html, required this.terms});

  final List<String> terms;

  final String html;

  @override
  State<_MailBody> createState() => _MailBodyState();
}

class _MailBodyState extends State<_MailBody> {
  /// Shrinks a mail laid out wider than the phone to fit it, as Outlook
  /// does, then reports the height the body needs.
  static const _fitAndMeasure = '''
(function () {
  var doc = document.documentElement;
  var body = document.body;
  body.style.zoom = '';
  var wide = doc.scrollWidth;
  var room = window.innerWidth;
  if (wide > room + 1) { body.style.zoom = room / wide; }
  return Math.ceil(doc.scrollHeight * (parseFloat(body.style.zoom) || 1));
})()
''';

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
          onNavigationRequest: _onNavigation,
          onPageFinished: (_) => _prepareBody(),
        ),
      )
      ..loadHtmlString(widget.html);
  }

  Future<NavigationDecision> _onNavigation(NavigationRequest request) async {
    final uri = Uri.tryParse(request.url);
    if (uri == null || uri.scheme == 'about' || uri.scheme == 'data') {
      return NavigationDecision.navigate;
    }
    await launchUrl(uri, mode: LaunchMode.externalApplication);
    return NavigationDecision.prevent;
  }

  Future<void> _prepareBody() async {
    if (widget.terms.isNotEmpty) {
      try {
        await _controller.runJavaScript(highlightMailScript(widget.terms));
      } finally {
        if (mounted) await _measure();
      }
    } else {
      await _measure();
    }
  }

  Future<void> _measure() async {
    final result = await _controller.runJavaScriptReturningResult(
      _fitAndMeasure,
    );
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

class _Attachments extends StatelessWidget {
  const _Attachments({required this.attachments});

  final List<AttachmentView> attachments;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        const Divider(height: 1),
        Padding(
          padding: const EdgeInsets.fromLTRB(16, 12, 16, 4),
          child: Text(
            '${attachments.length} pièce${attachments.length > 1 ? 's' : ''} jointe${attachments.length > 1 ? 's' : ''}',
            style: theme.textTheme.titleSmall,
          ),
        ),
        for (final attachment in attachments)
          ListTile(
            dense: true,
            leading: const Icon(LucideIcons.file),
            title: Text(
              attachment.filename.isEmpty ? '(sans nom)' : attachment.filename,
              maxLines: 1,
              overflow: TextOverflow.ellipsis,
            ),
            subtitle: Text(_size(attachment.size?.toInt())),
          ),
      ],
    );
  }

  static String _size(int? bytes) {
    if (bytes == null) return '';
    if (bytes < 1024) return '$bytes o';
    if (bytes < 1024 * 1024) return '${(bytes / 1024).round()} Ko';
    return '${(bytes / (1024 * 1024)).toStringAsFixed(1)} Mo';
  }
}
