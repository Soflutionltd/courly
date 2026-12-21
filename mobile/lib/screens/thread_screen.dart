import 'package:courly_mobile/screens/compose_screen.dart';
import 'package:courly_mobile/src/rust/api/actions.dart';
import 'package:courly_mobile/src/rust/api/compose.dart';
import 'package:courly_mobile/src/rust/api/thread.dart';
import 'package:courly_mobile/widgets/glass.dart';
import 'package:courly_mobile/widgets/message_card.dart';
import 'package:courly_mobile/widgets/search_highlight.dart';
import 'package:lucide_icons_flutter/lucide_icons.dart';
import 'package:material_ui/material_ui.dart';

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
          history: thread.messages.sublist(
            0,
            thread.messages.indexOf(target) + 1,
          ),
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
          MessageCard(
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
