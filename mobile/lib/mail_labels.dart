import 'package:courly_mobile/mail_folders.dart';
import 'package:courly_mobile/src/rust/api/mailbox.dart';

class MailLabels {
  const MailLabels(String language) : _fr = language == 'fr';

  final bool _fr;
  String get syncUnconfirmed => _fr
      ? 'La mise à jour des mails n’a pas encore été confirmée.'
      : 'Mail refresh has not yet been confirmed.';
  String syncIncomplete(String accounts) => _fr
      ? 'Synchronisation incomplète pour $accounts. Certains mails peuvent manquer.'
      : 'Sync incomplete for $accounts. Some messages may be missing.';
  String get pinnedGroup => _fr ? 'Épinglés' : 'Pinned';
  String get today => _fr ? 'Aujourd’hui' : 'Today';
  String get yesterday => _fr ? 'Hier' : 'Yesterday';
  String get earlier => _fr ? 'Plus anciens' : 'Earlier';
  String get pin => _fr ? 'Épingler' : 'Pin';
  String get unpin => _fr ? 'Désépingler' : 'Unpin';
  String get pinned => _fr ? 'Conversation épinglée' : 'Pinned conversation';
  String get trash => _fr ? 'Corbeille' : 'Trash';
  String get trashed => _fr
      ? 'Conversation placée dans la corbeille'
      : 'Conversation moved to Trash';
  String get undo => _fr ? 'Annuler' : 'Undo';
  String actionFailed(Object error) =>
      _fr ? 'Échec de l’action : $error' : 'Action failed: $error';
  String get chime => _fr ? 'Son Plume' : 'Plume sound';
  String get foreground => _fr
      ? 'À la réception, quand la boîte est ouverte'
      : 'On arrival while viewing the inbox';
  String get soundError => _fr ? 'Son indisponible' : 'Sound unavailable';
  String get open => _fr ? 'Ouvrir' : 'Open';
  String get newMail => _fr ? 'Nouveau message' : 'New mail';
  String get sendFrom => _fr ? 'Envoyer depuis' : 'Send from';
  String get allAccounts => _fr ? 'Tous les comptes' : 'All accounts';
  String get customFolders => _fr ? 'Dossiers' : 'Folders';
  String get saveFailed => _fr
      ? 'Impossible de mémoriser les réglages du menu.'
      : 'Could not save menu preferences.';
  String get expand => _fr ? 'Déplier' : 'Expand';
  String get collapse => _fr ? 'Replier' : 'Collapse';
  String countLabel(int count, bool total) {
    if (total) {
      return _fr ? 'Messages au total, $count' : 'Total messages, $count';
    }
    return _fr ? 'Messages non lus, $count' : 'Unread messages, $count';
  }

  String get customize => _fr ? 'Personnaliser l’icône' : 'Customize icon';
  List<String> get accountSymbols => _fr
      ? const [
          'Initiales',
          'Maison',
          'Travail',
          'Bâtiment',
          'Cœur',
          'Voyage',
          'Étoile',
        ]
      : const [
          'Initials',
          'Home',
          'Work',
          'Building',
          'Heart',
          'Travel',
          'Star',
        ];
  String get all => _fr ? 'Toutes les boîtes' : 'All mailboxes';
  String get settings => _fr ? 'Réglages' : 'Settings';
  String get noAccount => _fr ? 'Aucun compte' : 'No accounts';
  String get addAccountHint => _fr
      ? 'Ajoutez votre adresse Outlook, Gmail, Exchange, iCloud ou autre.'
      : 'Add your Outlook, Gmail, Exchange, iCloud or other email address.';
  String get addAccount => _fr ? 'Ajouter un compte' : 'Add account';
  String get back => _fr ? 'Retour' : 'Back';
  String get results => _fr ? 'Résultats' : 'Results';
  String get search => _fr ? 'Rechercher' : 'Search';
  String get scope =>
      _fr ? 'Choisir la boîte où rechercher' : 'Choose which mailbox to search';
  String get clear => _fr ? 'Effacer' : 'Clear';
  String get retry =>
      _fr ? 'Actualisation impossible. Réessayer' : 'Refresh failed. Retry';
  String get more => _fr ? 'Afficher plus' : 'Show more';
  String get loadFailed =>
      _fr ? 'Impossible de charger les messages.' : 'Unable to load messages.';
  String get empty => _fr ? 'Aucun résultat' : 'No results';
  String get emptyFolder => _fr ? 'Aucune conversation' : 'No conversations';
  String get folders => _fr ? 'Boîtes aux lettres' : 'Mailboxes';
  String get newMessage => _fr ? 'Nouveau message' : 'New message';
  String folder(MailFolder folder) => _fr
      ? folder.label
      : switch (folder) {
          MailFolder.inbox => 'Inbox',
          MailFolder.sent => 'Sent',
          MailFolder.drafts => 'Drafts',
          MailFolder.outbox => 'Outbox',
          MailFolder.starred => 'Starred',
          MailFolder.snoozed => 'Snoozed',
          MailFolder.allMail => 'All Mail',
          MailFolder.archive => 'Archive',
          MailFolder.trash => 'Trash',
          MailFolder.spam => 'Junk',
        };
}
