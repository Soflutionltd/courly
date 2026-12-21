import { mailboxes } from './mailboxes';
import type { Pool } from 'pg';
import { createHash } from 'node:crypto';

const digest = /^[a-f0-9]{64}$/;
const platforms = ['Mac','iPhone','iPad','Android','Windows','Linux'];
type Choice = [number, boolean];
type Entries = Record<string, Choice>;

function answer(status: number, body: unknown = {}) {
	return Response.json(body,{status,headers:{'Cache-Control':'no-store','X-Content-Type-Options':'nosniff'}});
}

export function validChoices(value: unknown, now: number): value is Entries {
	if (!value || typeof value !== 'object' || Array.isArray(value)) return false;
	const entries = Object.entries(value);
	return entries.length <= 8192 && entries.every(([key, choice]) =>
		digest.test(key) && Array.isArray(choice) && choice.length === 2 &&
		Number.isSafeInteger(choice[0]) && choice[0] > 0 && choice[0] <= now + 300000 && typeof choice[1] === 'boolean');
}

export async function devices(request: Request, pool: Pool, origin: string, session: () => Promise<{id:string;email:string} | undefined>, secret = '') {
	if (request.method !== 'POST' || request.headers.get('content-type')?.split(';')[0] !== 'application/json') return answer(400);
	const action = new URL(request.url).pathname;
	const route = action.slice('/api/courly/'.length);
	const webMail = ['mailboxes','access'].includes(route);
	const deviceMail = ['owner','verified-directory','publish','restore'].includes(route);
	const browser = webMail || action === '/api/courly/authorize' || action === '/api/courly/revoke';
	if (!browser && !deviceMail && action !== '/api/courly/sync') return answer(404);
	if (browser && request.headers.get('origin') !== origin) return answer(403);
	const now = Date.now();
	const ip = request.headers.get('cf-connecting-ip') ?? 'unknown';
	const rateKey = 'courly:' + createHash('sha256').update(ip).digest('hex');
	const rate = await pool.query<{count:number}>(`insert into "rateLimit" ("key","count","lastRequest") values ($1,1,$2)
		on conflict ("key") do update set "count"=case when "rateLimit"."lastRequest"<$2::bigint-60000 then 1 else "rateLimit"."count"+1 end,
		"lastRequest"=case when "rateLimit"."lastRequest"<$2::bigint-60000 then $2 else "rateLimit"."lastRequest" end returning "count"`,[rateKey,now]);
	if (rate.rows[0].count > 100) return answer(429);
	const max = browser ? 512 : deviceMail ? 65536 : 1048576;
	const length = Number(request.headers.get('content-length'));
	if (length > max) return answer(413);
	const reader = request.body?.getReader();
	if (!reader) return answer(400);
	const decoder = new TextDecoder();
	let raw = '';
	let size = 0;
	for (;;) {
		const part = await reader.read();
		if (part.done) break;
		size += part.value.length;
		if (size > max) { await reader.cancel(); return answer(413); }
		raw += decoder.decode(part.value,{stream:true});
	}
	let payload: Record<string,unknown>;
	try { payload = JSON.parse(raw + decoder.decode()) as Record<string,unknown>; } catch { return answer(400); }
	if (!payload || typeof payload !== 'object') return answer(400);
	if (browser) {
		const user = await session();
		if (!user) return answer(401);
		if (webMail) return mailboxes(pool,secret,route,payload,user);
		if (payload.identity !== user.email) return answer(409);
		const owner = user.id;
		const {device,platform} = payload;
		if (typeof device !== 'string' || !digest.test(device)) return answer(400);
		if (action.endsWith('/revoke')) {
			await pool.query('update courly_devices set revoked_at=now() where owner_id=$1 and device_hash=$2',[owner,device]);
			return answer(200);
		}
		if (payload.checksum !== createHash('sha256').update(device).digest('hex').slice(0,16)) return answer(400);
		if (typeof platform !== 'string' || !platforms.includes(platform)) return answer(400);
		const grant = await pool.query(`insert into courly_devices(owner_id,device_hash,platform,mailbox_consent_at) values($1,$2,$3,case when $4 then now() else null end)
			on conflict(device_hash) do update set authorized_at=now(),mailbox_consent_at=excluded.mailbox_consent_at
			where courly_devices.owner_id=excluded.owner_id and courly_devices.revoked_at is null returning platform`,[owner,device,platform,payload.mailboxes === true]);
		return answer(grant.rowCount ? 200 : 409);
	}
	const bearer = /^Bearer ([a-f0-9]{64})$/.exec(request.headers.get('authorization') ?? '');
	if (!bearer) return answer(401);
	const device = createHash('sha256').update(bearer[1]).digest('hex');
	if (deviceMail) return mailboxes(pool,secret,route,payload,undefined,device);
	const {mailbox,kind,entries} = payload;
	if (typeof mailbox !== 'string' || !digest.test(mailbox) || (kind !== 'pin' && kind !== 'card') || !validChoices(entries,now)) return answer(400);
	const client = await pool.connect();
	try {
		await client.query('begin');
		const grant = await client.query<{owner_id:string}>('select owner_id from courly_devices where device_hash=$1 and revoked_at is null for share',[device]);
		if (!grant.rowCount) { await client.query('rollback'); return answer(401); }
		const params = [grant.rows[0].owner_id, mailbox, kind];
		await client.query(`insert into courly_preferences(owner_id,mailbox_hash,kind,item_hash,changed_ms,enabled)
			select $1,$2,$3,key,(value->>0)::bigint,(value->>1)::boolean from jsonb_each($4::jsonb) order by key
			on conflict(owner_id,mailbox_hash,kind,item_hash) do update set changed_ms=excluded.changed_ms,enabled=excluded.enabled
			where (excluded.changed_ms,excluded.enabled)>(courly_preferences.changed_ms,courly_preferences.enabled)`,[...params,JSON.stringify(entries)]);
		const choices = await client.query<{item_hash:string;changed_ms:string;enabled:boolean}>(`select item_hash,changed_ms,enabled from courly_preferences
			where owner_id=$1 and mailbox_hash=$2 and kind=$3 order by changed_ms desc,item_hash desc limit 8192`, params);
		await client.query('commit');
		return answer(200,{entries:Object.fromEntries(choices.rows.map(row => [row.item_hash,[Number(row.changed_ms),row.enabled]]))});
	} catch (error) {
		await client.query('rollback');
		throw error;
	} finally { client.release(); }
}
