import { Dexie, type EntityTable } from 'dexie';
import type { FolderRole } from './graph';

/** The local copy of a mailbox, kept in this browser like the desktop cache. */

export type StoredFolder = {
	id: string;
	accountId: string;
	name: string;
	role: FolderRole | null;
	unread: number;
	total: number;
};

export type StoredMessage = {
	id: string;
	accountId: string;
	folderId: string;
	receivedAt: number;
	subject: string;
	fromName: string;
	fromAddress: string;
	preview: string;
	isRead: boolean;
	hasAttachments: boolean;
	flagged: boolean;
	conversationId: string;
};

export type StoredSync = { key: string; deltaLink: string };

export type MailDatabase = Dexie & {
	folders: EntityTable<StoredFolder, 'id'>;
	messages: EntityTable<StoredMessage, 'id'>;
	sync: EntityTable<StoredSync, 'key'>;
};

export function openMailDatabase(name = 'courly'): MailDatabase {
	const db = new Dexie(name) as MailDatabase;
	db.version(1).stores({
		folders: 'id, accountId',
		messages: 'id, accountId, [folderId+receivedAt]',
		sync: 'key'
	});
	return db;
}

export function syncKey(accountId: string, folderId: string): string {
	return `${accountId}:${folderId}`;
}
