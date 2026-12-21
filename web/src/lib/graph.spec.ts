import { afterEach, describe, expect, it, vi } from 'vitest';
import { GraphError, messagesFromSender, wellKnownFolderIds } from './graph';

const token = () => Promise.resolve('token');

type Answer = { id: string; status: number; body?: { id?: string } };

function batch(responses: Answer[]): Response {
	return new Response(JSON.stringify({ responses }), {
		status: 200,
		headers: { 'Content-Type': 'application/json' }
	});
}

afterEach(() => {
	vi.unstubAllGlobals();
	vi.useRealTimers();
});

describe('wellKnownFolderIds', () => {
	it('asks in batches of three and treats only a 404 as a missing folder', async () => {
		const fetchMock = vi
			.fn<typeof fetch>()
			.mockResolvedValueOnce(
				batch([
					{ id: 'inbox', status: 200, body: { id: 'IN' } },
					{ id: 'drafts', status: 200, body: { id: 'DR' } },
					{ id: 'sentitems', status: 200, body: { id: 'SE' } }
				])
			)
			.mockResolvedValueOnce(
				batch([
					{ id: 'archive', status: 404 },
					{ id: 'junkemail', status: 200, body: { id: 'JU' } },
					{ id: 'deleteditems', status: 200, body: { id: 'DE' } }
				])
			);
		vi.stubGlobal('fetch', fetchMock);

		const roles = await wellKnownFolderIds(token);
		expect(fetchMock).toHaveBeenCalledTimes(2);
		expect(roles.get('IN')).toBe('inbox');
		expect([...roles.values()]).not.toContain('archive');
	});

	it('retries a throttled lookup instead of dropping the inbox role', async () => {
		vi.useFakeTimers();
		const fetchMock = vi
			.fn<typeof fetch>()
			.mockResolvedValueOnce(
				batch([
					{ id: 'inbox', status: 429 },
					{ id: 'drafts', status: 200, body: { id: 'DR' } },
					{ id: 'sentitems', status: 200, body: { id: 'SE' } }
				])
			)
			.mockResolvedValueOnce(
				batch([
					{ id: 'inbox', status: 200, body: { id: 'IN' } },
					{ id: 'drafts', status: 200, body: { id: 'DR' } },
					{ id: 'sentitems', status: 200, body: { id: 'SE' } }
				])
			)
			.mockResolvedValueOnce(
				batch([
					{ id: 'archive', status: 200, body: { id: 'AR' } },
					{ id: 'junkemail', status: 200, body: { id: 'JU' } },
					{ id: 'deleteditems', status: 200, body: { id: 'DE' } }
				])
			);
		vi.stubGlobal('fetch', fetchMock);

		const lookup = wellKnownFolderIds(token);
		await vi.runAllTimersAsync();
		expect((await lookup).get('IN')).toBe('inbox');
	});

	it('fails loudly on an unexpected answer', async () => {
		vi.stubGlobal(
			'fetch',
			vi.fn<typeof fetch>().mockResolvedValueOnce(
				batch([
					{ id: 'inbox', status: 403 },
					{ id: 'drafts', status: 200, body: { id: 'DR' } },
					{ id: 'sentitems', status: 200, body: { id: 'SE' } }
				])
			)
		);
		await expect(wellKnownFolderIds(token)).rejects.toBeInstanceOf(GraphError);
	});
});

it('matches only the chosen sender across pages and escapes apostrophes', async () => {
	const address = "o'connor@example.org";
	const message = (id: string, sender: string) => ({id, from:{ emailAddress:{address:sender}}});
	const fetchMock = vi.fn<typeof fetch>()
		.mockResolvedValueOnce(Response.json({value:[message('1', address), message('2','other@example.org')],
			'@odata.nextLink':'https://graph.microsoft.com/v1.0/me/messages?$skip=100'}))
		.mockResolvedValueOnce(Response.json({value:[message('3',address.toUpperCase())]}));
	vi.stubGlobal('fetch',fetchMock);
	expect((await messagesFromSender(token,address)).map(row => row.id)).toEqual(['1','3']);
	const url = fetchMock.mock.calls[0][0]; expect(new URL(url instanceof Request ? url.url : url).searchParams.get('$filter')).toContain("o''connor");
});
