import 'package:courly_mobile/mail_folders.dart';
import 'package:courly_mobile/src/rust/api/mailbox.dart';

class MailLabels {
  const MailLabels(String language) : _fr = language == 'fr';

  final bool _fr;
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
  String get boxes => _fr ? 'Boîtes' : 'Mailboxes';
  String get all => _fr ? 'Toutes les boîtes' : 'All mailboxes';
  String get settings => _fr ? 'Réglages des comptes' : 'Account settings';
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
          MailFolder.archive => 'Archive',
          MailFolder.trash => 'Trash',
          MailFolder.spam => 'Junk',
        };
}
