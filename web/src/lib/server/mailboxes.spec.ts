import { afterEach, expect, test, vi } from 'vitest';
import type { Pool } from 'pg';
import { mailboxes, vault } from './mailboxes';

const secret = crypto.randomUUID();
const owner = {id:'one',email:'primary@example.org'};
const grant = {subject:'subject',email:'extra@example.org',refresh:'fictional'};
const id = '1a220000-1234-4321-8223-123456789012';
function stored() {
	const sealed = vault(secret,owner.id).seal(grant);
	return {identity_hash:sealed.hash,sealed_grant:sealed.sealed,mailbox_id:id};
}

afterEach(() => vi.unstubAllGlobals());

test('stored authorizations are isolated by owner and mailbox', () => {
	const row = stored();
	expect(row.sealed_grant).not.toContain(grant.email);
	expect(vault(secret,owner.id).open(row)).toEqual(grant);
	expect(() => vault(secret,'two').open(row)).toThrow();
	expect(() => vault(secret,owner.id).open({...row,identity_hash:'b'.repeat(64)})).toThrow();
});

test('a session cannot restore native credentials and an old device cannot read the directory', async () => {
	const query = vi.fn().mockResolvedValue({rows:[]});
	const pool = {query} as unknown as Pool;
	expect((await mailboxes(pool,secret,'restore',{id},owner)).status).toBe(401);
	expect(query).not.toHaveBeenCalled();
	expect((await mailboxes(pool,secret,'owner',{},undefined,'old')).status).toBe(401);
	expect(query.mock.calls[0][0]).toContain('mailbox_consent_at is not null');
	expect(query.mock.calls[0][0]).toContain('revoked_at is null');
});

test('the browser receives only the short-lived access grant of its own mailbox', async () => {
	const query = vi.fn().mockResolvedValueOnce({rows:[stored()]}).mockResolvedValueOnce({rowCount:1});
	const temporary = crypto.randomUUID();
	const fetchMock = vi.fn().mockResolvedValueOnce(Response.json({access_token:temporary,refresh_token:crypto.randomUUID(),expires_in:3600}))
		.mockResolvedValueOnce(Response.json({id:grant.subject,mail:grant.email}));
	vi.stubGlobal('fetch',fetchMock);
	const response = await mailboxes({query} as unknown as Pool,secret,'access',{id},owner);
	expect(query.mock.calls[0][1]).toEqual([owner.id,id]);
	expect(response.headers.get('cache-control')).toContain('no-store');
	const body = await response.json() as {access: string; expires: number};
	expect(typeof body.expires).toBe('number');
	expect(body).toEqual({access:temporary,expires:body.expires});
});

test('the primary Graph identity must match before mailbox restoration',async () => {
	const query = vi.fn().mockResolvedValueOnce({rows:[owner]}).mockResolvedValueOnce({rowCount:0});
	vi.stubGlobal('fetch',vi.fn().mockResolvedValueOnce(Response.json({id:'another',mail:owner.email})));
	const response = await mailboxes({query} as unknown as Pool,secret,'restore',{id,proof:'test'},undefined,'approved');
	expect(response.status).toBe(403);
	expect(query).toHaveBeenCalledTimes(2);
});

test('the web directory never contains a refresh credential',async () => {
	const query = vi.fn().mockResolvedValueOnce({rows:[stored()]});
	const response = await mailboxes({query} as unknown as Pool,secret,'mailboxes',{},owner);
	expect(await response.json()).toEqual({owner:owner.email,mailboxes:[{id,email:grant.email,subject:grant.subject}]});
});

test('a paired device alone never receives the mailbox directory',async () => {
	const query = vi.fn().mockResolvedValue({rows:[owner]});
	const pool = {query} as unknown as Pool;
	const limited = await mailboxes(pool,secret,'owner',{},undefined,'approved');
	expect(await limited.json()).toEqual({owner:owner.email});
	expect((await mailboxes(pool,secret,'verified-directory',{},undefined,'approved')).status).toBe(403);
	expect(query).toHaveBeenCalledTimes(2);
});
