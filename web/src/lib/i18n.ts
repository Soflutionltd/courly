const fr = {
	signInTitle: 'Votre courrier, partout',
	signInBody:
		'Connectez votre compte Microsoft. Vos mails restent chez Microsoft : Courly les affiche et en garde une copie dans ce navigateur. Courly conserve, chiffrée, la clé qui vous évite de vous reconnecter chaque jour, jamais vos mails.',
	signInMicrosoft: 'Se connecter avec Microsoft',
	signOut: 'Se déconnecter de ce navigateur',
	starting: 'Démarrage…',
	syncing: 'Synchronisation…',
	emptyFolder: 'Aucun message dans ce dossier.',
	noSelection: 'Sélectionnez un message pour le lire.',
	loadingMessage: 'Chargement du message…',
	remoteImagesBlocked: 'Les images distantes de ce message sont bloquées.',
	showImages: 'Afficher les images',
	linkOpens: (target: string) => `Attention : ouvre ${target}`,
	warningLookalike: (domain: string, resembles: string) =>
		`Attention : ce message vient de ${domain}, qui ressemble à votre domaine ${resembles} sans être le même.`,
	warningNameAddress: (shown: string, actual: string) =>
		`Attention : le nom de l'expéditeur affiche ${shown}, mais le message vient de ${actual}.`,
	warningUnverified: (domain: string) =>
		`Le serveur de messagerie n'a pas pu vérifier que ce message vient bien de ${domain}.`,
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
		'Connect your Microsoft account. Your mail stays at Microsoft: Courly shows it and keeps a copy in this browser. Courly keeps, encrypted, the key that saves you from signing in every day, never your mail.',
	signInMicrosoft: 'Sign in with Microsoft',
	signOut: 'Sign out of this browser',
	starting: 'Starting…',
	syncing: 'Syncing…',
	emptyFolder: 'No messages in this folder.',
	noSelection: 'Select a message to read it.',
	loadingMessage: 'Loading message…',
	remoteImagesBlocked: 'Remote images in this message are blocked.',
	showImages: 'Show images',
	linkOpens: (target: string) => `Careful: opens ${target}`,
	warningLookalike: (domain: string, resembles: string) =>
		`Careful: this message comes from ${domain}, which looks like your domain ${resembles} but is not the same.`,
	warningNameAddress: (shown: string, actual: string) =>
		`Careful: the sender's name shows ${shown}, but the message comes from ${actual}.`,
	warningUnverified: (domain: string) =>
		`The mail server could not verify that this message really comes from ${domain}.`,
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
