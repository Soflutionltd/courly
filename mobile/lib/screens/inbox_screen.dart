import 'package:courly_mobile/widgets/mail_field.dart';
import 'package:courly_mobile/widgets/sender_avatar.dart';
import 'package:courly_mobile/mail_push.dart';
import 'package:courly_mobile/mail_preferences.dart';

import 'dart:async';

import 'package:courly_mobile/mail_folders.dart';
import 'package:courly_mobile/widgets/folder_drawer.dart';
import 'package:courly_mobile/mail_labels.dart';
import 'package:courly_mobile/mail_chime.dart';
import 'package:flutter/services.dart' show PlatformException;
import 'package:courly_mobile/screens/add_account_screen.dart';
import 'package:courly_mobile/screens/settings_screen.dart';
import 'package:courly_mobile/screens/compose_screen.dart';
import 'package:courly_mobile/src/rust/api/actions.dart';
import 'package:courly_mobile/src/rust/api/engine.dart' show refreshMailbox;
import 'package:courly_mobile/src/rust/api/compose.dart';
import 'package:courly_mobile/screens/thread_screen.dart';
import 'package:courly_mobile/src/rust/api/mailbox.dart';
import 'package:courly_mobile/theme.dart';
import 'package:courly_mobile/widgets/glass.dart';
import 'package:courly_mobile/widgets/search_highlight.dart';
import 'package:lucide_icons_flutter/lucide_icons.dart';
import 'package:material_ui/material_ui.dart';

/// One folder's conversations, of every account or of [accountId] alone,
/// with a drawer for switching accounts and folders.
class InboxScreen extends StatefulWidget {
  const InboxScreen({
    super.key,
    required this.dataDir,
    this.accountId,
    this.folder = MailFolder.inbox,
  });

  final String dataDir;

  /// The account shown, or every account when null.
  final String? accountId;

  final MailFolder folder;

  @override
  State<InboxScreen> createState() => _InboxScreenState();
}

enum _SyncOutcome { complete, pending, failed }

class _InboxScreenState extends State<InboxScreen> {
  /// How often the list is read again while accounts sync.
  static const _refreshEvery = Duration(seconds: 5);

  List<AccountSummary> _accounts = const [];
  bool _folded = false;
  List<ThreadSummary> _threads = const [];
  String? _loadError;
  bool _loaded = false;
  late final AppLifecycleListener _lifecycle;
  final _syncs = <String, Future<_SyncOutcome>>{};
  final _syncFailures = <String, int>{};
  final _reportedFailures = <String>{};
  Timer? _refresh;
  Timer? _typing;
  int _revision = 0;
  int _limit = 100;
  int _filing = 0;
  final _seen = <(String, String), int>{};
  int _openedAt = DateTime.now().millisecondsSinceEpoch;
  int _alertContext = 0;
  VoidCallback? _closeAlert;

  void _resetAlerts() {
    _closeAlert?.call();
    _closeAlert = null;
    _alertContext++;
    _seen.clear();
    _openedAt = DateTime.now().millisecondsSinceEpoch;
  }

  bool _loading = false;
  final _query = TextEditingController();
  final _page = GlobalKey<ScaffoldState>();
  late String? _accountId = widget.accountId;
  late MailFolder _folder = widget.folder;
  MailLabels get _labels =>
      MailLabels(View.of(context).platformDispatcher.locale.languageCode);
  List<String> _senders = const [];
  String? _exactSender;

  void _chooseSender(String email) {
    _typing?.cancel();
    _query.value = TextEditingValue(
      text: email,
      selection: TextSelection.collapsed(offset: email.length),
    );
    FocusScope.of(context).unfocus();
    setState(() {
      _exactSender = email;
      _senders = const [];
      _threads = const [];
      _loaded = false;
      _limit = 100;
    });
    unawaited(_reload());
  }

  bool get _searching => _query.text.trim().isNotEmpty;
  AccountFolder? _custom;
  bool get _canFile => !_searching && _custom == null && _folder.canFile;

  void _select(
    String? accountId,
    MailFolder folder, {
    bool keepQuery = false,
    AccountFolder? custom,
  }) {
    _resetAlerts();
    _typing?.cancel();
    if (!keepQuery) {
      _query.clear();
      _exactSender = null;
    }
    _senders = const [];
    setState(() {
      _accountId = accountId;
      _folder = folder;
      _custom = custom;
      _limit = 100;
      _threads = const [];
      _loaded = false;
      _loadError = null;
    });
    unawaited(_openMailbox());
  }

  Future<void> _openMailbox() async {
    await _reload();
    if (mounted && !_searching && _filing == 0) await _refreshFromServer();
  }

  Future<_SyncOutcome> _syncAccount(String id) async {
    try {
      await refreshMailbox(accountId: id);
      _syncFailures.remove(id);
      _reportedFailures.remove(id);
      return _SyncOutcome.complete;
    } catch (error) {
      // The bridge stops waiting before the resident engine stops working.
      if (error.toString().contains('sync_timeout')) {
        return _SyncOutcome.pending;
      }
      _syncFailures.update(id, (count) => count + 1, ifAbsent: () => 1);
      return _SyncOutcome.failed;
    } finally {
      _syncs.remove(id);
    }
  }

  Future<void> _refreshFromServer({bool manual = false}) async {
    final accountId = _custom?.accountId ?? _accountId;
    final accounts = _accounts
        .where(
          (account) =>
              account.canSend && (accountId == null || account.id == accountId),
        )
        .toList();
    final refreshed = await Future.wait([
      for (final account in accounts)
        _syncs.putIfAbsent(account.id, () => _syncAccount(account.id)),
    ]);
    if (!mounted || accountId != (_custom?.accountId ?? _accountId)) return;
    if (ModalRoute.of(context)?.isCurrent == true &&
        (manual ||
            WidgetsBinding.instance.lifecycleState ==
                AppLifecycleState.resumed)) {
      final failed = <String>[];
      var pending = false;
      for (final (index, outcome) in refreshed.indexed) {
        final account = accounts[index];
        if (outcome == _SyncOutcome.pending) pending = true;
        // Count actual runs, not callers sharing a run. The resident engine
        // handles retries. Report a persistent failure once until recovery.
        if (outcome != _SyncOutcome.failed ||
            !_syncFailures.containsKey(account.id) ||
            (!manual && _syncFailures[account.id]! < 3)) {
          continue;
        }
        if (_reportedFailures.add(account.id) || manual) {
          failed.add(account.email);
        }
      }
      if (failed.isNotEmpty) {
        ScaffoldMessenger.of(context).showSnackBar(
          SnackBar(content: Text(_labels.syncIncomplete(failed.join(', ')))),
        );
      } else if (pending && manual) {
        ScaffoldMessenger.of(context)
            .showSnackBar(SnackBar(content: Text(_labels.syncUnconfirmed)));
      }
    }
    if (_filing == 0 && !(_typing?.isActive ?? false)) {
      await _reload(checkArrivals: true);
    }
  }

  void _search(String value) {
    _exactSender = null;
    _senders = const [];
    _resetAlerts();
    _typing?.cancel();
    _revision++;
    setState(() {
      _limit = 100;
      _threads = const [];
      _loadError = null;
      _loaded = false;
    });
    _typing = Timer(const Duration(milliseconds: 220), _reload);
  }

  @override
  void initState() {
    super.initState();
    _lifecycle = AppLifecycleListener(
      onResume: () {
        if (mounted && _filing == 0) unawaited(_refreshFromServer());
      },
    );
    unawaited(_openMailbox());
    _refresh = Timer.periodic(_refreshEvery, (_) {
      if (!_loading &&
          !_searching &&
          _filing == 0 &&
          !(_typing?.isActive ?? false) &&
          ModalRoute.of(context)?.isCurrent == true) {
        _reload(checkArrivals: true);
      }
    });
  }

  @override
  void dispose() {
    _lifecycle.dispose();
    _refresh?.cancel();
    _typing?.cancel();
    _query.dispose();
    super.dispose();
  }

  Future<void> _notifyArrival(ThreadSummary thread) async {
    final scope = _alertContext;
    try {
      if (!await MailChime.enabled() ||
          scope != _alertContext ||
          !mounted ||
          _searching ||
          _custom != null ||
          _folder != MailFolder.inbox ||
          (_accountId != null && thread.accountId != _accountId) ||
          ModalRoute.of(context)?.isCurrent != true ||
          WidgetsBinding.instance.lifecycleState != AppLifecycleState.resumed) {
        return;
      }
      _closeAlert?.call();
      final alert = ScaffoldMessenger.of(context).showSnackBar(
        SnackBar(
          content: Text(
            mailPreferences.hideNotificationDetails || thread.sender.isEmpty
                ? _labels.newMail
                : thread.sender,
          ),
          action: SnackBarAction(
            label: _labels.open,
            onPressed: () {
              if (mounted && scope == _alertContext) _openThread(thread);
            },
          ),
        ),
      );
      final close = alert.close;
      _closeAlert = close;
      unawaited(
        alert.closed.then((_) {
          if (_closeAlert == close) _closeAlert = null;
        }),
      );
      await MailChime.play();
    } on PlatformException {
      if (mounted) _tell(_labels.soundError);
    }
  }

  Future<void> _reload({bool checkArrivals = false}) async {
    if (!mounted) return;
    final revision = ++_revision;
    _loading = true;
    try {
      final accounts = await listAccounts(dataDir: widget.dataDir);
      if (!mounted || revision != _revision) return;
      unawaited(
        MailPush.instance.refresh(widget.dataDir, accounts.map((a) => a.id)),
      );
      final sender = _exactSender;
      final senders = _searching && sender == null
          ? await senderSuggestions(
              dataDir: widget.dataDir,
              accountId: _accountId,
              query: _query.text,
            )
          : const <String>[];
      if (!mounted || revision != _revision) return;
      setState(() => _senders = senders);
      final threads = sender != null
          ? await mailFromSender(
              dataDir: widget.dataDir,
              accountId: _accountId,
              sender: sender,
              limit: _limit,
            )
          : _searching
          ? await searchMail(
              dataDir: widget.dataDir,
              accountId: _accountId,
              query: _query.text,
              limit: _limit,
            )
          : _custom != null
          ? await accountFolderThreads(
              dataDir: widget.dataDir,
              accountId: _custom!.accountId,
              folderId: _custom!.id,
              limit: _limit,
            )
          : await folderThreads(
              dataDir: widget.dataDir,
              accountId: _accountId,
              folder: _folder,
              limit: _limit,
            );
      if (!mounted || revision != _revision) return;
      if (_canFile) {
        final now = DateTime.now().millisecondsSinceEpoch;
        final cutoff = now - const Duration(minutes: 10).inMilliseconds;
        _seen.removeWhere((_, stamp) => stamp < cutoff);
        ThreadSummary? latest;
        for (final thread in threads) {
          final stamp = thread.dateMs;
          if (stamp == null || stamp < cutoff || stamp > now) continue;
          final key = (thread.accountId, thread.id);
          final previous = _seen[key] ?? _openedAt;
          if (stamp <= previous) continue;
          _seen[key] = stamp;
          if (!thread.isRead && stamp > (latest?.dateMs ?? 0)) latest = thread;
        }
        if (_loaded && latest != null && checkArrivals) {
          unawaited(_notifyArrival(latest));
        }
      }
      setState(() {
        _accounts = accounts;
        _threads = threads;
        _loadError = null;
        _loaded = true;
      });
    } catch (error) {
      if (!mounted || revision != _revision) return;
      setState(() {
        _loadError = '$error';
        _loaded = true;
      });
    } finally {
      if (revision == _revision) _loading = false;
    }
  }

  Future<void> _settings() async {
    _page.currentState?.closeDrawer();
    await Navigator.of(context).push<void>(
      MaterialPageRoute(
        builder: (_) =>
            SettingsScreen(directory: widget.dataDir, accounts: _accounts),
      ),
    );
    if (mounted) await _reload();
  }

  Future<void> _addAccount() async {
    final added = await showAddAccountSheet(context);
    if (added == true) _reload();
  }

  Future<void> _openThread(
    ThreadSummary thread, [
    List<String> terms = const [],
  ]) async {
    _resetAlerts();
    final outcome = await Navigator.of(context).push<ThreadOutcome>(
      MaterialPageRoute(
        builder: (_) => ThreadScreen(
          dataDir: widget.dataDir,
          accountId: thread.accountId,
          threadId: thread.id,
          matchedMessageId: thread.matchedMessageId,
          folder: !_searching && _custom == null ? _folder : null,
          searchTerms: terms,
          markRead: !thread.isRead,
          canFile: _canFile,
        ),
      ),
    );
    if (!mounted) return;
    if (outcome != null) _tellFiled(thread, outcome);
    _reload();
  }

  /// Say what became of the conversation, with a way to take it back.
  void _tellFiled(ThreadSummary thread, ThreadOutcome outcome) {
    _tell(
      outcome == ThreadOutcome.archived
          ? 'Conversation archivée'
          : _labels.trashed,
      onUndo: () => _putBack(thread, outcome),
    );
  }

  /// Take an archive or a delete back: the conversation returns to the
  /// inbox, where it was filed from.
  Future<void> _putBack(ThreadSummary thread, ThreadOutcome outcome) async {
    try {
      await restoreThreadToInbox(
        accountId: thread.accountId,
        threadId: thread.id,
        fromTrash: outcome == ThreadOutcome.deleted,
      );
    } catch (error) {
      _tell('L\'annulation a échoué : $error');
    }
    _reload();
  }

  Future<bool> _confirmSwipe(ThreadSummary thread, bool movingRight) async {
    if (!movingRight) return true;
    _filing++;
    _revision++;
    try {
      await setThreadPinned(
        accountId: thread.accountId,
        threadId: thread.id,
        pinned: !thread.isPinned,
      );
    } catch (error) {
      if (mounted) _tell(_labels.actionFailed(error));
    } finally {
      _filing--;
      if (_filing == 0) _reload();
    }
    // A pin reorders the list without dismissing the conversation.
    return false;
  }

  Future<void> _trashRow(ThreadSummary thread) async {
    _filing++;
    _revision++;
    setState(
      () => _threads = [
        for (final other in _threads)
          if (other.id != thread.id || other.accountId != thread.accountId)
            other,
      ],
    );
    try {
      await trashThread(accountId: thread.accountId, threadId: thread.id);
      if (mounted) _tellFiled(thread, ThreadOutcome.deleted);
    } catch (error) {
      if (mounted) _tell(_labels.actionFailed(error));
    }
    _filing--;
    if (_filing == 0) _reload();
  }

  Future<void> _newMessage() async {
    String? sender = _accountId;
    if (sender == null && _accounts.length > 1) {
      sender = await showModalBottomSheet<String>(
        context: context,
        builder: (context) => SafeArea(
          child: ListView(
            shrinkWrap: true,
            children: [
              ListTile(title: Text(_labels.sendFrom)),
              for (final account in _accounts)
                ListTile(
                  title: Text(account.email),
                  onTap: () => Navigator.pop(context, account.id),
                ),
            ],
          ),
        ),
      );
      if (!mounted || sender == null) return;
    }
    final accountId = sender ?? _accounts.single.id;
    final sent = await Navigator.of(context).push<bool>(
      MaterialPageRoute(
        fullscreenDialog: true,
        builder: (_) => ComposeScreen(
          dataDir: widget.dataDir,
          mode: ComposeMode.new_,
          accountId: accountId,
        ),
      ),
    );
    if (sent == true) _tell('Message envoyé');
  }

  /// Show [text] in the card at the bottom. With [onUndo] the card carries
  /// an "Annuler" button on its right; a newer card replaces the one on
  /// screen, so the button always takes back the last action.
  void _tell(String text, {VoidCallback? onUndo}) {
    if (!mounted) return;
    ScaffoldMessenger.of(context)
      ..hideCurrentSnackBar()
      ..showSnackBar(
        SnackBar(
          content: Text(text),
          action: onUndo == null
              ? null
              : SnackBarAction(
                  label: _labels.undo,
                  textColor: Theme.of(context).colorScheme.inversePrimary,
                  onPressed: onUndo,
                ),
        ),
      );
  }

  AccountSummary? get _selectedAccount {
    for (final account in _accounts) {
      if (account.id == _accountId) return account;
    }
    return null;
  }

  @override
  Widget build(BuildContext context) {
    final selected = _selectedAccount;
    final theme = Theme.of(context);
    return GlassPage(
      scaffoldKey: _page,
      title: _searching
          ? _labels.results
          : _custom?.name ?? _labels.folder(_folder),
      drawer: _accounts.isEmpty
          ? null
          : FolderDrawer(
              dataDir: widget.dataDir,
              labels: _labels,
              accounts: _accounts,
              accountId: _accountId,
              folder: _folder,
              custom: _custom,
              onAccount: (id) {
                if (id != _accountId) _select(id, _folder, keepQuery: true);
              },
              onSelect: (accountId, folder, custom) {
                _page.currentState?.closeDrawer();
                _select(accountId, folder, custom: custom);
              },
              onSettings: _settings,
            ),
      leading: GlassIconButton(
        key: const Key('open-menu'),
        symbol: _accounts.isEmpty ? 'gearshape' : 'sidebar.left',
        icon: _accounts.isEmpty ? LucideIcons.settings : LucideIcons.panelLeft,
        label: _accounts.isEmpty ? _labels.settings : _labels.folders,
        onPressed: () {
          if (_accounts.isEmpty) {
            _settings();
          } else {
            _page.currentState?.openDrawer();
          }
        },
      ),
      actions: [
        if (_accounts.isNotEmpty)
          AdaptiveAppBarAction(
            iosSymbol: 'square.and.pencil',
            icon: LucideIcons.squarePen,
            label: _labels.newMessage,
            onPressed: _newMessage,
          ),
      ],
      body: RefreshIndicator(
        onRefresh: () => _refreshFromServer(manual: true),
        child: CustomScrollView(
          key: const Key('inbox-list'),
          physics: const AlwaysScrollableScrollPhysics(),
          slivers: [
            SliverSafeArea(
              bottom: false,
              sliver: SliverToBoxAdapter(
                child: Padding(
                  padding: const EdgeInsets.fromLTRB(18, 8, 18, 8),
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      if (selected != null)
                        Padding(
                          padding: const EdgeInsets.only(bottom: 6),
                          child: Text(
                            selected.email,
                            style: theme.textTheme.bodySmall,
                          ),
                        ),
                      if (_accounts.isNotEmpty) ...[
                        MailField(
                          child: Row(
                            children: [
                              SizedBox(
                                width: 60,
                                height: 48,
                                child: PopupMenuButton<({String? id})>(
                                  tooltip: _labels.scope,
                                  icon: const Row(
                                    mainAxisSize: MainAxisSize.min,
                                    children: [
                                      Icon(LucideIcons.mail, size: 20),
                                      Icon(LucideIcons.chevronDown, size: 14),
                                    ],
                                  ),
                                  itemBuilder: (_) => [
                                    for (final account in <AccountSummary?>[
                                      null,
                                      ..._accounts,
                                    ])
                                      CheckedPopupMenuItem<({String? id})>(
                                        value: (id: account?.id),
                                        checked: account?.id == _accountId,
                                        child: Text(
                                          account?.email ?? _labels.all,
                                        ),
                                      ),
                                  ],
                                  onSelected: (choice) => _select(
                                    choice.id,
                                    _folder,
                                    keepQuery: true,
                                    custom: choice.id == _accountId
                                        ? _custom
                                        : null,
                                  ),
                                ),
                              ),
                              SizedBox(
                                height: 20,
                                child: VerticalDivider(
                                  width: 1,
                                  color: theme.colorScheme.outline,
                                ),
                              ),
                              const SizedBox(width: 12),
                              Expanded(
                                child: TextField(
                                  controller: _query,
                                  textAlignVertical: TextAlignVertical.center,
                                  maxLines: 1,
                                  onChanged: _search,
                                  autocorrect: false,
                                  enableSuggestions: false,
                                  onSubmitted: (_) {
                                    _typing?.cancel();
                                    _reload();
                                  },
                                  textInputAction: TextInputAction.search,
                                  decoration: InputDecoration(
                                    isDense: true,
                                    constraints: const BoxConstraints.tightFor(
                                      height: 48,
                                    ),
                                    contentPadding: EdgeInsets.zero,
                                    filled: false,
                                    focusedBorder: InputBorder.none,
                                    enabledBorder: InputBorder.none,
                                    border: InputBorder.none,
                                    hintText: _labels.search,
                                    suffixIcon: _query.text.isEmpty
                                        ? const SizedBox.shrink()
                                        : IconButton(
                                            icon: const Icon(LucideIcons.x),
                                            tooltip: _labels.clear,
                                            onPressed: () {
                                              _query.clear();
                                              _search('');
                                            },
                                          ),
                                  ),
                                ),
                              ),
                            ],
                          ),
                        ),
                      ],
                      for (final email in _senders)
                        ListTile(
                          dense: true,
                          leading: const Icon(LucideIcons.user, size: 18),
                          title: Text(
                            email,
                            maxLines: 1,
                            overflow: TextOverflow.ellipsis,
                          ),
                          onTap: () => _chooseSender(email),
                        ),
                      if (_loadError != null && _threads.isNotEmpty)
                        TextButton(
                          onPressed: _reload,
                          child: Text(_labels.retry),
                        ),
                    ],
                  ),
                ),
              ),
            ),
            ..._body(context),
            if (_threads.length >= _limit)
              SliverToBoxAdapter(
                child: TextButton(
                  onPressed: () {
                    if (_loading) return;
                    _limit += 100;
                    _reload();
                  },
                  child: Text(_labels.more),
                ),
              ),
          ],
        ),
      ),
    );
  }

  List<Widget> _body(BuildContext context) {
    Widget fill(Widget child) =>
        SliverFillRemaining(hasScrollBody: false, child: child);
    if (!_loaded) {
      return [fill(const Center(child: CircularProgressIndicator()))];
    }
    final error = _loadError;
    if (error != null && _threads.isEmpty) {
      return [
        fill(
          Center(
            child: Padding(
              padding: const EdgeInsets.all(24),
              child: Text(_labels.loadFailed, textAlign: TextAlign.center),
            ),
          ),
        ),
      ];
    }
    if (_accounts.isEmpty) {
      return [fill(_NoAccount(onAddAccount: _addAccount))];
    }
    if (_threads.isEmpty) {
      return [
        fill(
          Center(
            child: Text(
              _searching ? _labels.empty : _labels.emptyFolder,
              style: Theme.of(context).textTheme.bodyMedium?.copyWith(
                color: Theme.of(context).colorScheme.onSurfaceVariant,
              ),
            ),
          ),
        ),
      ];
    }
    final terms = searchTerms(_query.text);
    final rows = <Object>[];
    if (_searching) {
      rows.addAll(_threads);
    } else {
      final now = DateTime.now();
      final today = DateTime(
        now.year,
        now.month,
        now.day,
      ).millisecondsSinceEpoch;
      final yesterday = DateTime(
        now.year,
        now.month,
        now.day - 1,
      ).millisecondsSinceEpoch;
      final groups = <String, List<ThreadSummary>>{
        _labels.pinnedGroup: [],
        _labels.today: [],
        _labels.yesterday: [],
        _labels.earlier: [],
      };
      for (final item in _threads) {
        final stamp = item.dateMs ?? 0;
        final name = item.isPinned
            ? _labels.pinnedGroup
            : stamp >= today
            ? _labels.today
            : stamp >= yesterday
            ? _labels.yesterday
            : _labels.earlier;
        groups[name]!.add(item);
      }
      for (final entry in groups.entries) {
        if (entry.value.isEmpty) continue;
        final collapsible = entry.key == _labels.pinnedGroup;
        final heading = Padding(
          padding: const EdgeInsets.symmetric(horizontal: 18),
          child: SizedBox(
            height: collapsible ? 44 : 32,
            child: Row(
              children: [
                Text(
                  collapsible
                      ? '${entry.key}  ·  ${entry.value.length}'
                      : entry.key,
                  style: Theme.of(context).textTheme.bodySmall?.copyWith(
                    fontWeight: FontWeight.w600,
                    color: Theme.of(context).colorScheme.onSurfaceVariant,
                  ),
                ),
                if (collapsible) ...[
                  const Spacer(),
                  Icon(
                    _folded
                        ? LucideIcons.chevronRight
                        : LucideIcons.chevronDown,
                    color: Theme.of(context).colorScheme.primary,
                    size: 18,
                  ),
                ],
              ],
            ),
          ),
        );
        if (collapsible) {
          rows.add(
            Semantics(
              button: true,
              expanded: !_folded,
              child: InkWell(
                key: const Key('toggle-pinned'),
                onTap: () => setState(() => _folded = !_folded),
                child: heading,
              ),
            ),
          );
          if (_folded) continue;
        } else {
          rows.add(heading);
        }
        rows.addAll(entry.value);
      }
    }
    return [
      SliverPadding(
        padding: const EdgeInsets.only(bottom: 96),
        sliver: SliverList.builder(
          itemCount: rows.length,
          itemBuilder: (context, index) {
            final row = rows[index];
            if (row is Widget) return row;
            final thread = row as ThreadSummary;
            final ltr = Directionality.of(context) == TextDirection.ltr;
            final pin = _SwipeAction(
              color: Theme.of(context).colorScheme.primary,
              icon: thread.isPinned ? LucideIcons.pinOff : LucideIcons.pin,
              label: thread.isPinned ? _labels.unpin : _labels.pin,
              alignment: Alignment.centerLeft,
            );
            final trash = _SwipeAction(
              color: CourlyTheme.delete,
              icon: LucideIcons.trash2,
              label: _labels.trash,
              alignment: Alignment.centerRight,
            );
            return Dismissible(
              key: ValueKey(
                _exactSender == null
                    ? 'thread-${thread.accountId}-${thread.id}'
                    : 'sender-${thread.accountId}-${thread.matchedMessageId}',
              ),
              direction: _canFile && mailPreferences.swipeEnabled
                  ? DismissDirection.horizontal
                  : DismissDirection.none,
              background: ltr ? pin : trash,
              secondaryBackground: ltr ? trash : pin,
              confirmDismiss: (direction) => _confirmSwipe(
                thread,
                (direction == DismissDirection.startToEnd) == ltr,
              ),
              onDismissed: (_) => _trashRow(thread),
              child: _ThreadRow(
                thread: thread,
                terms: terms,
                onTap: () => _openThread(thread, terms),
              ),
            );
          },
        ),
      ),
    ];
  }
}

/// Swipe actions keep their physical direction in every language.
class _SwipeAction extends StatelessWidget {
  const _SwipeAction({
    required this.color,
    required this.icon,
    required this.label,
    required this.alignment,
  });

  final Color color;
  final IconData icon;
  final String label;
  final Alignment alignment;

  @override
  Widget build(BuildContext context) {
    return ColoredBox(
      color: color,
      child: Align(
        alignment: alignment,
        child: Padding(
          padding: const EdgeInsets.symmetric(horizontal: 28),
          child: Column(
            mainAxisSize: MainAxisSize.min,
            children: [
              Icon(icon, color: Colors.white, size: 22),
              const SizedBox(height: 6),
              Text(
                label,
                style: const TextStyle(
                  color: Colors.white,
                  fontSize: 12.5,
                  fontWeight: FontWeight.w600,
                ),
              ),
            ],
          ),
        ),
      ),
    );
  }
}

class _NoAccount extends StatelessWidget {
  const _NoAccount({required this.onAddAccount});

  final VoidCallback onAddAccount;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final labels = MailLabels(
      View.of(context).platformDispatcher.locale.languageCode,
    );
    return Center(
      key: const Key('no-account'),
      child: Padding(
        padding: const EdgeInsets.all(32),
        child: Column(
          mainAxisSize: MainAxisSize.min,
          children: [
            Container(
              width: 72,
              height: 72,
              decoration: BoxDecoration(
                color: theme.colorScheme.primaryContainer,
                shape: BoxShape.circle,
              ),
              child: Icon(
                LucideIcons.mail,
                size: 32,
                color: theme.colorScheme.primary,
              ),
            ),
            const SizedBox(height: 20),
            Text(
              labels.noAccount,
              style: theme.textTheme.titleLarge?.copyWith(
                fontWeight: FontWeight.w700,
              ),
            ),
            const SizedBox(height: 8),
            Text(
              labels.addAccountHint,
              textAlign: TextAlign.center,
              style: theme.textTheme.bodyMedium?.copyWith(
                color: theme.colorScheme.onSurfaceVariant,
              ),
            ),
            const SizedBox(height: 28),
            FilledButton(
              key: const Key('add-account'),
              onPressed: onAddAccount,
              style: FilledButton.styleFrom(
                minimumSize: const Size(220, 50),
                shape: RoundedRectangleBorder(
                  borderRadius: BorderRadius.circular(14),
                ),
                textStyle: const TextStyle(
                  fontFamily: 'Inter',
                  fontSize: 16,
                  fontWeight: FontWeight.w600,
                ),
              ),
              child: Text(labels.addAccount),
            ),
          ],
        ),
      ),
    );
  }
}

/// Compact sender, subject and preview. Unread mail has a blue dot and bold sender.
class _ThreadRow extends StatelessWidget {
  const _ThreadRow({
    required this.thread,
    required this.terms,
    required this.onTap,
  });

  final List<String> terms;

  final ThreadSummary thread;
  final VoidCallback onTap;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final scheme = theme.colorScheme;
    final unread = !thread.isRead;
    final language = View.of(context).platformDispatcher.locale.languageCode;
    final french = language == 'fr';
    final sender = thread.sender.isEmpty
        ? (french ? '(sans expéditeur)' : '(no sender)')
        : thread.sender;
    return Material(
      color: scheme.surface,
      child: InkWell(
        onTap: onTap,
        child: Padding(
          padding: const EdgeInsets.fromLTRB(0, 8, 16, 0),
          child: Row(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              SizedBox(
                width: 16,
                height: 40,
                child: unread
                    ? Center(
                        child: Container(
                          key: const Key('unread-dot'),
                          width: 8,
                          height: 8,
                          decoration: BoxDecoration(
                            color: scheme.primary,
                            shape: BoxShape.circle,
                          ),
                        ),
                      )
                    : null,
              ),
              SenderAvatar(
                name: sender,
                size: 32,
                email: mailPreferences.appleContacts
                    ? thread.senderAddress
                    : null,
              ),
              const SizedBox(width: 12),
              Expanded(
                child: DecoratedBox(
                  decoration: BoxDecoration(
                    border: Border(
                      bottom: BorderSide(
                        color:
                            theme.dividerTheme.color ?? scheme.outlineVariant,
                        width: theme.dividerTheme.thickness ?? 0.6,
                      ),
                    ),
                  ),
                  child: Padding(
                    padding: const EdgeInsets.only(bottom: 9),
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: [
                        Row(
                          children: [
                            Expanded(
                              child: SearchHighlight(
                                sender,
                                terms: terms,
                                maxLines: 1,
                                overflow: TextOverflow.ellipsis,
                                style: theme.textTheme.titleMedium?.copyWith(
                                  fontSize: 15,
                                  color: unread
                                      ? scheme.primary
                                      : scheme.onSurface,
                                  fontWeight: unread
                                      ? FontWeight.w700
                                      : FontWeight.w500,
                                ),
                              ),
                            ),
                            if (thread.isReplied)
                              Padding(
                                padding: const EdgeInsets.only(right: 6),
                                child: Icon(
                                  LucideIcons.reply,
                                  size: 14,
                                  color: scheme.onSurfaceVariant,
                                  semanticLabel:
                                      View.of(context)
                                              .platformDispatcher
                                              .locale
                                              .languageCode ==
                                          'fr'
                                      ? 'Répondu'
                                      : 'Replied',
                                ),
                              ),
                            if (thread.isPinned)
                              Padding(
                                padding: const EdgeInsets.only(right: 6),
                                child: Icon(
                                  LucideIcons.pin,
                                  size: 15,
                                  color: scheme.primary,
                                  semanticLabel: MailLabels(
                                    View.of(context)
                                        .platformDispatcher
                                        .locale
                                        .languageCode,
                                  ).pinned,
                                ),
                              ),
                            if (thread.hasAttachments)
                              Padding(
                                padding: const EdgeInsets.only(right: 6),
                                child: Icon(
                                  LucideIcons.paperclip,
                                  size: 14,
                                  color: scheme.onSurfaceVariant,
                                ),
                              ),
                            Text(
                              _when(
                                thread.dateMs,
                                french,
                                thread.isPinned || terms.isNotEmpty,
                              ),
                              style: theme.textTheme.bodySmall?.copyWith(
                                color: unread
                                    ? scheme.primary
                                    : scheme.onSurfaceVariant,
                                fontWeight: unread
                                    ? FontWeight.w600
                                    : FontWeight.w400,
                              ),
                            ),
                          ],
                        ),
                        const SizedBox(height: 2),
                        SearchHighlight(
                          thread.subject.isEmpty
                              ? (french ? '(sans objet)' : '(no subject)')
                              : thread.subject,
                          terms: terms,
                          maxLines: 1,
                          overflow: TextOverflow.ellipsis,
                          style: theme.textTheme.bodyMedium?.copyWith(
                            fontWeight: unread
                                ? FontWeight.w600
                                : FontWeight.w400,
                          ),
                        ),
                        if (terms.isNotEmpty ||
                            mailPreferences.previewLines > 0) ...[
                          const SizedBox(height: 2),
                          SearchHighlight(
                            thread.snippet,
                            terms: terms,
                            maxLines: terms.isEmpty
                                ? mailPreferences.previewLines
                                : 3,
                            overflow: TextOverflow.ellipsis,
                            style: theme.textTheme.bodyMedium?.copyWith(
                              color: scheme.onSurfaceVariant,
                              fontSize: 13.5,
                            ),
                          ),
                        ],
                      ],
                    ),
                  ),
                ),
              ),
            ],
          ),
        ),
      ),
    );
  }

  static const _weekdays = [
    'lun.',
    'mar.',
    'mer.',
    'jeu.',
    'ven.',
    'sam.',
    'dim.',
  ];

  /// The time today, "Hier", the weekday within the week, else the date,
  /// as Outlook's list shows it.
  static String _when(int? dateMs, bool french, bool showDay) {
    if (dateMs == null) return '';
    final date = DateTime.fromMillisecondsSinceEpoch(dateMs);
    final now = DateTime.now();
    final today = DateTime.utc(now.year, now.month, now.day);
    final day = DateTime.utc(date.year, date.month, date.day);
    final daysAgo = today.difference(day).inDays;
    String two(int value) => value.toString().padLeft(2, '0');
    if (daysAgo <= 0 || (daysAgo == 1 && !showDay)) {
      return '${two(date.hour)}:${two(date.minute)}';
    }
    if (daysAgo == 1) return french ? 'Hier' : 'Yesterday';
    if (daysAgo < 7) {
      const english = ['Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat', 'Sun'];
      return (french ? _weekdays : english)[date.weekday - 1];
    }
    if (date.year == now.year) return '${two(date.day)}/${two(date.month)}';
    return '${two(date.day)}/${two(date.month)}/${date.year % 100}';
  }
}
