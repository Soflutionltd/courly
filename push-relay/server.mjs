import { createServer } from 'node:http';
import { createHash, randomUUID, timingSafeEqual, createCipheriv, createDecipheriv, randomBytes } from 'node:crypto';
import { chmodSync, existsSync, readFileSync, renameSync, writeFileSync } from 'node:fs';
import { isAbsolute, join } from 'node:path';
import { graphRenewal } from './graph.mjs';
import { prepare, scheduler } from './monitor.mjs';
import { credentials } from './apns.mjs';

const minute = 60000;
const lifetime = 8 * 86400000;
const hex = value => typeof value === 'string' && /^[a-f0-9]{64}$/i.test(value);
const digest = value => createHash('sha256').update(value).digest('hex');
const valid = device => typeof device?.token === 'string' && /^(?:[a-f0-9]{2}){16,128}$/i.test(device.token)
  && typeof device.sound === 'boolean' && typeof device.enabled === 'boolean';

// APNs tokens stay encrypted on disk. The app-specific data key is
// independent of the Apple signing credential and unsealed only by systemd.
export function registryCipher(key) {
  if (key.length !== 32) throw new Error('Invalid registry key');
  return {
    seal(token) {
      const nonce = randomBytes(12);
      const cipher = createCipheriv('aes-256-gcm', key, nonce);
      const body = Buffer.concat([cipher.update(token, 'utf8'), cipher.final()]);
      return Buffer.concat([nonce, cipher.getAuthTag(), body]).toString('base64');
    },
    open(encoded) {
      const bytes = Buffer.from(encoded, 'base64');
      const cipher = createDecipheriv('aes-256-gcm', key, bytes.subarray(0, 12));
      cipher.setAuthTag(bytes.subarray(12, 28));
      return Buffer.concat([cipher.update(bytes.subarray(28)), cipher.final()]).toString();
    }
  };
}

function registry(directory, now, cipher) {
  if (!isAbsolute(directory ?? '')) throw new Error('Invalid STATE_DIRECTORY');
  const path = join(directory, 'devices.json');
  const devices = new Map();
  if (existsSync(path)) {
    chmodSync(path, 0o600);
    const saved = JSON.parse(readFileSync(path, 'utf8'));
    if (!saved || typeof saved !== 'object' || Array.isArray(saved)) throw new Error('Invalid registry');
    for (const [id, device] of Object.entries(saved)) {
      device.token = cipher.open(device.token);
      if (device.sealed) {
        const saved = JSON.parse(cipher.open(device.sealed));
        if (saved.id !== id) throw new Error('Invalid monitor binding');
        device.monitors = saved.monitors;
        delete device.sealed;
      }
      if (!Array.isArray(device.subscriptions) || !device.subscriptions.every(hex)) throw new Error('Invalid subscriptions');
      if (!hex(id) || !valid(device) || !Number.isSafeInteger(device.expires)) throw new Error('Invalid device state');
      devices.set(id, device);
    }
  }
  function update(id, device) {
    const next = new Map(devices);
    if (device) next.set(id, device);
    else next.delete(id);
    for (const [key, entry] of next) if (entry.expires <= now()) next.delete(key);
    const temporary = path + '.' + randomUUID();
    writeFileSync(temporary, JSON.stringify(Object.fromEntries(Array.from(next, ([key, value]) => {
      const { monitors, ...record } = value;
      if (monitors) record.sealed = cipher.seal(JSON.stringify({ id: key, monitors }));
      return [key, { ...record, token: cipher.seal(value.token) }];
    }))), { mode: 0o600, flag: 'wx', flush: true });
    renameSync(temporary, path);
    devices.clear();
    for (const [key, entry] of next) devices.set(key, entry);
  }
  function prune() {
    for (const entry of devices.values()) if (entry.expires <= now()) return update();
  }
  prune();
  return { devices, update, prune };
}

function limit(max, now) {
  let reset = 0, count = 0;
  return () => {
    if (now() >= reset) {
      reset = now() + minute;
      count = 0;
    }
    return ++count <= max;
  };
}

function fail(status, message, retry) {
  throw Object.assign(new Error(message), { status, retry });
}

async function body(request, max) {
  if (!/^application\/json(?:\s*;|$)/i.test(request.headers['content-type'] ?? '')) fail(415, 'Expected application/json');
  const chunks = [];
  let size = 0;
  for await (const chunk of request.iterator({ destroyOnReturn: false })) {
    size += chunk.length;
    if (size > max) fail(413, 'Payload too large');
    chunks.push(chunk);
  }
  try {
    return JSON.parse(Buffer.concat(chunks).toString('utf8'));
  } catch {
    fail(400, 'Invalid JSON');
  }
}

// Graph expands me to users/{id} and may omit the subscribed inbox folder.
const message = /^\/?(me|users\/[^/?#]+)\/(?:mailFolders\('inbox'\)\/)?messages(?:\/([^/?#]+))?$/i;

export function relay(directory, send, now, buildHash, cipher, services = {}) {
  if (!hex(buildHash)) throw new Error('Missing private build fingerprint');
  const { devices, update, prune } = registry(directory, now, cipher);
  const register = limit(120, now), events = limit(1200, now), pushes = limit(600, now);
  const quotas = new Map(), seen = new Map(), pending = new Map();
  const cooldowns = new Map();

  const tick = scheduler({ devices, update, now, send, renew: graphRenewal(now), ...services });
  const start = () => tick().catch(() => console.error('Monitor update failed'));
  const checks = setInterval(start, 10000).unref();
  if (devices.size) void start();

  async function notify(event) {
    if (event?.changeType !== 'created' || !hex(event.clientState) || typeof event.resource !== 'string') return;
    const match = message.exec(event.resource);
    const item = match?.[2] ?? event.resourceData?.id;
    if (!match || typeof item !== 'string' || !item) return;
    const id = digest(event.clientState);
    const device = devices.get(id);
    if (!device?.enabled || device.expires <= now()) return;
    if (typeof event.subscriptionId !== 'string' || (!device.subscriptions.includes(digest(event.subscriptionId)) &&
        !device.monitors?.some(row => row.subscription === event.subscriptionId))) return;
    const key = digest(JSON.stringify([id, event.subscriptionId, match[1].toLowerCase(), item]));
    if (seen.get(key) > now()) return;
    if (pending.has(key)) return pending.get(key);
    const blockedUntil = cooldowns.get(id) ?? 0;
    if (blockedUntil > now()) fail(503, 'APNs throttled', Math.ceil((blockedUntil - now()) / 1000));
    if (!quotas.has(id)) quotas.set(id, limit(30, now));
    if (pending.size >= 32 || !quotas.get(id)() || !pushes()) fail(503, 'Push capacity exceeded', 60);
    const subscription = device.monitors?.find(row => row.subscription === event.subscriptionId);
    const target = { token: device.token, sound: device.sound };
    if (device.preview === true && subscription?.account.kind === 'graph' && /^[a-zA-Z0-9+=_-]{1,1024}$/.test(item)) {
      target.preview = { mailbox: digest(subscription.account.id), item };
    }
    const delivery = Promise.resolve().then(() => send(target)).catch(() => {
      fail(503, 'APNs unavailable', 10);
    }).then(({ status, retry }) => {
      if (status === 410) {
        if (devices.get(id) === device) update(id);
        return;
      }
      if (status === 429) {
        const delay = Math.min(3600, Math.max(1, Math.ceil(retry || 60)));
        cooldowns.set(id, Math.max(cooldowns.get(id) ?? 0, now() + delay * 1000));
        fail(503, 'APNs throttled', delay);
      }
      if (status !== 200) fail(502, 'APNs rejected notification (' + status + ')');
      seen.set(key, now() + 240 * minute);
    }).finally(() => pending.delete(key));
    pending.set(key, delivery);
    return delivery;
  }

  async function handle(request, response) {
    const reply = (status, text = '') => response.writeHead(status, {
      'Content-Type': 'text/plain; charset=utf-8', 'Cache-Control': 'no-store', 'X-Content-Type-Options': 'nosniff'
    }).end(text);
    if (!URL.canParse(request.url, "http://localhost")) return reply(400, "Invalid URL");
    const url = new URL(request.url, 'http://localhost');
    if (url.pathname === '/health' && request.method === 'GET') return reply(200, 'ok');
    const registration = url.pathname === '/devices';
    if (!registration && url.pathname !== '/events') return reply(404, 'Not found');
    if (request.method !== 'POST') return reply(405, 'POST required');
    if (!(registration ? register : events)()) fail(429, 'Too many requests', 60);
    if (!registration && url.searchParams.has('validationToken')) {
      const token = url.searchParams.get('validationToken');
      return token ? reply(200, token) : reply(400, 'Empty validationToken');
    }
    if (registration) {
      const build = request.headers['x-courly-build'];
      if (!hex(build) || !timingSafeEqual(Buffer.from(digest(build)), Buffer.from(buildHash))) return reply(403);
    }
    const extended = request.headers['x-courly-registration'] === '2';
    const payload = await body(request, registration && !extended ? 2048 : 262144);
    if (registration) {
      if (hex(payload?.unsubscribe)) {
        const id = digest(payload.unsubscribe);
        if (devices.has(id)) update(id);
        return reply(204);
      }
      if (!valid(payload) || !hex(payload.secret)) return reply(400, 'Invalid device');
      const id = digest(payload.secret);
      if (!Array.isArray(payload.subscriptions) || payload.subscriptions.length > 100 ||
          payload.subscriptions.some(value => typeof value !== 'string' || !/^[a-zA-Z0-9-]{1,128}$/.test(value))) return reply(400);
      // The private trial is bound to a single installation of Courly.
      if (!devices.has(id) && devices.size) return reply(409);
      const subscriptions = payload.subscriptions.map(digest);
      const { token, sound, enabled } = payload;
      const previous = devices.get(id);
      if (payload.accounts !== undefined) {
        let monitors;
        try {
          monitors = prepare(payload.accounts, previous?.monitors, now());
          for (const { account } of monitors) {
            if (account.kind === 'graph' && account.state !== payload.secret) return reply(400);
          }
        } catch { return reply(400, 'Invalid accounts'); }
        const active = enabled && (monitors.length || subscriptions.length);
        update(id, active ? { token, sound, enabled, preview: payload.preview === true, subscriptions, monitors,
          expires: now() + (monitors.length ? 30 * 86400000 : lifetime) } : null);
        const count = monitors.filter(row => row.success && !row.failures).length;
        response.setHeader('X-Courly-Active', String(count + subscriptions.length));
        response.setHeader('X-Courly-Pending', String(monitors.filter(row => !row.success && !row.failures).length));
        reply(204);
        void start();
        return;
      }
      if (previous?.monitors?.length && enabled) return reply(409);
      update(id, enabled ? { token, sound, enabled, subscriptions, expires: now() + lifetime } : null);
      return reply(204);
    }
    if (!Array.isArray(payload?.value) || !payload.value.length) return reply(400, 'Expected Graph notifications');
    if (payload.value.length > 100) return reply(413, 'Too many notifications');
    await Promise.all(payload.value.map(notify));
    return reply(202);
  }

  const server = createServer({ requestTimeout: 10000, headersTimeout: 5000 }, (request, response) => {
    handle(request, response).catch(error => {
      request.resume();
      if (error.retry) response.setHeader('Retry-After', error.retry);
      response.writeHead(error.status ?? 500, { 'Content-Type': 'text/plain' });
      response.end(error.status ? error.message : 'Internal relay failure');
    });
  });
  server.maxConnections = 128;
  const timer = setInterval(() => {
    for (const [key, expiry] of seen) if (expiry <= now()) seen.delete(key);
    for (const id of quotas.keys()) if (!devices.has(id)) quotas.delete(id);
    for (const [id, until] of cooldowns) if (until <= now()) cooldowns.delete(id);
    try { prune(); } catch { console.error('Device expiry cleanup failed'); }
  }, minute).unref();
  server.once('close', () => { clearInterval(timer); clearInterval(checks); });
  return server;
}

if (import.meta.main) {
  const file = name => readFileSync(join(process.env.CREDENTIALS_DIRECTORY, name));
  relay(process.env.STATE_DIRECTORY, credentials(process.env), Date.now,
    file('build').toString().trim(), registryCipher(file('registry'))).listen(38765, '127.0.0.1');
}
