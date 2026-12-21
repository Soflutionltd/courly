import { graphToken, type MailAccount } from './auth';
import { folderWithPins, readPins } from './pins';
import type { MailDatabase, StoredMessage } from './store';
import { syncFolderMessages, syncFolders } from './sync';

export type DirectoryEntry = { id: string; email: string; subject: string };

export function linkedAccounts(primary: MailAccount[], entries: DirectoryEntry[]): MailAccount[] {
	const known = new Set(primary.map(owner => owner.mailboxId));
	const accounts = [...primary];
	for (const entry of entries) {
		if (known.has(entry.subject)) continue;
		known.add(entry.subject);
		accounts.push({ id: 'vault:' + entry.id, vaultId: entry.id, mailboxId: entry.subject, username: entry.email });
	}
	return accounts;
}

export async function listMailboxes(primary: MailAccount[]) {
	const response = await fetch('/api/courly/mailboxes', {
		method: 'POST', headers: { 'Content-Type':'application/json' }, body: '{}', redirect: 'error', cache:'no-store'
	});
	if (!response.ok) throw new Error('Directory unavailable');
	const directory = await response.json() as {owner: string; mailboxes: DirectoryEntry[]};
	if (directory.owner !== primary[0]?.username) throw new Error('Session changed');
	return linkedAccounts(primary,directory.mailboxes);
}

export type InboxSnapshot = { messages: StoredMessage[]; pins: StoredMessage[] };
export async function readInbox(account: MailAccount, db: MailDatabase, refresh: boolean): Promise<InboxSnapshot> {
	const id = account.mailboxId;
	const token = () => graphToken(account);
	if (refresh) await syncFolders(db,token,id);
	const folder = (await db.folders.where('accountId').equals(id).toArray()).find(row => row.role === 'inbox');
	if (!folder) throw new Error('Inbox unavailable');
	await syncFolderMessages(db,token,id,folder.id);
	const rows = await db.messages.where('[folderId+receivedAt]').between([folder.id,-Infinity],[folder.id,Infinity]).reverse().limit(500).toArray();
	const pins = await readPins(token,id);
	return {messages: folderWithPins(rows,pins,id,folder.id),pins};
}
