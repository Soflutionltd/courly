import { t } from './i18n';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { folderWithPins, pinKey, readPins, writePin } from './pins';
import { mergeMessage } from './sync';

const token = () => Promise.resolve('fixture');
const first = mergeMessage(undefined, { id: 'm/1', conversationId: 'thread', receivedDateTime: '2021-01-01' }, 'a', 'inbox');
const recent = { ...first, id: 'm2', conversationId: 'another', receivedAt: Date.now() };

afterEach(() => {
	vi.unstubAllGlobals();
	vi.useRealTimers();
});

describe('Outlook conversation pins', () => {
	it('pulls old pins from all pages and keeps the local read state', async () => {
		const fetchMock = vi.fn<typeof fetch>()
			.mockResolvedValueOnce(Response.json({value: [], '@odata.nextLink':'https://graph.microsoft.com/v1.0/me/messages?$skip=100'}))
			.mockResolvedValueOnce(Response.json({value: [{id:first.id, conversationId:'thread',parentFolderId:'inbox'}]}));
		vi.stubGlobal('fetch', fetchMock);
		const pins = await readPins(token, 'a');
		expect(decodeURIComponent(fetchMock.mock.calls[0][0] as string)).toContain("ep/id eq 'SystemTime 0x0F01'");
		expect(folderWithPins([recent], pins, 'a', 'inbox').map(item => item.id)).toEqual([first.id, recent.id]);
		expect(folderWithPins([{...first, isRead:true}, recent], pins, 'a', 'inbox')).toEqual([{...first, isRead:true}, recent]);
		expect(folderWithPins([first, recent], [], 'a', 'inbox')).toEqual([recent, first]);
	});

	it('uses the conversation only within its mailbox and keeps folders separate', () => {
		expect(pinKey(first)).toBe(pinKey({...first, id:'reply'}));
		expect(pinKey(first)).not.toBe(pinKey({...first, accountId:'b'}));
		expect(folderWithPins([], [first], 'b', 'inbox')).toEqual([]);
		expect(folderWithPins([], [first], 'a', 'sent')).toEqual([]);
		expect(pinKey({...first, conversationId:''})).not.toBe(pinKey({...recent, conversationId:''}));
	});

	it.each([true,false])('writes both Outlook properties on all members, pinned=%s', async pinned => {
		vi.useFakeTimers();
		vi.setSystemTime(new Date('2026-01-01T10:00:00Z'));
		const fetchMock = vi.fn<typeof fetch>().mockResolvedValueOnce(Response.json({value:[
			{id:first.id, conversationId:'thread'}, {id:'reply',conversationId:'thread'}, {id:'other',conversationId:'other'}
		]})).mockResolvedValue(new Response(null, {status:204}));
		vi.stubGlobal('fetch', fetchMock);
		await writePin(token, first, pinned);
		expect(fetchMock).toHaveBeenCalledTimes(3);
		const value = pinned ? '4500-09-01T00:00:00Z' : '2026-01-01T10:00:00Z';
		for (const [index,id] of ['m%2F1','reply'].entries()) {
			const [path, init] = fetchMock.mock.calls[index+1];
			expect(path).toBe('https://graph.microsoft.com/v1.0/me/messages/' + id);
			expect(init?.method).toBe('PATCH');
			expect(init?.body).toBe(JSON.stringify({singleValueExtendedProperties:[
				{id:'SystemTime 0x0F01', value}, {id:'SystemTime 0x0F02', value}
			]}));
		}
	});

	it('keeps an old open message readable through unpin, only until closed', () => {
		expect(folderWithPins([recent], [], 'a', 'inbox', first)).toEqual([recent, first]);
		expect(folderWithPins([recent], [], 'a', 'inbox')).toEqual([recent]);
		expect(folderWithPins([], [], 'b', 'inbox', first)).toEqual([]);
	});

	it('reports a partial change if a later member cannot be updated', async () => {
		const fetchMock = vi.fn<typeof fetch>()
			.mockResolvedValueOnce(Response.json({value:[{id:'reply',conversationId:'thread'}]}))
			.mockResolvedValueOnce(new Response(null, {status:204}))
			.mockResolvedValueOnce(Response.json({}, {status:403}));
		vi.stubGlobal('fetch', fetchMock);
		await expect(writePin(token, first, false)).rejects.toThrow(t.pinIncomplete);
	});

	it('never follows a non-Graph page or treats a failed update as successful', async () => {
		const fetchMock = vi.fn<typeof fetch>()
			.mockResolvedValueOnce(Response.json({value: [], '@odata.nextLink':'https://example.org/messages'}))
			.mockResolvedValueOnce(Response.json({}, {status:403}));
		vi.stubGlobal('fetch', fetchMock);
		await expect(readPins(token,'a')).rejects.toThrow(t.pinPageInvalid);
		await expect(writePin(token,{...first, conversationId:''},true)).rejects.toMatchObject({status:403});
		expect(fetchMock).toHaveBeenCalledTimes(2);
	});
});
