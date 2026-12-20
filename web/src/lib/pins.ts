import { t } from './i18n';
import { graphFetch, graphJson, MESSAGE_FIELDS, type GraphFoundMessage, type TokenSource } from './graph';
import type { StoredMessage } from './store';
import { mergeMessage } from './sync';

// Match conduit-graph's Outlook markers. The follow-up flag is independent.
const FILTER = "singleValueExtendedProperties/any(ep: ep/id eq 'SystemTime 0x0F01' and cast(ep/value, Edm.DateTimeOffset) ge 4000-01-01T00:00:00Z)";
type Page = { value: GraphFoundMessage[]; '@odata.nextLink'?: string };
type Identity = Pick<StoredMessage, 'id' | 'conversationId' | 'accountId'>;

async function queryMessages(token: TokenSource, fields: string, filter: string) {
	let path: string | undefined = `/me/messages?$select=${fields}&$top=100&$filter=${encodeURIComponent(filter)}`;
	const visited = new Set<string>();
	const messages: GraphFoundMessage[] = [];
	while (path) {
		if (visited.has(path)) throw new Error(t.pinPageRepeated);
		visited.add(path);
		const page: Page = await graphJson<Page>(token, path);
		messages.push(...page.value);
		path = page['@odata.nextLink'];
		if (path) {
			const next = new URL(path);
			if (next.origin !== 'https://graph.microsoft.com' || next.pathname !== '/v1.0/me/messages') {
				throw new Error(t.pinPageInvalid);
			}
		}
	}
	return messages;
}

export async function readPins(token: TokenSource, accountId: string): Promise<StoredMessage[]> {
	const items = await queryMessages(token, `id,${MESSAGE_FIELDS},parentFolderId`, FILTER);
	return items.map(item => mergeMessage(undefined, item, accountId, item.parentFolderId ?? ''));
}

export async function writePin(token: TokenSource, message: Identity, pinned: boolean) {
	const ids = new Set([message.id]);
	if (message.conversationId) {
		const filter = `conversationId eq '${message.conversationId.replaceAll("'", "''")}'`;
		const members = await queryMessages(token, 'id,conversationId', filter);
		for (const member of members) {
			if (member.conversationId === message.conversationId) ids.add(member.id);
		}
	}
	const value = pinned ? '4500-09-01T00:00:00Z' : new Date().toISOString().slice(0, 19) + 'Z';
	const body = JSON.stringify({
		singleValueExtendedProperties: ['SystemTime 0x0F01', 'SystemTime 0x0F02'].map(id => ({ id, value }))
	});
	let written = 0;
	for (const id of ids) {
		try {
			await graphFetch(token, `/me/messages/${encodeURIComponent(id)}`, {
				method: 'PATCH', headers: { 'Content-Type': 'application/json' }, body
			});
			written++;
		} catch (error) {
			if (written) throw new Error(t.pinIncomplete, { cause: error });
			throw error;
		}
	}
}

export function pinKey(message: Identity) {
	return JSON.stringify([message.accountId, message.conversationId || null, message.conversationId ? null : message.id]);
}

/** A pinned conversation may be older than the local sync window. */
export function folderWithPins(rows: StoredMessage[], pins: StoredMessage[], accountId: string, folderId: string, opened?: StoredMessage) {
	const keys = new Set(pins.map(pinKey));
	const byId = new Map<string, StoredMessage>();
	for (const row of [...(opened ? [opened] : []), ...pins, ...rows]) {
		if (row.accountId === accountId && row.folderId === folderId) byId.set(row.id, row);
	}
	return [...byId.values()].sort((left, right) =>
		Number(keys.has(pinKey(right))) - Number(keys.has(pinKey(left))) || right.receivedAt - left.receivedAt
	);
}
