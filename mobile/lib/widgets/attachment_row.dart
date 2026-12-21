import 'package:courly_mobile/src/rust/api/thread.dart';
import 'package:flutter/foundation.dart'
    show TargetPlatform, defaultTargetPlatform;
import 'package:flutter/services.dart' show MethodChannel;
import 'package:lucide_icons_flutter/lucide_icons.dart';
import 'package:material_ui/material_ui.dart';

class AttachmentStrip extends StatelessWidget {
  const AttachmentStrip({
    super.key,
    required this.accountId,
    required this.files,
  });
  final String accountId;
  final List<AttachmentView> files;

  @override
  Widget build(BuildContext context) {
    final ios = defaultTargetPlatform == TargetPlatform.iOS;
    final rows = [
      for (final file in files)
        AttachmentRow(
          key: ValueKey((file.messageId, file.id)),
          accountId: accountId,
          file: file,
        ),
    ];
    if (!ios) return Column(children: rows);
    return SingleChildScrollView(
      scrollDirection: Axis.horizontal,
      padding: const EdgeInsets.fromLTRB(14, 0, 14, 8),
      child: Row(
        children: [
          for (final row in rows)
            Padding(padding: const EdgeInsets.only(right: 8), child: row),
          if (files.length > 1)
            AttachmentRow.all(
              accountId: accountId,
              files: files,
              key: ValueKey(files.first.messageId),
            ),
        ],
      ),
    );
  }
}

class AttachmentRow extends StatefulWidget {
  const AttachmentRow({
    super.key,
    required this.accountId,
    required AttachmentView this.file,
  }) : files = null;
  const AttachmentRow.all({
    super.key,
    required this.accountId,
    required List<AttachmentView> this.files,
  }) : file = null;
  final List<AttachmentView>? files;

  final String accountId;
  final AttachmentView? file;

  @override
  State<AttachmentRow> createState() => _AttachmentRowState();
}

class _AttachmentRowState extends State<AttachmentRow> {
  // The native viewer presents one picker or preview at a time across all cards.
  static final _viewerBusy = ValueNotifier(false);
  bool _busy = false;

  String _text(String english, String french) =>
      View.of(context).platformDispatcher.locale.languageCode == 'fr'
      ? french
      : english;

  Future<void> _open(String action) async {
    if (!mounted || _viewerBusy.value) return;
    _viewerBusy.value = true;
    final files = widget.files ?? [widget.file!];
    final pending = <Map<String, String>>[];
    const viewer = MethodChannel('courly/attachmentViewer');
    setState(() => _busy = true);
    try {
      for (final file in files) {
        final path = await fetchAttachment(
          accountId: widget.accountId,
          messageId: file.messageId,
          attachmentId: file.id,
        );
        pending.add({
          'path': path,
          'filename': file.filename,
          'mime': file.mimeType,
        });
        if (!mounted || ModalRoute.of(context)?.isCurrent == false) return;
      }
      final payload = pending.toList();
      pending.clear();
      await viewer.invokeMethod<void>(
        action,
        payload.length == 1 ? payload.single : payload,
      );
    } catch (error) {
      if (!mounted || ModalRoute.of(context)?.isCurrent == false) return;
      ScaffoldMessenger.of(context).showSnackBar(
        SnackBar(
          content: Text(
            widget.files != null
                ? _text(
                    'Could not download all attachments.',
                    'Impossible de télécharger toutes les pièces jointes.',
                  )
                : _text(
                    'Could not access this attachment.',
                    'Impossible d’accéder à cette pièce jointe.',
                  ),
          ),
          action: SnackBarAction(
            label: _text('Retry', 'Réessayer'),
            onPressed: () {
              if (mounted) _open(action);
            },
          ),
        ),
      );
    } finally {
      _viewerBusy.value = false;
      if (mounted) setState(() => _busy = false);
      for (final item in pending) {
        await viewer.invokeMethod<void>('discard', {'path': item['path']});
      }
    }
  }

  @override
  Widget build(BuildContext context) => ValueListenableBuilder<bool>(
    valueListenable: _viewerBusy,
    builder: (context, busy, child) =>
        AbsorbPointer(absorbing: busy, child: child),
    child: _content(context),
  );

  Widget _content(BuildContext context) {
    final theme = Theme.of(context);
    final file = widget.file;
    final ios = defaultTargetPlatform == TargetPlatform.iOS;
    final colors = theme.colorScheme;
    const loader = SizedBox.square(
      dimension: 16,
      child: CircularProgressIndicator(strokeWidth: 2),
    );
    final radius = BorderRadius.circular(11);
    if (file == null) {
      return Material(
        color: colors.primary.withValues(alpha: 0.08),
        borderRadius: radius,
        child: InkWell(
          borderRadius: radius,
          onTap: _busy ? null : () => _open('save'),
          child: Container(
            constraints: const BoxConstraints(minHeight: 44),
            padding: const EdgeInsets.symmetric(horizontal: 14),
            child: Row(
              children: [
                if (_busy)
                  loader
                else
                  Icon(LucideIcons.download, size: 16, color: colors.primary),
                const SizedBox(width: 8),
                Text(
                  _text('Download all', 'Tout télécharger'),
                  style: theme.textTheme.labelLarge?.copyWith(
                    color: colors.primary,
                  ),
                ),
              ],
            ),
          ),
        ),
      );
    }
    final bytes = file.size?.toInt();
    final extension = file.filename.split('.').last;
    final metadata = [
      if (file.filename.contains('.') &&
          extension.isNotEmpty &&
          extension.length <= 8)
        extension.toUpperCase(),
      if (bytes != null) _size(bytes),
    ].join(' · ');
    final details = Row(
      children: [
        if (_busy)
          loader
        else
          Icon(LucideIcons.fileText, size: 18, color: colors.primary),
        const SizedBox(width: 8),
        Expanded(
          child: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Text(
                file.filename.isEmpty
                    ? _text('(unnamed)', '(sans nom)')
                    : file.filename,
                maxLines: 1,
                overflow: TextOverflow.ellipsis,
                style: theme.textTheme.bodyMedium?.copyWith(
                  fontSize: 13,
                  fontWeight: FontWeight.w500,
                ),
              ),
              if (metadata.isNotEmpty)
                Text(
                  metadata,
                  maxLines: 1,
                  overflow: TextOverflow.ellipsis,
                  style: theme.textTheme.bodySmall?.copyWith(
                    fontSize: 11,
                    color: colors.onSurfaceVariant,
                  ),
                ),
            ],
          ),
        ),
      ],
    );
    if (!ios) {
      return Padding(
        padding: const EdgeInsets.fromLTRB(14, 0, 14, 8),
        child: details,
      );
    }
    return Material(
      color: colors.onSurface.withValues(alpha: 0.05),
      borderRadius: radius,
      child: SizedBox(
        width: 210,
        child: Row(
          children: [
            Expanded(
              child: InkWell(
                borderRadius: radius,
                onTap: _busy ? null : () => _open('preview'),
                child: Container(
                  constraints: const BoxConstraints(minHeight: 44),
                  padding: const EdgeInsets.only(left: 10),
                  child: details,
                ),
              ),
            ),
            SizedBox.square(
              dimension: 44,
              child: PopupMenuButton<String>(
                enabled: !_busy,

                icon: Icon(
                  LucideIcons.ellipsis,
                  size: 17,
                  color: colors.onSurfaceVariant,
                ),
                tooltip: _text(
                  'Attachment options',
                  'Options de la pièce jointe',
                ),
                onSelected: _open,
                itemBuilder: (_) => [
                  PopupMenuItem(
                    value: 'save',
                    child: Text(
                      _text('Save to Files', 'Enregistrer dans Fichiers'),
                    ),
                  ),
                  PopupMenuItem(
                    value: 'share',
                    child: Text(_text('Share', 'Partager')),
                  ),
                ],
              ),
            ),
          ],
        ),
      ),
    );
  }

  String _size(int bytes) {
    if (bytes < 1024) return '$bytes ${_text('B', 'o')}';
    if (bytes < 1024 * 1024) {
      return '${(bytes / 1024).round()} ${_text('KB', 'Ko')}';
    }
    final megabytes = (bytes / (1024 * 1024)).toStringAsFixed(1);
    return _text('$megabytes MB', "${megabytes.replaceFirst('.', ',')} Mo");
  }
}
