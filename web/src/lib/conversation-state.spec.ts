import { afterEach, expect, it, vi } from 'vitest';
import { cardKey, cardState, otherMessages, setCategory, unpack } from './conversation-state';
import { mergeMessage } from './sync';

const token = () => Promise.resolve('fixture');
afterEach(() => vi.unstubAllGlobals());

it('shares a message key across different device IDs without storing the address', () => {
	const internetMessageId = '<a@example.test>';
	expect(cardKey({id:'m1', internetMessageId})).toBe(cardKey({id:'m2',internetMessageId}));
	expect(cardKey({id:'m1', internetMessageId})).toBe(cardKey({id:'m2',internetMessageId:'a@example.test'}));
	expect(cardKey({id:'m1'})).not.toBe(cardKey({id:'m2'}));
	expect(() => unpack(btoa('{"entries":{"bad":[1,true]}}'))).toThrow();
});

it('preserves unrelated choices and uses the mailbox revision when folding a card', async () => {
	const key = cardKey({id:'item'});
	const original = {[cardKey({id:'other'})]:[10,true]};
	const fetcher = vi.fn<typeof fetch>()
		.mockResolvedValueOnce(Response.json({value:[{id:'folder',displayName:'Courly',isHidden:true}]}))
		.mockResolvedValueOnce(Response.json({value:[{id:'doc',subject:'conversation-cards-v1','@odata.etag':'rev1',body:{content:btoa(JSON.stringify({entries:original}))}}]}))
		.mockResolvedValueOnce(Response.json({}));
	vi.stubGlobal('fetch',fetcher);
	const updated = await cardState(token,{key,open:false});
	expect(updated).toMatchObject(original);
	expect(updated[key][1]).toBe(false);
	const request = fetcher.mock.calls[2][1] as {headers:Headers; body:string};
	expect(request.headers.get('If-Match')).toBe('rev1');
	expect(unpack((JSON.parse(request.body) as {body:{content:string}}).body.content)).toEqual(updated);
});

it('ignores unrelated messages, the selected message and drafts', async () => {
	const value = [{id:'first',conversationId:'t'}, {id:'other',conversationId:'different'}, {id:'draft',isDraft:true,conversationId:'t'}, {id:'selected',conversationId:'t'}];
	vi.stubGlobal('fetch',() => Promise.resolve(Response.json({value})));
	expect(await otherMessages(token,'t','selected')).toEqual([value[0]]);
});

it('retains categories across partial delta pages and honors explicit removal', () => {
	const row = mergeMessage(undefined,{id:'m',categories:['Project']},'account','inbox');
	expect(mergeMessage(row,{id:'m',isRead:true},'account','inbox').categories).toEqual(['Project']);
	expect(mergeMessage(row,{id:'m',categories:[]},'account','inbox').categories).toEqual([]);
});

it('merges both initial documents after a concurrent creation', async () => {
	const left = cardKey({id:'a'});
	const right = cardKey({id:'b'});
	const value = [{[left]:[1,true]}, {[right]:[3,true],[left]:[2,false]}].map((entries,index) => ({
		id:'doc'+index,'@odata.etag':'rev',subject:'conversation-cards-v1',lastModifiedDateTime:String(10-index),body:{content:btoa(JSON.stringify({entries}))}
	}));
	vi.stubGlobal('fetch',vi.fn<typeof fetch>()
		.mockResolvedValueOnce(Response.json({value:[{id:'folder',displayName:'Courly',isHidden:true}]}))
		.mockResolvedValueOnce(Response.json({value}))
		.mockResolvedValueOnce(Response.json({})));
	expect(await cardState(token)).toEqual({[left]:[2,false],[right]:[3,true]});
});

it('re-reads after a revision conflict and keeps other category edits', async () => {
	const message = {id:'m',categories:['Project'],'@odata.etag':'rev1'};
	const fetcher = vi.fn<typeof fetch>()
		.mockResolvedValueOnce(Response.json(message))
		.mockResolvedValueOnce(Response.json({}, {status:412}))
		.mockResolvedValueOnce(Response.json({...message,categories:['Project','New'],'@odata.etag':'rev2'}))
		.mockResolvedValueOnce(Response.json({}));
	vi.stubGlobal('fetch',fetcher);
	await setCategory(token,message,'Project',false);
	expect(fetcher.mock.calls[3][1]?.body).toBe(JSON.stringify({categories:['New']}));
});
