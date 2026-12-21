import 'package:courly_mobile/src/rust/api/thread.dart';
import 'package:courly_mobile/translator.dart';
import 'package:courly_mobile/widgets/attachment_row.dart';
import 'package:courly_mobile/widgets/search_highlight.dart';
import 'package:courly_mobile/widgets/sender_avatar.dart';
import 'package:lucide_icons_flutter/lucide_icons.dart';
import 'package:material_ui/material_ui.dart';
import 'package:url_launcher/url_launcher.dart';
import 'package:webview_flutter/webview_flutter.dart';

Map<String, List<AttachmentView>> attachmentsByMessage(
  List<AttachmentView> files,
) {
  final grouped = <String, List<AttachmentView>>{};
  for (final file in files) {
    (grouped[file.messageId] ??= []).add(file);
  }
  return grouped;
}

class MessageCardFrame extends StatelessWidget {
  const MessageCardFrame({super.key, required this.open, required this.child});

  final bool open;
  final Widget child;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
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
      child: child,
    );
  }
}

class MessageCard extends StatefulWidget {
  const MessageCard({
    super.key,
    required this.accountId,
    required this.message,
    required this.attachments,
    required this.terms,
    required this.open,
    required this.onToggle,
    this.showChevron = false,
    this.actions,
  });

  final String accountId;
  final MessageView message;
  final List<AttachmentView> attachments;
  final List<String> terms;
  final bool open;
  final VoidCallback? onToggle;
  final bool showChevron;
  final Widget? actions;

  @override
  State<MessageCard> createState() => _MessageCardState();
}

class _MessageCardState extends State<MessageCard> {
  static const _translator = Translator();

  /// The language the message is written in, once asked for. Null until
  /// then, and for the reader's own messages, which are never asked about.
  MailLanguage? _language;
  bool _languageAsked = false;

  /// The translated document, kept so going back and forth costs nothing.
  String? _translated;
  bool _showTranslated = false;
  bool _translating = false;

  String _text(String english, String french) =>
      View.of(context).platformDispatcher.locale.languageCode == 'fr'
      ? french
      : english;

  MessageView get message => widget.message;
  bool get open => widget.open;
  VoidCallback? get onToggle => widget.onToggle;

  @override
  void initState() {
    super.initState();
    _askLanguage();
  }

  @override
  void didUpdateWidget(MessageCard oldWidget) {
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
      _say(
        _text(
          'Translation failed. Tap to try again.',
          'La traduction n\'a pas abouti. Touchez le bouton pour réessayer.',
        ),
      );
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
          tooltip: _text('Translate this message', 'Traduire ce message'),
          onPressed: () => _say(
            _text(
              'To translate this message, download $name in Settings, Apps, Translate.',
              'Ce message est en $name. Pour le traduire, téléchargez cette '
                  'langue dans Réglages, Apps, Traduire.',
            ),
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
            tooltip: _text(
              'Show original ($name)',
              'Afficher l\'original ($name)',
            ),
            onPressed: () => setState(() => _showTranslated = false),
          );
        }
        return IconButton(
          key: const Key('translate'),
          icon: const Icon(LucideIcons.languages, size: 20),
          color: theme.colorScheme.onSurfaceVariant,
          tooltip: _text(
            'Translate this message from $name',
            'Traduire ce message, écrit en $name',
          ),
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
                              ? _text('(no sender)', '(sans expéditeur)')
                              : message.sender,
                          terms: widget.terms,
                          maxLines: 1,
                          overflow: TextOverflow.ellipsis,
                          style: theme.textTheme.titleSmall,
                        ),
                      ),
                      if (message.isStarred)
                        Padding(
                          padding: const EdgeInsets.only(right: 4),
                          child: Icon(
                            LucideIcons.flag,
                            size: 14,
                            color: theme.colorScheme.primary,
                            semanticLabel: _text('Flagged', 'Avec drapeau'),
                          ),
                        ),
                      if (widget.attachments.isNotEmpty)
                        Padding(
                          padding: const EdgeInsets.symmetric(horizontal: 5),
                          child: Icon(
                            LucideIcons.paperclip,
                            size: 14,
                            color: theme.colorScheme.onSurfaceVariant,
                            semanticLabel: _text(
                              'Attachments',
                              'Pièces jointes',
                            ),
                          ),
                        ),
                      if (widget.attachments.length > 1)
                        Padding(
                          padding: const EdgeInsets.only(right: 6),
                          child: Text(
                            '${widget.attachments.length}',
                            style: theme.textTheme.bodySmall,
                          ),
                        ),
                      Flexible(
                        child: Text(
                          _when(message.dateMs.toInt()),
                          style: theme.textTheme.bodySmall,
                          maxLines: 1,
                          overflow: TextOverflow.ellipsis,
                        ),
                      ),
                    ],
                  ),
                  SearchHighlight(
                    open
                        ? (message.recipients.isEmpty
                              ? ''
                              : _text(
                                  'To: ${message.recipients.join(', ')}',
                                  'À : ${message.recipients.join(', ')}',
                                ))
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
            if (open && widget.actions != null) widget.actions!,
            if (onToggle != null && widget.showChevron)
              Padding(
                padding: const EdgeInsets.only(left: 6, top: 2),
                child: Icon(
                  open ? LucideIcons.chevronUp : LucideIcons.chevronDown,
                  size: 16,
                  color: theme.colorScheme.onSurfaceVariant,
                ),
              ),
          ],
        ),
      ),
    );
    // One card per message, as the desktop draws a conversation.
    return MessageCardFrame(
      open: open,
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Semantics(expanded: onToggle == null ? null : open, child: header),
          if (open && widget.attachments.isNotEmpty)
            AttachmentStrip(
              accountId: widget.accountId,
              files: widget.attachments,
            ),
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
  // WebKit already reports scaled coordinates after applying CSS zoom.
  var bottom = body.getBoundingClientRect().bottom + window.scrollY;
  return Math.ceil(Math.max(bottom, doc.scrollHeight > doc.clientHeight ? doc.scrollHeight : 0));
})()
''';

  late final WebViewController _controller;
  double _height = 120;
  double? _width;
  bool _ready = false;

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
    _ready = true;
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
    if (height == null || height <= 0 || !mounted || height == _height) return;
    setState(() => _height = height);
  }

  @override
  Widget build(BuildContext context) {
    return LayoutBuilder(
      builder: (context, constraints) {
        if (_width != constraints.maxWidth) {
          _width = constraints.maxWidth;
          if (_ready) {
            WidgetsBinding.instance.addPostFrameCallback((_) {
              if (mounted) _measure();
            });
          }
        }
        return SizedBox(
          height: _height,
          child: WebViewWidget(controller: _controller),
        );
      },
    );
  }
}
