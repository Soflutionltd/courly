import { createCipheriv, createDecipheriv, createHmac, hkdfSync, randomBytes } from 'node:crypto';
import type { Pool } from 'pg';

type Stored = { mailbox_id: string; identity_hash: string; sealed_grant: string };
type Grant = { email: string; refresh: string; subject: string };
type Identity = { id: string; email: string };
const client = '178b55ed-5064-4094-a26e-c081f946e49c';
const provider = 'microsoft';

function reply(status: number, body: unknown = {}) {
	return Response.json(body, { status, headers: { 'cache-control': 'private, no-store', 'x-content-type-options': 'nosniff' } });
}

export function vault(secret: string, owner: string) {
	if (secret.length < 32 || !owner) throw new Error('Vault unavailable');
	const key = Buffer.from(hkdfSync('sha256', secret, owner, 'courly/mailbox/v1', 32));
	const identity = (subject: string) => createHmac('sha256', key).update(provider + '/' + subject).digest('hex');
	const context = (hash: string) => Buffer.from(JSON.stringify([owner, provider, hash]));
	return {
		seal(grant: Grant) {
			const hash = identity(grant.subject);
			const nonce = randomBytes(12);
			const cipher = createCipheriv('aes-256-gcm', key, nonce);
			cipher.setAAD(context(hash));
			const body = Buffer.concat([cipher.update(JSON.stringify(grant)), cipher.final()]);
			return { hash, sealed: Buffer.concat([nonce, cipher.getAuthTag(), body]).toString('base64') };
		},
		open(row: Pick<Stored, 'identity_hash' | 'sealed_grant'>): Grant {
			const bytes = Buffer.from(row.sealed_grant, 'base64');
			const cipher = createDecipheriv('aes-256-gcm', key, bytes.subarray(0, 12));
			cipher.setAAD(context(row.identity_hash));
			cipher.setAuthTag(bytes.subarray(12, 28));
			return JSON.parse(Buffer.concat([cipher.update(bytes.subarray(28)), cipher.final()]).toString('utf8')) as Grant;
		}
	};
}

async function profile(access: string) {
	const res = await fetch('https://graph.microsoft.com/v1.0/me?$select=id,mail,userPrincipalName', {
		headers: { Authorization: 'Bearer ' + access }, redirect: 'error', signal: AbortSignal.timeout(6000)
	});
	if (!res.ok) throw new Error('Account verification failed');
	const user = await res.json() as { id: string; mail?: string; userPrincipalName?: string };
	const email = (user.mail || user.userPrincipalName)?.trim().toLowerCase();
	if (!user.id || !email || !email.includes('@')) throw new Error('Invalid profile');
	return { subject: user.id, email };
}

async function renew(refresh: string, native = false) {
	const response = await fetch('https://login.microsoftonline.com/common/oauth2/v2.0/token', {
		method: 'POST', redirect: 'error', signal: AbortSignal.timeout(7500),
		body: new URLSearchParams({ client_id: client, grant_type: 'refresh_token', refresh_token: refresh,
			scope: native ? 'offline_access https://graph.microsoft.com/.default' : 'offline_access User.Read Mail.ReadWrite Mail.Send MailboxSettings.Read' })
	});
	if (!response.ok) throw new Error('Authorization unavailable');
	const token = await response.json() as { access_token: string; refresh_token?: string; expires_in: number; scope?: string };
	if (!token.access_token || !Number.isFinite(token.expires_in) || token.expires_in <= 0) throw new Error('Invalid authorization');
	return { contacts: /(?:^|\s)(?:https:\/\/graph\.microsoft\.com\/)?Contacts\.Read(?:Write)?(?:\s|$)/i.test(token.scope ?? ''), access: token.access_token, refresh: token.refresh_token || refresh, expires: Math.floor(Date.now()/1000) + token.expires_in };
}

export async function mailboxes(pool: Pool, secret: string, action: string,
	payload: Record<string, unknown>, browser: Identity | undefined, deviceHash?: string) {
	try {
		const native = action === 'owner' || action === 'verified-directory' || action === 'publish' || action === 'restore';
		if (native !== Boolean(deviceHash) || native === Boolean(browser)) return reply(401);
		const user = browser ?? (await pool.query<Identity>(
			'select u.id,u.email from courly_devices d join "user" u on u.id=d.owner_id where d.device_hash=$1 and d.revoked_at is null and d.mailbox_consent_at is not null',
			[deviceHash])).rows[0];
		if (!user) return reply(401);
		const box = vault(secret, user.id);
		const base = "select mailbox_id,identity_hash,sealed_grant from courly_mailboxes where owner_id=$1 and provider='microsoft'";
		if (action === 'owner') return reply(200,{owner:user.email});
		if (native) {
			if (typeof payload.proof !== 'string' || !payload.proof || payload.proof.length > 24000) return reply(403);
			const primary = await profile(payload.proof);
			const owned = await pool.query('select 1 from account where "userId"=$1 and "providerId"=$2 and "accountId"=$3', [user.id, provider, primary.subject]);
			if (!owned.rowCount) return reply(403);
		}
		if (action === 'verified-directory' || action === 'mailboxes') {
			const rows = await pool.query<Stored>(base + ' order by mailbox_id', [user.id]);
			return reply(200, { owner: user.email, mailboxes: rows.rows.map(row => {
				const grant = box.open(row);
				return { id: row.mailbox_id, email: grant.email, subject: grant.subject };
			}) });
		}
		if (action === 'publish') {
			if (typeof payload.refresh !== 'string' || !payload.refresh || payload.refresh.length > 24000) return reply(400);
			const fresh = await renew(payload.refresh, true);
			const verified = await profile(fresh.access);
			if (verified.email !== payload.email || verified.email === user.email.toLowerCase()) return reply(409);
			const saved = box.seal({ ...verified, refresh: fresh.refresh });
			const inserted = await pool.query(`insert into courly_mailboxes(owner_id,provider,identity_hash,sealed_grant)
				select owner_id,'microsoft',$3,$4 from courly_devices where owner_id=$1 and device_hash=$2 and revoked_at is null and mailbox_consent_at is not null
				on conflict(owner_id,provider,identity_hash) do update set sealed_grant=excluded.sealed_grant,updated_at=now()`,
				[user.id, deviceHash, saved.hash, saved.sealed]);
			return reply(inserted.rowCount ? 200 : 403);
		}
		if ((action !== 'restore' && action !== 'access') || typeof payload.id !== 'string' || !/^[0-9a-f-]{36}$/.test(payload.id)) return reply(400);
		const row = (await pool.query<Stored>(base + ' and mailbox_id=$2', [user.id, payload.id])).rows[0];
		if (!row) return reply(404);
		const grant = box.open(row);
		const fresh = await renew(grant.refresh, native);
		const verified = await profile(fresh.access);
		if (verified.subject !== grant.subject || verified.email !== grant.email) return reply(409);
		const saved = box.seal({ ...verified, refresh: fresh.refresh });
		await pool.query('update courly_mailboxes set sealed_grant=$3,updated_at=now() where owner_id=$1 and mailbox_id=$2 and sealed_grant=$4',
			[user.id, row.mailbox_id, saved.sealed, row.sealed_grant]);
		if (action === 'access') return reply(200, { access: fresh.access, expires: fresh.expires });
		const valid = await pool.query('select 1 from courly_devices where owner_id=$1 and device_hash=$2 and revoked_at is null and mailbox_consent_at is not null', [user.id, deviceHash]);
		return valid.rowCount ? reply(200, { email: grant.email, ...fresh }) : reply(403);
	} catch {
		return reply(503);
	}
}
