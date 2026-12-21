import {
	FOLDER_ROLES,
	GraphError,
	listTopFolders,
	messageDeltaPage,
	wellKnownFolderIds,
	type GraphMessage,
	type TokenSource
} from './graph';
import { syncKey, type MailDatabase, type StoredFolder, type StoredMessage } from './store';

/** How far back a folder's first sync reaches. */
export const FIRST_SYNC_DAYS = 90;
const DAY_MS = 24 * 60 * 60 * 1000;

function roleRank(folder: StoredFolder): number {
	return folder.role ? FOLDER_ROLES.indexOf(folder.role) : FOLDER_ROLES.length;
}

/** Well-known folders first, in the desktop's order, then the rest by name. */
export function sortFolders(folders: StoredFolder[]): StoredFolder[] {
	return [...folders].sort(
		(a, b) => roleRank(a) - roleRank(b) || a.name.localeCompare(b.name, undefined, { sensitivity: 'base' })
	);
}

export async function syncFolders(db: MailDatabase, token: TokenSource, accountId: string): Promise<void> {
	// One after the other: Exchange runs few requests at once per mailbox.
	const folders = await listTopFolders(token);
	const roles = await wellKnownFolderIds(token);
	const stored: StoredFolder[] = folders.map((folder) => ({
		id: folder.id,
		accountId,
		name: folder.displayName,
		role: roles.get(folder.id) ?? null,
		unread: folder.unreadItemCount,
		total: folder.totalItemCount
	}));
	const keep = new Set(stored.map((folder) => folder.id));
	await db.transaction('rw', db.folders, db.messages, db.sync, async () => {
		const gone = (await db.folders.where('accountId').equals(accountId).primaryKeys()).filter(
			(id) => !keep.has(id)
		);
		for (const folderId of gone) {
			await db.messages.where('[folderId+receivedAt]').between([folderId, -Infinity], [folderId, Infinity]).delete();
			await db.sync.delete(syncKey(accountId, folderId));
		}
		await db.folders.bulkDelete(gone);
		await db.folders.bulkPut(stored);
	});
}

/**
 * Applies one delta item to what is stored. Delta can send only the fields
 * that changed, so a known message keeps every field the item leaves out.
 */
export function mergeMessage(
	existing: StoredMessage | undefined,
	item: GraphMessage,
	accountId: string,
	folderId: string
): StoredMessage {
	const from = item.from?.emailAddress;
	return {
		id: item.id,
		accountId,
		folderId,
		receivedAt:
			item.receivedDateTime !== undefined ? Date.parse(item.receivedDateTime) : (existing?.receivedAt ?? 0),
		subject: item.subject !== undefined ? (item.subject ?? '') : (existing?.subject ?? ''),
		fromName: from ? (from.name ?? from.address ?? '') : (existing?.fromName ?? ''),
		fromAddress: from ? (from.address ?? '') : (existing?.fromAddress ?? ''),
		preview: item.bodyPreview ?? existing?.preview ?? '',
		isRead: item.isRead ?? existing?.isRead ?? false,
		hasAttachments: item.hasAttachments ?? existing?.hasAttachments ?? false,
		flagged: item.flag?.flagStatus !== undefined ? item.flag.flagStatus === 'flagged' : (existing?.flagged ?? false),
		categories: item.categories ?? existing?.categories,
		conversationId: item.conversationId ?? existing?.conversationId ?? ''
	};
}

async function applyDeltaItems(
	db: MailDatabase,
	items: GraphMessage[],
	accountId: string,
	folderId: string
): Promise<void> {
	const removed = items.filter((item) => item['@removed']).map((item) => item.id);
	const changed = items.filter((item) => !item['@removed']);
	await db.transaction('rw', db.messages, async () => {
		const existing = await db.messages.bulkGet(changed.map((item) => item.id));
		await db.messages.bulkPut(
			changed.map((item, index) => mergeMessage(existing[index], item, accountId, folderId))
		);
		await db.messages.bulkDelete(removed);
	});
}

/**
 * Brings one folder's local copy up to date. Pages are stored as they
 * arrive, so the list fills in while a first sync is still running.
 */
export async function syncFolderMessages(
	db: MailDatabase,
	token: TokenSource,
	accountId: string,
	folderId: string,
	now = new Date(),
	restarted = false
): Promise<void> {
	const key = syncKey(accountId, folderId);
	const since = new Date(now.getTime() - FIRST_SYNC_DAYS * DAY_MS);
	const saved = await db.sync.get(key);
	let link = saved?.deltaLink;
	let upgrade = !!link && !saved?.categories;
	try {
		for (;;) {
			const page = await messageDeltaPage(token, folderId, link, since);
			await applyDeltaItems(db, page.messages, accountId, folderId);
			if (page.deltaLink) {
				// Drain the old cursor before requesting a fresh projection including categories.
				if (upgrade) {
					upgrade = false;
					link = undefined;
					continue;
				}
				await db.sync.put({ key, deltaLink: page.deltaLink, categories: true });
				return;
			}
			if (!page.next) throw new Error('Microsoft Graph ended a delta without a delta link');
			link = page.next;
		}
	} catch (error) {
		// An expired delta link answers 410: start that folder over.
		if (!restarted && error instanceof GraphError && error.status === 410) {
			await db.sync.delete(key);
			await db.messages.where('[folderId+receivedAt]').between([folderId, -Infinity], [folderId, Infinity]).delete();
			return syncFolderMessages(db, token, accountId, folderId, now, true);
		}
		throw error;
	}
}
