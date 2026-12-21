import 'dart:async';

import 'package:courly_mobile/mail_preferences.dart';
import 'package:courly_mobile/screens/compose_screen.dart';
import 'package:courly_mobile/src/rust/api/actions.dart';
import 'package:courly_mobile/src/rust/api/compose.dart';
import 'package:courly_mobile/src/rust/api/mailbox.dart';
import 'package:courly_mobile/src/rust/api/thread.dart';
import 'package:courly_mobile/widgets/glass.dart';
import 'package:courly_mobile/widgets/message_card.dart';
import 'package:courly_mobile/widgets/search_highlight.dart';
import 'package:lucide_icons_flutter/lucide_icons.dart';
import 'package:material_ui/material_ui.dart';

/// What became of a conversation the reader left from its screen.
enum ThreadOutcome { archived, deleted }

/// Show the folder or search match first, then the rest newest first.
/// Archiving or deleting it pops the screen with the [ThreadOutcome].
class ThreadScreen extends StatefulWidget {
  const ThreadScreen({
    super.key,
    required this.dataDir,
    required this.accountId,
    required this.threadId,
    this.matchedMessageId,
    this.folder,
    this.searchTerms = const [],
    required this.markRead,
    required this.canFile,
  });

  final String dataDir;
  final String accountId;
  final String threadId;
  final String? matchedMessageId;
  final MailFolder? folder;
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
  List<ConversationLabel> _labels = const [];
  Timer? _timer;
  int _revision = 0;
  bool _refreshing = false;
  bool _refreshFailed = false;

  @override
  void dispose() {
    _timer?.cancel();
    super.dispose();
  }

  Future<void> _refreshPreferences() async {
    if (_refreshing ||
        _acting ||
        _saving.isNotEmpty ||
        _thread == null ||
        ModalRoute.of(context)?.isCurrent != true) {
      return;
    }
    final start = _revision;
    _refreshing = true;
    try {
      final preferences = await conversationPreferences(
        dataDir: widget.dataDir,
        accountId: widget.accountId,
        threadId: widget.threadId,
      );
      if (!mounted || start != _revision || _acting || _saving.isNotEmpty) {
        return;
      }
      _refreshFailed = false;
      if (_opened.length == preferences.opened.length &&
          _opened.containsAll(preferences.opened) &&
          _labels.length == preferences.labels.length &&
          _labels.asMap().entries.every(
            (entry) => entry.value == preferences.labels[entry.key],
          )) {
        return;
      }
      setState(() {
        _labels = preferences.labels;
        _opened
          ..clear()
          ..addAll(preferences.opened);
      });
    } catch (error) {
      if (mounted && !_refreshFailed) {
        _refreshFailed = true;
        final fr =
            View.of(context).platformDispatcher.locale.languageCode == 'fr';
        ScaffoldMessenger.of(context).showSnackBar(
          SnackBar(
            content: Text(
              fr
                  ? 'Actualisation de la conversation impossible.'
                  : 'Could not refresh the conversation.',
            ),
          ),
        );
      }
    } finally {
      _refreshing = false;
    }
  }

  Map<String, List<AttachmentView>> _filesByMessage = const {};
  String? _loadError;
  bool _loadRemoteImages = false;

  /// Messages the reader unfolded, on top of the latest one.
  final Set<String> _opened = {};
  final Set<String> _saving = {};

  Future<void> _toggleCard(String id) async {
    if (!_saving.add(id)) return;
    _revision++;
    final open = !_opened.contains(id);
    setState(() {
      if (open) {
        _opened.add(id);
      } else {
        _opened.remove(id);
      }
    });
    try {
      await setCardOpen(
        accountId: widget.accountId,
        threadId: widget.threadId,
        messageId: id,
        open: open,
      );
    } catch (error) {
      if (!mounted) return;
      setState(() {
        if (open) {
          _opened.remove(id);
        } else {
          _opened.add(id);
        }
      });
      ScaffoldMessenger.of(context).showSnackBar(
        SnackBar(
          content: Text(
            View.of(context).platformDispatcher.locale.languageCode == 'fr'
                ? 'Impossible de mémoriser l’état de la carte.'
                : 'Could not save the card state.',
          ),
        ),
      );
    } finally {
      _saving.remove(id);
    }
  }

  Color _labelColor(String hex, Color fallback) {
    final digits = hex.replaceFirst('#', '');
    final value = int.tryParse(digits, radix: 16);
    return value != null && digits.length == 6
        ? Color(0xff000000 | value)
        : fallback;
  }

  @override
  void initState() {
    super.initState();
    _timer = Timer.periodic(
      const Duration(seconds: 20),
      (_) => _refreshPreferences(),
    );
    _load();
    if (widget.markRead) _markRead();
  }

  Future<void> _load() async {
    try {
      final thread = await threadDetail(
        dataDir: widget.dataDir,
        accountId: widget.accountId,
        threadId: widget.threadId,
        loadRemoteImages:
            _loadRemoteImages || !mailPreferences.blockRemoteImages,
      );
      if (!mounted) return;
      setState(() {
        if (_thread == null) {
          _opened.addAll(
            thread.messages
                .where((item) => item.cardOpen == true)
                .map((item) => item.id),
          );
        }
        _revision++;
        _labels = thread.labels;
        _thread = thread;
        _filesByMessage = attachmentsByMessage(thread.attachments);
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

  MessageView? _target(ThreadView thread) {
    final id = widget.matchedMessageId;
    if (id != null) {
      final match = thread.messages.where((item) => item.id == id).firstOrNull;
      if (match != null || widget.folder == null) return match;
    }
    // A provider may only have filed the conversation, not its messages.
    if (widget.folder == MailFolder.inbox || widget.folder == MailFolder.sent) {
      final sent = widget.folder == MailFolder.sent;
      for (final message in thread.messages.reversed) {
        if (message.isOwnMessage == sent) return message;
      }
    }
    return thread.messages.lastOrNull;
  }

  bool _acting = false;

  Widget _messageMenu(MessageView message) {
    final fr = View.of(context).platformDispatcher.locale.languageCode == 'fr';
    final labels = <Object, String>{
      MessageAction.unread: fr ? 'Marquer comme non lu' : 'Mark as unread',
      if (message.isStarred)
        MessageAction.unflag: fr ? 'Retirer le drapeau' : 'Unflag'
      else
        MessageAction.flag: fr ? 'Ajouter un drapeau' : 'Flag',
      ComposeMode.reply: fr ? 'Répondre' : 'Reply',
      ComposeMode.replyAll: fr ? 'Répondre à tous' : 'Reply all',
      ComposeMode.forward: fr ? 'Transférer' : 'Forward',
      ComposeMode.new_: fr
          ? 'Transférer en pièce jointe'
          : 'Forward as attachment',
      if (widget.canFile)
        MessageAction.trash: fr
            ? 'Mettre ce mail à la corbeille'
            : 'Move this message to Trash',
    };
    return PopupMenuButton<Object>(
      icon: const Icon(LucideIcons.ellipsis, size: 18),
      tooltip: fr ? 'Actions du message' : 'Message actions',
      enabled: !_acting,
      itemBuilder: (_) => [
        for (final entry in labels.entries)
          PopupMenuItem(
            value: entry.key,
            child: Text(
              entry.value,
              style: entry.key == MessageAction.trash
                  ? TextStyle(color: Theme.of(context).colorScheme.error)
                  : null,
            ),
          ),
        if (_labels.isNotEmpty) ...[
          PopupMenuItem<Object>(
            enabled: false,
            child: Text(
              fr ? 'Catégories de la conversation' : 'Conversation categories',
            ),
          ),
          for (final label in _labels)
            CheckedPopupMenuItem<Object>(
              value: label,
              checked: label.applied,
              child: Text(label.name),
            ),
        ],
      ],
      onSelected: (action) async {
        if (action is ComposeMode) {
          await _reply(action, message);
          return;
        }
        if (_acting) return;
        setState(() => _acting = true);
        try {
          if (action is ConversationLabel) {
            await setThreadLabel(
              accountId: widget.accountId,
              threadId: widget.threadId,
              groupId: action.groupId,
              applied: !action.applied,
            );
            // A journal acknowledgement precedes the local projection.
            for (final delay in [50, 100, 200, 400, 800, 1600]) {
              await Future<void>.delayed(Duration(milliseconds: delay));
              if (!mounted) return;
              final applied = await threadHasLabel(
                dataDir: widget.dataDir,
                accountId: widget.accountId,
                threadId: widget.threadId,
                groupId: action.groupId,
              );
              if (applied != action.applied) {
                if (mounted) await _load();
                return;
              }
            }
            if (mounted) {
              ScaffoldMessenger.of(context).showSnackBar(
                SnackBar(
                  content: Text(
                    fr
                        ? 'Modification en attente de confirmation.'
                        : 'Change awaiting confirmation.',
                  ),
                ),
              );
              await _load();
            }
            return;
          }
          await actOnMessage(
            accountId: widget.accountId,
            threadId: widget.threadId,
            messageId: message.id,
            action: action as MessageAction,
          );
          if (!mounted) return;
          if (action == MessageAction.unread || action == MessageAction.trash) {
            Navigator.of(context).pop();
          } else {
            await _load();
          }
        } catch (error) {
          if (mounted) {
            ScaffoldMessenger.of(context).showSnackBar(
              SnackBar(
                content: Text(
                  fr
                      ? 'Action impossible. Réessayez.'
                      : 'Action failed. Try again.',
                ),
              ),
            );
          }
        } finally {
          if (mounted) setState(() => _acting = false);
        }
      },
    );
  }

  Future<void> _reply(ComposeMode mode, [MessageView? selected]) async {
    final thread = _thread;
    if (thread == null) return;
    final target = selected ?? _target(thread);
    if (target == null) return;
    final sent = await Navigator.of(context).push<bool>(
      MaterialPageRoute(
        fullscreenDialog: true,
        builder: (_) => ComposeScreen(
          dataDir: widget.dataDir,
          mode: mode,
          accountId: widget.accountId,
          historyAttachments: _filesByMessage,
          forwardAsAttachment: mode == ComposeMode.new_,
          forwardSubject: thread.subject,
          history: mode == ComposeMode.forward
              ? [target]
              : mode == ComposeMode.new_
              ? const []
              : thread.messages.sublist(0, thread.messages.indexOf(target) + 1),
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
      bottom: thread == null || _target(thread) == null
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
    final target = _target(thread);
    final targetId = target?.id;
    final ordered = [
      ?target,
      for (final item in thread.messages.reversed)
        if (item.id != targetId) item,
    ];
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
            style: theme.textTheme.titleMedium,
          ),
        ),
        if (_labels.any((label) => label.applied))
          Padding(
            padding: const EdgeInsets.fromLTRB(16, 0, 16, 10),
            child: Wrap(
              spacing: 6,
              runSpacing: 4,
              children: [
                for (final label in _labels.where((item) => item.applied))
                  DecoratedBox(
                    decoration: BoxDecoration(
                      color: _labelColor(
                        label.background,
                        theme.colorScheme.secondaryContainer,
                      ),
                      borderRadius: BorderRadius.circular(10),
                    ),
                    child: Padding(
                      padding: const EdgeInsets.symmetric(
                        horizontal: 8,
                        vertical: 3,
                      ),
                      child: Text(
                        label.name,
                        style: theme.textTheme.labelSmall?.copyWith(
                          color: _labelColor(
                            label.foreground,
                            theme.colorScheme.onSecondaryContainer,
                          ),
                        ),
                      ),
                    ),
                  ),
              ],
            ),
          ),
        if (thread.remoteImagesBlocked)
          _RemoteImagesNotice(onShow: _showRemoteImages),
        for (final message in ordered)
          MessageCard(
            accountId: widget.accountId,
            key: ValueKey('${message.id}-$_loadRemoteImages'),
            message: message,
            actions: _messageMenu(message),
            attachments: _filesByMessage[message.id] ?? const [],
            terms: widget.searchTerms,
            open: message.id == targetId || _opened.contains(message.id),
            onToggle: message.id == targetId
                ? null
                : () => _toggleCard(message.id),
          ),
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
