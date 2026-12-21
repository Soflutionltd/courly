import 'package:courly_mobile/src/rust/api/thread.dart';
import 'package:flutter/foundation.dart'
    show TargetPlatform, defaultTargetPlatform;
import 'package:flutter/services.dart' show MethodChannel;
import 'package:lucide_icons_flutter/lucide_icons.dart';
import 'package:material_ui/material_ui.dart';

class AttachmentRow extends StatefulWidget {
  const AttachmentRow({super.key, required this.accountId, required this.file});

  final String accountId;
  final AttachmentView file;

  @override
  State<AttachmentRow> createState() => _AttachmentRowState();
}

class _AttachmentRowState extends State<AttachmentRow> {
  bool _busy = false;

  String _text(String english, String french) =>
      View.of(context).platformDispatcher.locale.languageCode == 'fr'
      ? french
      : english;

  Future<void> _open(String action) async {
    if (_busy) return;
    final file = widget.file;
    setState(() => _busy = true);
    try {
      final path = await fetchAttachment(
        accountId: widget.accountId,
        messageId: file.messageId,
        attachmentId: file.id,
      );
      const viewer = MethodChannel('courly/attachmentViewer');
      if (!mounted || ModalRoute.of(context)?.isCurrent == false) {
        await viewer.invokeMethod<void>('discard', {'path': path});
        return;
      }
      await viewer.invokeMethod<void>(action, {
        'path': path,
        'filename': file.filename,
        'mime': file.mimeType,
      });
    } catch (error) {
      if (!mounted || ModalRoute.of(context)?.isCurrent == false) return;
      ScaffoldMessenger.of(context).showSnackBar(
        SnackBar(
          content: Text(
            _text(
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
      if (mounted) setState(() => _busy = false);
    }
  }

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final file = widget.file;
    final bytes = file.size?.toInt();
    final details = Row(
      children: [
        if (_busy)
          const SizedBox.square(
            dimension: 16,
            child: CircularProgressIndicator(strokeWidth: 2),
          )
        else
          Icon(
            LucideIcons.file,
            size: 16,
            color: theme.colorScheme.onSurfaceVariant,
          ),
        const SizedBox(width: 8),
        Flexible(
          child: Text(
            file.filename.isEmpty
                ? _text('(unnamed)', '(sans nom)')
                : file.filename,
            maxLines: 1,
            overflow: TextOverflow.ellipsis,
            style: theme.textTheme.bodyMedium,
          ),
        ),
        if (bytes != null) ...[
          const SizedBox(width: 8),
          Text(_size(bytes), style: theme.textTheme.bodySmall),
        ],
      ],
    );
    if (defaultTargetPlatform != TargetPlatform.iOS) {
      return Padding(
        padding: const EdgeInsets.fromLTRB(14, 0, 14, 8),
        child: details,
      );
    }
    return Row(
      children: [
        Expanded(
          child: InkWell(
            onTap: _busy ? null : () => _open('preview'),
            child: Padding(
              padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 14),
              child: details,
            ),
          ),
        ),
        PopupMenuButton<String>(
          enabled: !_busy,
          icon: const Icon(LucideIcons.ellipsis),
          tooltip: _text('Attachment options', 'Options de la pièce jointe'),
          onSelected: _open,
          itemBuilder: (_) => [
            PopupMenuItem(
              value: 'save',
              child: Text(_text('Save to Files', 'Enregistrer dans Fichiers')),
            ),
            PopupMenuItem(
              value: 'share',
              child: Text(_text('Share', 'Partager')),
            ),
          ],
        ),
      ],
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
