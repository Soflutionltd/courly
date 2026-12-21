import { expect, test, vi } from 'vitest';
import type { Pool } from 'pg';
import { devices, validChoices } from './devices';

test('preferences accept only dated boolean choices with digest keys', () => {
	const key = 'a'.repeat(64);
	expect(validChoices({[key]: [42, false]}, 42)).toBe(true);
	for (const entry of [{subject:[42,true]}, {[key]:[42,'yes']}, {[key]:[400000,true]}, null, []]) {
		expect(validChoices(entry,42)).toBe(false);
	}
});

test('authorization requires a same-origin signed-in session and sync needs a device', async () => {
	const origin = 'https://example.org';
	const query = vi.fn().mockResolvedValue({rows:[{count:1}]}); const pool = { query } as unknown as Pool;
	const request = (path: string, source: string) => devices(new Request(origin+'/api/courly/'+path,{
		method:'POST', headers:{origin:source,'content-type':'application/json'},body:'{}'
	}),pool,origin,() => Promise.resolve(undefined));
	expect((await request('authorize','https://other.example')).status).toBe(403);
	expect(query).not.toHaveBeenCalled();
	expect((await request('authorize',origin)).status).toBe(401);
	expect((await request('sync',origin)).status).toBe(401);
});

test('a mistyped device code cannot create a grant', async () => {
	const identity = 'user@example.org';
	const query = vi.fn().mockResolvedValue({rows:[{count:1}]});
	const origin = 'https://example.org';
	const response = await devices(new Request(origin+'/api/courly/authorize', {
		method:'POST', headers:{origin,'content-type':'application/json'},
		body:JSON.stringify({platform:'Mac',identity,device:'a'.repeat(64),checksum:'0'.repeat(16)})
	}), {query} as unknown as Pool, origin, () => Promise.resolve({email:identity,id:'owner'}));
	expect(response.status).toBe(400);
	expect(query).toHaveBeenCalledTimes(1);
});
