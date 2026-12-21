import 'fake-indexeddb/auto';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { GraphMessage } from './graph';
import { openMailDatabase, type StoredFolder } from './store';
import { mergeMessage, sortFolders, syncFolderMessages } from './sync';

const ACCOUNT = 'account-1';
const FOLDER = 'folder-inbox';

function graphPage(value: GraphMessage[], links: { next?: string; delta?: string }): Response {
	return new Response(
		JSON.stringify({ value, '@odata.nextLink': links.next, '@odata.deltaLink': links.delta }),
		{ status: 200, headers: { 'Content-Type': 'application/json' } }
	);
}

const token = () => Promise.resolve('token');

afterEach(() => {
	vi.unstubAllGlobals();
});

describe('mergeMessage', () => {
	it('keeps the fields a delta item leaves out', () => {
		const first = mergeMessage(
			undefined,
			{
				id: 'm1',
				subject: 'Devis',
				from: { emailAddress: { name: 'Alice', address: 'alice@example.com' } },
				receivedDateTime: '2026-11-20T10:00:00Z',
				isRead: false,
				bodyPreview: 'Bonjour'
			},
			ACCOUNT,
			FOLDER
		);
		const updated = mergeMessage(first, { id: 'm1', isRead: true }, ACCOUNT, FOLDER);
		expect(updated).toEqual({ ...first, isRead: true });
	});

	it('treats a null subject as empty', () => {
		expect(mergeMessage(undefined, { id: 'm2', subject: null }, ACCOUNT, FOLDER).subject).toBe('');
	});
});

describe('sortFolders', () => {
	it('puts well-known folders first, in order, then the rest by name', () => {
		const folder = (id: string, role: StoredFolder['role']): StoredFolder => ({
			id,
			accountId: ACCOUNT,
			name: id,
			role,
			unread: 0,
			total: 0
		});
		const sorted = sortFolders([
			folder('zeta', null),
			folder('trash', 'deleteditems'),
			folder('Alpha', null),
			folder('inbox', 'inbox')
		]);
		expect(sorted.map((entry) => entry.id)).toEqual(['inbox', 'trash', 'Alpha', 'zeta']);
	});
});

describe('syncFolderMessages', () => {
	it('stores every page, applies removals and keeps the delta link', async () => {
		const db = openMailDatabase(`test-${crypto.randomUUID()}`);
		const fetchMock = vi
			.fn<typeof fetch>()
			.mockResolvedValueOnce(
				graphPage([{ id: 'a', subject: 'A', receivedDateTime: '2026-11-01T00:00:00Z' }], { next: 'https://graph.microsoft.com/v1.0/next' })
			)
			.mockResolvedValueOnce(
				graphPage([{ id: 'b', subject: 'B', receivedDateTime: '2026-11-02T00:00:00Z' }], { delta: 'https://graph.microsoft.com/v1.0/delta1' })
			)
			.mockResolvedValueOnce(
				graphPage([{ id: 'a', '@removed': { reason: 'deleted' } }], { delta: 'https://graph.microsoft.com/v1.0/delta2' })
			);
		vi.stubGlobal('fetch', fetchMock);

		await syncFolderMessages(db, token, ACCOUNT, FOLDER);
		expect((await db.messages.toArray()).map((message) => message.id).sort()).toEqual(['a', 'b']);

		await syncFolderMessages(db, token, ACCOUNT, FOLDER);
		expect(fetchMock.mock.calls[2]?.[0]).toBe('https://graph.microsoft.com/v1.0/delta1');
		expect((await db.messages.toArray()).map((message) => message.id)).toEqual(['b']);
		expect((await db.sync.toArray())[0]?.deltaLink).toBe('https://graph.microsoft.com/v1.0/delta2');
	});

	it('starts a folder over once when its delta link has expired', async () => {
		const db = openMailDatabase(`test-${crypto.randomUUID()}`);
		await db.sync.put({ key: `${ACCOUNT}:${FOLDER}`, deltaLink: 'https://graph.microsoft.com/v1.0/old' });
		await db.messages.put(mergeMessage(undefined, { id: 'stale', receivedDateTime: '2026-10-01T00:00:00Z' }, ACCOUNT, FOLDER));
		const fetchMock = vi
			.fn<typeof fetch>()
			.mockResolvedValueOnce(
				new Response(JSON.stringify({ error: { code: 'SyncStateNotFound', message: 'expired' } }), { status: 410 })
			)
			.mockResolvedValueOnce(
				graphPage([{ id: 'fresh', receivedDateTime: '2026-11-03T00:00:00Z' }], { delta: 'https://graph.microsoft.com/v1.0/new' })
			);
		vi.stubGlobal('fetch', fetchMock);

		await syncFolderMessages(db, token, ACCOUNT, FOLDER);
		expect((await db.messages.toArray()).map((message) => message.id)).toEqual(['fresh']);
		const restartUrl = fetchMock.mock.calls[1]?.[0];
		expect(typeof restartUrl === 'string' ? restartUrl : '').toContain('/messages/delta?');
	});
});

it('upgrades an old cursor once to include category membership', async () => {
	const db = openMailDatabase(`test-${crypto.randomUUID()}`);
	await db.sync.put({key:`${ACCOUNT}:${FOLDER}`,deltaLink:'https://graph.microsoft.com/v1.0/old'});
	const fetcher = vi.fn<typeof fetch>()
		.mockResolvedValueOnce(graphPage([], {delta:'https://graph.microsoft.com/v1.0/legacy'}))
		.mockResolvedValueOnce(graphPage([{id:'m',categories:['Project']}], {delta:'https://graph.microsoft.com/v1.0/new'}));
	vi.stubGlobal('fetch',fetcher);
	await syncFolderMessages(db,token,ACCOUNT,FOLDER);
	expect(fetcher.mock.calls[1][0]).toContain('categories');
	expect((await db.messages.get('m'))?.categories).toEqual(['Project']);
	expect((await db.sync.toArray())[0]?.categories).toBe(true);
});
