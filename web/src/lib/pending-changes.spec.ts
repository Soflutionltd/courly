import 'fake-indexeddb/auto';
import { afterEach, expect, it, vi } from 'vitest';
import { openMailDatabase } from './store';
import { mergeMessage } from './sync';
import { flushChanges, queueChange } from './pending-changes';

const token = () => Promise.resolve('fixture');
afterEach(() => vi.unstubAllGlobals());

it('replays a partial category change only under its mailbox and skips confirmed messages',async () => {
	const db = openMailDatabase(crypto.randomUUID());
	const message = mergeMessage(undefined,{id:'a',conversationId:'t'},'owner','folder');
	const members = () => Response.json({value:[{id:'b',conversationId:'t'}]});
	const row = (id:string,categories:string[]) => Response.json({id,conversationId:'t',categories,'@odata.etag':'rev'});
	const fetcher = vi.fn<typeof fetch>()
		.mockResolvedValueOnce(members()).mockResolvedValueOnce(row('a',[])).mockResolvedValueOnce(Response.json({}))
		.mockResolvedValueOnce(row('b',[])).mockRejectedValueOnce(new Error('offline'))
		.mockResolvedValueOnce(members()).mockResolvedValueOnce(row('a',['Project'])).mockResolvedValueOnce(row('b',[]))
		.mockResolvedValueOnce(Response.json({}));
	vi.stubGlobal('fetch',fetcher);
	await expect(queueChange(db,token,message,true,'Project')).rejects.toThrow();
	await flushChanges(db,token,'different');
	expect(fetcher).toHaveBeenCalledTimes(5);
	expect(await db.changes.count()).toBe(1);
	await flushChanges(db,token,'owner');
	expect(await db.changes.count()).toBe(0);
	expect(fetcher).toHaveBeenCalledTimes(9);
	await db.delete();
});
