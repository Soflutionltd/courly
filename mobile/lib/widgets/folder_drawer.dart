import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:courly_mobile/mail_folders.dart';
import 'package:courly_mobile/mail_labels.dart';
import 'package:courly_mobile/src/rust/api/mailbox.dart';
import 'package:lucide_icons_flutter/lucide_icons.dart';
import 'package:material_ui/material_ui.dart';

class FolderDrawer extends StatefulWidget {
  const FolderDrawer({
    super.key,
    required this.dataDir,
    required this.labels,
    required this.accounts,
    required this.accountId,
    required this.folder,
    required this.custom,
    required this.onSelect,
    required this.onSettings,
  });

  final String dataDir;
  final MailLabels labels;
  final List<AccountSummary> accounts;
  final String? accountId;
  final MailFolder folder;
  final AccountFolder? custom;
  final void Function(String?, MailFolder, AccountFolder?) onSelect;
  final VoidCallback onSettings;

  @override
  State<FolderDrawer> createState() => _FolderDrawerState();
}

class _FolderDrawerState extends State<FolderDrawer> {
  final _expanded = <String>{'all'};
  Map<(String?, MailFolder), int> _counts = {};
  List<AccountFolder> _folders = const [];
  bool _failed = false;
  bool _ready = false;
  static Future<void> _writes = Future.value();
  File get _file => File('${widget.dataDir}/sidebar-sections.json');

  @override
  void initState() {
    super.initState();
    _restore();
    _refresh();
  }

  Future<void> _restore() async {
    final file = _file;
    try {
      await _writes;
      if (await file.exists()) {
        final saved = (jsonDecode(await file.readAsString()) as List)
            .cast<String>()
            .toSet();
        _expanded
          ..clear()
          ..addAll(saved);
      }
    } catch (_) {
      _reportFailure();
    }
    if (mounted) setState(() => _ready = true);
  }

  void _reportFailure() {
    if (mounted) {
      ScaffoldMessenger.of(context)
          .showSnackBar(SnackBar(content: Text(widget.labels.saveFailed)));
    }
  }

  void _toggle(String key) {
    setState(() {
      if (!_expanded.remove(key)) _expanded.add(key);
    });
    final file = _file;
    final contents = jsonEncode(_expanded.toList());
    _writes = _writes
        .then((_) async {
          final staging = File('${file.path}.new');
          await staging.writeAsString(contents, flush: true);
          await staging.rename(file.path);
        })
        .catchError((Object error) => _reportFailure());
  }

  Future<void> _refresh() async {
    try {
      final folders = await accountFolders(dataDir: widget.dataDir);
      if (!mounted) return;
      setState(() => _folders = folders);
      final counts = await unreadCounts(dataDir: widget.dataDir);
      if (!mounted) return;
      setState(() {
        _counts = {
          for (final item in counts) (item.accountId, item.folder): item.unread,
        };
        _failed = false;
      });
    } catch (_) {
      if (mounted) setState(() => _failed = true);
    }
  }

  Widget _arrow(String key, String title) {
    final open = _expanded.contains(key);
    return IconButton(
      key: ValueKey('toggle-$key'),
      tooltip: '${open ? widget.labels.collapse : widget.labels.expand} $title',
      onPressed: () => _toggle(key),
      icon: Icon(
        open ? LucideIcons.chevronDown : LucideIcons.chevronRight,
        size: 18,
      ),
    );
  }

  Widget _row({
    required String title,
    required IconData icon,
    required VoidCallback onTap,
    bool selected = false,
    int count = 0,
    String? toggle,
    int depth = 0,
    bool heading = false,
    bool group = false,
    bool total = false,
  }) {
    final theme = Theme.of(context);
    final disclosure = heading || group;
    return Semantics(
      expanded: disclosure ? _expanded.contains(toggle) : null,
      child: ListTile(
        shape: RoundedRectangleBorder(borderRadius: BorderRadius.circular(14)),
        selected: selected,
        selectedTileColor: theme.colorScheme.primary.withValues(alpha: 0.09),
        contentPadding: EdgeInsets.only(
          left: 12 + depth.clamp(0, 5) * 12.0,
          right: 6,
        ),
        minLeadingWidth: 20,
        horizontalTitleGap: 10,
        minTileHeight: heading ? 52 : 46,
        leading: Icon(icon, size: 20),
        title: Text(
          title,
          style: TextStyle(
            fontSize: heading ? 15 : 14,
            fontWeight: heading ? FontWeight.w600 : FontWeight.w400,
          ),
        ),
        trailing: count > 0 || toggle != null
            ? Row(
                mainAxisSize: MainAxisSize.min,
                children: [
                  if (count > 0)
                    Padding(
                      padding: const EdgeInsets.symmetric(horizontal: 6),
                      child: Text(
                        '$count',
                        semanticsLabel: widget.labels.countLabel(count, total),
                        style: theme.textTheme.labelMedium,
                      ),
                    ),
                  if (toggle != null)
                    ExcludeSemantics(
                      excluding: disclosure,
                      child: Semantics(
                        expanded: _expanded.contains(toggle),
                        child: _arrow(toggle, title),
                      ),
                    ),
                ],
              )
            : null,
        onTap: onTap,
      ),
    );
  }

  Iterable<Widget> _section(AccountSummary? account) sync* {
    final id = account?.id;
    final key = id == null ? 'all' : 'account:$id';
    final active = widget.accountId == id;
    final open = _expanded.contains(key);
    yield _row(
      heading: true,
      title: account?.email ?? widget.labels.allAccounts,
      icon: account == null ? LucideIcons.layers : LucideIcons.mail,
      selected: active && !open,
      toggle: key,
      count: open ? 0 : _counts[(id, MailFolder.inbox)] ?? 0,
      onTap: () => _toggle(key),
    );
    if (!open) return;
    for (final folder in MailFolder.values) {
      yield _row(
        title: widget.labels.folder(folder),
        icon: folder.icon,
        depth: 1,
        selected: active && widget.custom == null && widget.folder == folder,
        total: const {
          MailFolder.drafts,
          MailFolder.spam,
          MailFolder.outbox,
        }.contains(folder),
        count: _counts[(id, folder)] ?? 0,
        onTap: () => widget.onSelect(id, folder, null),
      );
    }
    if (id == null) return;
    final folders = _folders.where((folder) => folder.accountId == id).toList();
    if (folders.isEmpty) return;
    final group = 'folders:$id';
    yield _row(
      title: widget.labels.customFolders,
      icon: LucideIcons.folders,
      group: true,
      toggle: group,
      depth: 1,
      onTap: () => _toggle(group),
    );
    if (!_expanded.contains(group)) return;
    final ids = folders.map((item) => item.id).toSet();
    final children = <String?, List<AccountFolder>>{};
    for (final folder in folders) {
      final parent = ids.contains(folder.parentId) ? folder.parentId : null;
      (children[parent] ??= []).add(folder);
    }
    Iterable<Widget> branch(String? parent, int depth) sync* {
      for (final folder in children[parent] ?? const <AccountFolder>[]) {
        final node = jsonEncode([id, folder.id]);
        yield _row(
          title: folder.name,
          icon: LucideIcons.folder,
          depth: depth,
          selected: active && widget.custom?.id == folder.id,
          count: folder.unread,
          toggle: children.containsKey(folder.id) ? node : null,
          onTap: () => widget.onSelect(id, MailFolder.inbox, folder),
        );
        if (_expanded.contains(node)) yield* branch(folder.id, depth + 1);
      }
    }

    yield* branch(null, 2);
  }

  @override
  Widget build(BuildContext context) => Drawer(
    width: (MediaQuery.sizeOf(context).width * .89).clamp(0, 390).toDouble(),
    child: SafeArea(
      child: Column(
        children: [
          Expanded(
            child: ListView(
              padding: const EdgeInsets.fromLTRB(10, 4, 10, 12),
              children: [
                Padding(
                  padding: const EdgeInsets.all(14),
                  child: Text(
                    widget.labels.boxes,
                    style: Theme.of(context).textTheme.headlineMedium,
                  ),
                ),
                if (_failed)
                  TextButton(
                    onPressed: _refresh,
                    child: Text(widget.labels.retry),
                  ),
                if (_ready) ...[
                  ..._section(null),
                  for (final account in widget.accounts) ...[
                    const Divider(indent: 14, endIndent: 14),
                    ..._section(account),
                  ],
                ],
              ],
            ),
          ),
          ListTile(
            leading: const Icon(LucideIcons.settings),
            title: Text(widget.labels.settings),
            onTap: widget.onSettings,
          ),
        ],
      ),
    ),
  );
}
