const fr = {
	signInTitle: 'Votre courrier, partout',
	signInBody:
		'Connectez votre compte Microsoft. Vos mails restent chez Microsoft : Courly les affiche et en garde une copie dans ce navigateur.',
	signInMicrosoft: 'Se connecter avec Microsoft',
	signOut: 'Se déconnecter de ce navigateur',
	starting: 'Démarrage…',
	syncing: 'Synchronisation…',
	emptyFolder: 'Aucun message dans ce dossier.',
	noSelection: 'Sélectionnez un message pour le lire.',
	loadingMessage: 'Chargement du message…',
	remoteImagesBlocked: 'Les images distantes de ce message sont bloquées.',
	showImages: 'Afficher les images',
	to: 'À',
	cc: 'Cc',
	back: 'Retour',
	noSubject: '(Sans objet)',
	errorPrefix: 'Erreur',
	dismiss: 'Fermer',
	folderInbox: 'Boîte de réception',
	folderDrafts: 'Brouillons',
	folderSentitems: 'Éléments envoyés',
	folderArchive: 'Archive',
	folderJunkemail: 'Courrier indésirable',
	folderDeleteditems: 'Éléments supprimés'
};

type Messages = typeof fr;

const en: Messages = {
	signInTitle: 'Your mail, anywhere',
	signInBody:
		'Connect your Microsoft account. Your mail stays at Microsoft: Courly shows it and keeps a copy in this browser.',
	signInMicrosoft: 'Sign in with Microsoft',
	signOut: 'Sign out of this browser',
	starting: 'Starting…',
	syncing: 'Syncing…',
	emptyFolder: 'No messages in this folder.',
	noSelection: 'Select a message to read it.',
	loadingMessage: 'Loading message…',
	remoteImagesBlocked: 'Remote images in this message are blocked.',
	showImages: 'Show images',
	to: 'To',
	cc: 'Cc',
	back: 'Back',
	noSubject: '(No subject)',
	errorPrefix: 'Error',
	dismiss: 'Dismiss',
	folderInbox: 'Inbox',
	folderDrafts: 'Drafts',
	folderSentitems: 'Sent Items',
	folderArchive: 'Archive',
	folderJunkemail: 'Junk Email',
	folderDeleteditems: 'Deleted Items'
};

export const locale = typeof navigator !== 'undefined' && navigator.language.startsWith('fr') ? 'fr' : 'en';
export const t: Messages = locale === 'fr' ? fr : en;
