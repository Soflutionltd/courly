import { blake3 } from '@noble/hashes/blake3.js';
import { bytesToHex } from '@noble/hashes/utils.js';
import { GraphError, graphFetch, graphJson, type GraphMessage, type TokenSource } from './graph';
import { t } from './i18n';

const subject = 'conversation-cards-v1';
type Page<T> = { value: T[]; '@odata.nextLink'?: string };
type Folder = { id: string; displayName: string; isHidden: boolean };
type Document = { id: string; subject: string; lastModifiedDateTime: string; '@odata.etag'?: string; body: { content: string } };
type Choice = [number, boolean];
export type Entries = Record<string, Choice>;
export type Member = GraphMessage & { internetMessageId?: string };

export function cardKey(member: Member) {
	return bytesToHex(blake3(new TextEncoder().encode(member.internetMessageId?.trim().replace(/^<(.*)>$/, '$1') || member.id)));
}

export function unpack(packed: string): Entries {
	if (packed.length > 2796204) throw new Error(t.cardSyncError);
	let parsed: { entries?: Entries };
	try {
		parsed = JSON.parse(atob(packed)) as { entries?: Entries };
	} catch (cause) {
		throw new Error(t.cardSyncError, { cause });
	}
	if (!parsed?.entries || typeof parsed.entries !== 'object' || Array.isArray(parsed.entries) ||
		Object.keys(parsed).length !== 1 || Object.keys(parsed.entries).length > 8192) throw new Error(t.cardSyncError);
	for (const [key, choice] of Object.entries(parsed.entries)) {
		if (!/^[a-f0-9]{64}$/.test(key) || !Array.isArray(choice) || choice.length !== 2 ||
			!Number.isSafeInteger(choice[0]) || choice[0] < 0 || choice[0] > 253402300799999 ||
			typeof choice[1] !== 'boolean') throw new Error(t.cardSyncError);
	}
	return parsed.entries;
}

async function pages<T>(token: TokenSource, path: string, text = false) {
	const rows: T[] = [];
	const visited = new Set<string>();
	const expected = '/v1.0' + path.split('?')[0];
	while (path) {
		if (visited.has(path)) throw new Error(t.pinPageRepeated);
		visited.add(path);
		const page: Page<T> = await graphJson(token, path, text ? { headers: { Prefer: 'outlook.body-content-type="text"' } } : {});
		rows.push(...page.value);
		path = page['@odata.nextLink'] ?? '';
		if (path) {
			const next = new URL(path);
			if (next.origin !== 'https://graph.microsoft.com' || next.pathname !== expected) throw new Error(t.pinPageInvalid);
		}
	}
	return rows;
}

export async function otherMessages(token: TokenSource, conversation: string, current: string) {
	const filter = "conversationId eq '" + conversation.replaceAll("'", "''") + "'";
	const rows = await pages<Member>(token, '/me/messages?$select=id,conversationId,from,receivedDateTime,internetMessageId,subject,isDraft&$top=100&$filter=' + encodeURIComponent(filter));
	return rows.filter(row => row.id !== current && row.conversationId === conversation && !row.isDraft)
		.sort((left, right) => (right.receivedDateTime ?? '').localeCompare(left.receivedDateTime ?? ''));
}

const jsonHeaders = { 'Content-Type': 'application/json' };

export async function cardState(token: TokenSource, change?: { key: string; open: boolean }, retries = 2): Promise<Entries> {
	const folders = await pages<Folder>(token, '/me/mailFolders?includeHiddenFolders=true&$select=id,displayName,isHidden&$top=250');
	let folder = folders.find(item => item.isHidden && item.displayName === 'Courly');
	if (!folder && !change) return {};
	if (!folder) {
		folder = await graphJson<Folder>(token, '/me/mailFolders', {
			method: 'POST', headers: jsonHeaders, body: JSON.stringify({ displayName: 'Courly', isHidden: true })
		});
		if (!folder.isHidden || folder.displayName !== 'Courly') throw new Error(t.cardSyncError);
	}
	const path = '/me/mailFolders/' + encodeURIComponent(folder.id) + '/messages';
	const docs = await pages<Document>(token, path + '?$select=id,subject,lastModifiedDateTime,body&$filter=subject%20eq%20%27' + subject + '%27', true);
	const matching = docs.filter(item => item.subject === subject).sort((a,b) => b.lastModifiedDateTime.localeCompare(a.lastModifiedDateTime));
	const latest = matching[0];
	const entries: Entries = {};
	for (const item of matching) {
		for (const [key, choice] of Object.entries(unpack(item.body.content))) {
			const previous = entries[key];
			if (!previous || previous[0] < choice[0] || (previous[0] === choice[0] && choice[1])) entries[key] = choice;
		}
	}
	if (change) {
		const { key, open } = change;
		if (!/^[a-f0-9]{64}$/.test(key)) throw new Error(t.cardSyncError);
		entries[key] = [Math.max(Date.now(), (entries[key]?.[0] ?? 0) + 1), open];
	}
	const keys = Object.keys(entries);
	if (keys.length > 8192) {
		keys.sort((a,b) => entries[a][0] - entries[b][0] || a.localeCompare(b));
		for (const key of keys.slice(0, keys.length - 8192)) delete entries[key];
	}
	if (!change) {
		if (matching.length < 2) return entries;
		const newest = unpack(latest.body.content);
		if (Object.keys(newest).length === Object.keys(entries).length && Object.entries(entries).every(([key, choice]) =>
			newest[key]?.[0] === choice[0] && newest[key]?.[1] === choice[1])) return entries;
	}
	const body = { contentType: 'text', content: btoa(JSON.stringify({ entries })) };
	if (latest) {
		const etag = latest['@odata.etag'];
		if (!etag) throw new Error(t.cardSyncError);
		try {
			await graphFetch(token, path + '/' + encodeURIComponent(latest.id), {
			method: 'PATCH', headers: { ...jsonHeaders, 'If-Match': etag }, body: JSON.stringify({ body })
			});
		} catch (error) {
			if (error instanceof GraphError && error.status === 412 && retries > 0) return cardState(token, change, retries - 1);
			throw error;
		}
	} else {
		await graphFetch(token, path, { method: 'POST', headers: jsonHeaders, body: JSON.stringify({ subject, body, isRead: true }) });
	}
	return entries;
}

// Match the native Exchange palette in label-colors.
const palette = new Map([
	['preset0', { background: '#e74c3c', foreground: '#ffffff' }],
	['preset1', { background: '#e67e22', foreground: '#ffffff' }],
	['preset2', { background: '#8b4513', foreground: '#ffffff' }],
	['preset3', { background: '#f1c40f', foreground: '#000000' }],
	['preset4', { background: '#2ecc71', foreground: '#ffffff' }],
	['preset5', { background: '#1abc9c', foreground: '#ffffff' }],
	['preset6', { background: '#808000', foreground: '#ffffff' }],
	['preset7', { background: '#3498db', foreground: '#ffffff' }],
	['preset8', { background: '#9b59b6', foreground: '#ffffff' }],
	['preset9', { background: '#c0392b', foreground: '#ffffff' }],
	['preset10', { background: '#708090', foreground: '#ffffff' }],
	['preset11', { background: '#4a5568', foreground: '#ffffff' }],
	['preset12', { background: '#95a5a6', foreground: '#000000' }],
	['preset13', { background: '#636e72', foreground: '#ffffff' }],
	['preset14', { background: '#2d3436', foreground: '#ffffff' }],
	['preset15', { background: '#8b0000', foreground: '#ffffff' }],
	['preset16', { background: '#d35400', foreground: '#ffffff' }],
	['preset17', { background: '#5d3a1a', foreground: '#ffffff' }],
	['preset18', { background: '#b8860b', foreground: '#ffffff' }],
	['preset19', { background: '#1e7e34', foreground: '#ffffff' }],
	['preset20', { background: '#0e6655', foreground: '#ffffff' }],
	['preset21', { background: '#556b2f', foreground: '#ffffff' }],
	['preset22', { background: '#1a5276', foreground: '#ffffff' }],
	['preset23', { background: '#6c3483', foreground: '#ffffff' }],
	['preset24', { background: '#922b21', foreground: '#ffffff' }],
]);

export async function categoryColors(token: TokenSource) {
	const categories = await pages<{displayName:string; color:string}>(token, '/me/outlook/masterCategories?$select=displayName,color');
	return new Map(categories.map(item => [item.displayName, palette.get(item.color.toLowerCase())]));
}

// Preserve unrelated categories even when different messages in a conversation differ.
export async function setCategory(token: TokenSource, selected: Member, name: string, applied: boolean) {
	const members = selected.conversationId ? await otherMessages(token, selected.conversationId, selected.id) : [];
	for (const id of new Set([selected.id, ...members.map(member => member.id)])) {
		const path = '/me/messages/' + encodeURIComponent(id);
		for (let attempt = 0; ; attempt++) {
			const row = await graphJson<Member & {'@odata.etag'?: string}>(token,path + '?$select=id,conversationId,categories');
			const revision = row['@odata.etag'];
			if (!revision || row.id !== id || !Array.isArray(row.categories) ||
				(selected.conversationId && row.conversationId !== selected.conversationId)) throw new Error(t.categoryError);
			const categories = new Set(row.categories);
			if (categories.has(name) === applied) break;
			if (applied) categories.add(name);
			else categories.delete(name);
			try {
				await graphFetch(token,path,{
					method:'PATCH', headers:{...jsonHeaders,'If-Match':revision}, body:JSON.stringify({categories:[...categories]})
				});
				break;
			} catch (error) {
				if (!(error instanceof GraphError) || error.status !== 412 || attempt >= 2) throw error;
			}
		}
	}
}
