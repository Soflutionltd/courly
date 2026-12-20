import 'package:courly_mobile/src/rust/api/mailbox.dart';
import 'package:lucide_icons_flutter/lucide_icons.dart';
import 'package:material_ui/material_ui.dart';

/// How the phone names and draws each system folder.
extension MailFolderLook on MailFolder {
  String get label => switch (this) {
    MailFolder.inbox => 'Boîte de réception',
    MailFolder.sent => 'Éléments envoyés',
    MailFolder.drafts => 'Brouillons',
    MailFolder.outbox => 'Boîte d’envoi',
    MailFolder.starred => 'Suivi',
    MailFolder.snoozed => 'En attente',
    MailFolder.allMail => 'Tous les messages',
    MailFolder.archive => 'Archives',
    MailFolder.trash => 'Corbeille',
    MailFolder.spam => 'Courrier indésirable',
  };

  IconData get icon => switch (this) {
    MailFolder.inbox => LucideIcons.inbox,
    MailFolder.sent => LucideIcons.send,
    MailFolder.drafts => LucideIcons.filePen,
    MailFolder.outbox => LucideIcons.sendHorizontal,
    MailFolder.starred => LucideIcons.star,
    MailFolder.snoozed => LucideIcons.clock,
    MailFolder.allMail => LucideIcons.mails,
    MailFolder.archive => LucideIcons.archive,
    MailFolder.trash => LucideIcons.trash2,
    MailFolder.spam => LucideIcons.shieldAlert,
  };

  /// Whether conversations can be archived or deleted from this folder.
  /// The engine files a conversation out of the inbox only: elsewhere the
  /// row would stay in the list after the action.
  bool get canFile => this == MailFolder.inbox;
}
