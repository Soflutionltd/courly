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
    required this.onAccount,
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
  final ValueChanged<String?> onAccount;
  final VoidCallback onSettings;

  @override
  State<FolderDrawer> createState() => _FolderDrawerState();
}

class _FolderDrawerState extends State<FolderDrawer> {
  final _expanded = <String>{'all'};
  final _symbols = <String, int>{};
  static const _icons = <IconData?>[
    null,
    LucideIcons.house,
    LucideIcons.briefcase,
    LucideIcons.building2,
    LucideIcons.heart,
    LucideIcons.plane,
    LucideIcons.star,
  ];
  final _strip = ScrollController();
  static const _extent = 58.0;

  @override
  void dispose() {
    _strip.dispose();
    super.dispose();
  }

  void _revealActive() {
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (!mounted || !_strip.hasClients) return;
      final index =
          widget.accounts.indexWhere((item) => item.id == widget.accountId) + 1;
      final position = _strip.position;
      final start = index * _extent;
      if (start < position.pixels ||
          start + _extent > position.pixels + position.viewportDimension) {
        _strip.jumpTo(
          (start - (position.viewportDimension - _extent) / 2)
              .clamp(0, position.maxScrollExtent)
              .toDouble(),
        );
      }
    });
  }

  Map<(String?, MailFolder), int> _counts = {};
  List<AccountFolder> _folders = const [];
  bool _failed = false;
  bool _refreshing = false;
  bool _ready = false;
  static Future<void> _writes = Future.value();
  File get _file => File('${widget.dataDir}/sidebar-sections.json');

  @override
  void initState() {
    super.initState();
    _revealActive();
    _restore();
    _refresh();
  }

  Future<void> _restore() async {
    final file = _file;
    try {
      await _writes;
      if (await file.exists()) {
        final saved = jsonDecode(await file.readAsString());
        final sections = saved is List ? saved : saved['sections'] as List;
        if (saved is Map) {
          for (final entry in (saved['symbols'] as Map).entries) {
            final index = entry.value as int;
            if (index >= 0 && index < _icons.length) {
              _symbols[entry.key as String] = index;
            }
          }
        }
        _expanded
          ..clear()
          ..addAll(sections.cast<String>());
      }
    } catch (_) {
      _reportFailure();
    }
    if (mounted) {
      if (!_expanded.contains('collapsed:$_groupKey')) _expanded.add(_groupKey);
      setState(() => _ready = true);
    }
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
      if (key == 'all' || key.startsWith('account:')) {
        if (_expanded.contains(key)) {
          _expanded.remove('collapsed:$key');
        } else {
          _expanded.add('collapsed:$key');
        }
      }
    });
    _save();
  }

  void _save() {
    final file = _file;
    final contents = jsonEncode({
      'sections': _expanded.toList(),
      'symbols': _symbols,
    });
    _writes = _writes
        .then((_) async {
          final staging = File('${file.path}.new');
          await staging.writeAsString(contents, flush: true);
          await staging.rename(file.path);
        })
        .catchError((Object error) => _reportFailure());
  }

  Future<void> _refresh() async {
    if (_refreshing) return;
    _refreshing = true;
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
    } finally {
      _refreshing = false;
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

  String _initials(AccountSummary account) {
    final parts = account.email.split('@');
    final local = parts.first;
    final domain = parts.last;
    if (local.isEmpty || domain.isEmpty) return '@';
    final first = local.characters.first;
    final same = widget.accounts
        .where(
          (other) => other.email.toLowerCase().startsWith(first.toLowerCase()),
        )
        .toList();
    if (same.length == 1) return first.toUpperCase();
    final prefix = '$first${domain.characters.first}'.toUpperCase();
    final similar = same
        .where(
          (other) => other.email
              .split('@')
              .last
              .toLowerCase()
              .startsWith(domain.characters.first.toLowerCase()),
        )
        .toList();
    return similar.length == 1
        ? prefix
        : '${first.toUpperCase()}${similar.indexWhere((item) => item.id == account.id) + 1}';
  }

  Future<void> _personalize(AccountSummary account) async {
    final choice = await showModalBottomSheet<int>(
      context: context,
      useSafeArea: true,
      builder: (context) => SafeArea(
        child: SingleChildScrollView(
          padding: const EdgeInsets.all(20),
          child: Column(
            children: [
              Text(
                account.email,
                textAlign: TextAlign.center,
                style: Theme.of(context).textTheme.titleMedium,
              ),
              const SizedBox(height: 14),
              Wrap(
                spacing: 8,
                runSpacing: 8,
                alignment: WrapAlignment.center,
                children: [
                  for (var index = 0; index < _icons.length; index++)
                    IconButton(
                      tooltip: widget.labels.accountSymbols[index],
                      isSelected: index == (_symbols[account.id] ?? 0),
                      style: IconButton.styleFrom(
                        backgroundColor: index == (_symbols[account.id] ?? 0)
                            ? Theme.of(context).colorScheme.primaryContainer
                            : Theme.of(context).colorScheme.surfaceContainer,
                      ),
                      icon: index == 0
                          ? Text(_initials(account))
                          : Icon(_icons[index]),
                      onPressed: () => Navigator.pop(context, index),
                    ),
                ],
              ),
            ],
          ),
        ),
      ),
    );
    if (!mounted || choice == null) return;
    setState(() => _symbols[account.id] = choice);
    _save();
  }

  Widget _accountButton(AccountSummary? account) {
    final scheme = Theme.of(context).colorScheme;
    final id = account?.id;
    final key = id == null ? 'all' : 'account:$id';
    final selected = widget.accountId == id;
    final icon = account == null
        ? LucideIcons.globe
        : _icons[_symbols[id] ?? 0];
    final label = account?.email ?? widget.labels.allAccounts;
    return Semantics(
      label: label,
      button: true,
      selected: selected,
      onLongPressHint: account == null ? null : widget.labels.customize,
      child: InkWell(
        key: ValueKey('scope-$key'),
        customBorder: const CircleBorder(),
        onTap: !_ready
            ? null
            : () {
                if (!_expanded.contains(key) &&
                    (selected || !_expanded.contains('collapsed:$key'))) {
                  _toggle(key);
                }
                widget.onAccount(id);
                if (!selected) unawaited(_refresh());
                _revealActive();
              },
        onLongPress: account == null || !_ready
            ? null
            : () => _personalize(account),
        child: Center(
          child: ExcludeSemantics(
            child: Container(
              width: 50,
              height: 50,
              padding: const EdgeInsets.all(3),
              decoration: BoxDecoration(
                shape: BoxShape.circle,
                border: Border.all(
                  color: selected ? scheme.primary : Colors.transparent,
                  width: 2,
                ),
              ),
              child: CircleAvatar(
                backgroundColor: selected
                    ? scheme.primaryContainer
                    : scheme.surfaceContainer,
                foregroundColor: selected
                    ? scheme.onPrimaryContainer
                    : scheme.onSurface,
                child: icon != null
                    ? Icon(icon, size: 22)
                    : FittedBox(
                        child: Text(
                          _initials(account!),
                          style: const TextStyle(
                            fontWeight: FontWeight.w600,
                            fontSize: 15,
                          ),
                        ),
                      ),
              ),
            ),
          ),
        ),
      ),
    );
  }

  String get _groupKey =>
      widget.accountId == null ? 'all' : 'account:${widget.accountId}';

  Iterable<Widget> _section() sync* {
    final id = widget.accountId;
    if (!_expanded.contains(_groupKey)) return;
    for (final folder in MailFolder.values) {
      yield _row(
        title: widget.labels.folder(folder),
        icon: folder.icon,
        depth: 0,
        selected: widget.custom == null && widget.folder == folder,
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
      depth: 0,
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
          selected: widget.custom?.id == folder.id,
          count: folder.unread,
          toggle: children.containsKey(folder.id) ? node : null,
          onTap: () => widget.onSelect(id, MailFolder.inbox, folder),
        );
        if (_expanded.contains(node)) yield* branch(folder.id, depth + 1);
      }
    }

    yield* branch(null, 1);
  }

  @override
  Widget build(BuildContext context) => Drawer(
    width: (MediaQuery.sizeOf(context).width * .89).clamp(0, 390).toDouble(),
    child: SafeArea(
      child: Column(
        children: [
          SizedBox(
            height: 66,
            child: ListView.builder(
              controller: _strip,
              padding: const EdgeInsets.symmetric(horizontal: 10),
              scrollDirection: Axis.horizontal,
              itemExtent: _extent,
              itemCount: widget.accounts.length + 1,
              itemBuilder: (_, index) => _accountButton(
                index == 0 ? null : widget.accounts[index - 1],
              ),
            ),
          ),
          if (_ready)
            _row(
              heading: true,
              title:
                  widget.accounts
                      .where((item) => item.id == widget.accountId)
                      .firstOrNull
                      ?.email ??
                  widget.labels.allAccounts,
              icon: widget.accountId == null
                  ? LucideIcons.layers
                  : LucideIcons.mail,
              toggle: _groupKey,
              onTap: () => _toggle(_groupKey),
            ),
          Expanded(
            child: ListView(
              key: ValueKey(_groupKey),
              padding: const EdgeInsets.fromLTRB(10, 4, 10, 12),
              children: [
                if (_failed)
                  TextButton(
                    onPressed: _refresh,
                    child: Text(widget.labels.retry),
                  ),
                if (_ready) ..._section(),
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
