import test from 'node:test';
import assert from 'node:assert/strict';
import { EventEmitter, once } from 'node:events';
import { PassThrough } from 'node:stream';
import { createHash, generateKeyPairSync, randomBytes, verify } from 'node:crypto';
import { mkdtempSync, readFileSync, rmSync, statSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { createSender } from './apns.mjs';
import { relay, registryCipher } from './server.mjs';

test('sandbox only, signed JWT, generic localized alert and reconnect after GOAWAY', async () => {
  const { privateKey, publicKey } = generateKeyPairSync('ec', { namedCurve: 'prime256v1' });
  const token = randomBytes(32).toString('hex');
  let sessions = 0, session, headers, payload;
  const send = createSender('TESTKEY123', privateKey, origin => {
    assert.equal(origin, 'https://api.sandbox.push.apple.com');
    sessions++;
    session = new EventEmitter();
    session.close = () => { session.closed = true; };
    session.request = fields => {
      headers = fields;
      const stream = new PassThrough();
      stream.end = bytes => {
        payload = JSON.parse(bytes);
        stream.emit('response', { ':status': 200 });
        stream.push(null);
      };
      return stream;
    };
    return session;
  });
  for (const sound of [true, false]) {
    assert.equal((await send({ token, sound })).status, 200);
    assert.equal(headers[':path'], '/3/device/' + token);
    assert.equal(headers['apns-topic'], 'com.soflution.courly');
    assert.equal(headers['apns-push-type'], 'alert');
    assert.deepEqual(payload, { aps: { alert: { 'loc-key': 'COURLY_NEW_MAIL' },
      ...(sound ? { sound: 'Courly-Plume.wav' } : {}) } });
    assert.match(headers.authorization, /^bearer /);
    const [header, claims, signature] = headers.authorization.slice(7).split('.');
    assert.deepEqual(JSON.parse(Buffer.from(header, 'base64url')), { alg: 'ES256', kid: 'TESTKEY123' });
    assert.equal(JSON.parse(Buffer.from(claims, 'base64url')).iss, 'TB8CC687M3');
    assert.ok(verify('sha256', Buffer.from(header + '.' + claims),
      { key: publicKey, dsaEncoding: 'ieee-p1363' }, Buffer.from(signature, 'base64url')));
    session.emit('goaway');
  }
  assert.equal(sessions, 2);
});

async function fixture(t) {
  const directory = mkdtempSync(join(tmpdir(), 'relay-'));
  const build = randomBytes(32).toString('hex');
  const device = { subscriptions: ['one'], secret: randomBytes(32).toString('hex'), token: randomBytes(32).toString('hex'), sound: true, enabled: true };
  const event = { subscriptionId: 'one', clientState: device.secret, resource: 'Users/example/Messages/one', changeType: 'created' };
  const state = { build, directory, device, event, calls: [], status: 200, now: Date.now() };
  const server = relay(directory, async entry => {
    state.calls.push(entry);
    return { status: state.status, retry: 5 };
  }, () => state.now, createHash('sha256').update(build).digest('hex'), registryCipher(randomBytes(32)));
  server.listen(0, '127.0.0.1');
  await once(server, 'listening');
  t.after(async () => {
    await new Promise(resolve => server.close(resolve));
    rmSync(directory, { recursive: true, force: true });
  });
  state.base = 'http://127.0.0.1:' + server.address().port;
  state.post = (path, payload) => fetch(state.base + path, { method: 'POST',
    headers: { 'content-type': 'application/json', 'x-courly-build': build }, body: JSON.stringify(payload) });
  state.register = () => state.post('/devices', device);
  state.notify = (...value) => state.post('/events', { value });
  return state;
}

test('health, decoded Graph challenge and request errors', async t => {
  const { base, post, device, build } = await fixture(t);
  assert.equal((await fetch(base + '/health')).status, 200);
  const challenge = await fetch(base + '/events?validationToken=a%2Bb%20%26', { method: 'POST' });
  assert.match(challenge.headers.get('content-type'), /^text\/plain/);
  assert.equal(await challenge.text(), 'a+b &');
  assert.equal((await fetch(base + '/events')).status, 405);
  assert.equal((await post('/unknown', {})).status, 404);
  assert.equal((await post('/events', {})).status, 400);
  assert.equal((await post('/devices', { ...device, enabled: 1 })).status, 400);
  assert.equal((await post('/devices', { ...device, token: 'xyz' })).status, 400);
  assert.equal((await post('/devices', { ...device, secret: 'short' })).status, 400);
  assert.equal((await post('/devices', 'a'.repeat(3000))).status, 413);
  assert.equal((await fetch(base + '/events', { method: 'POST', body: '{}' })).status, 415);
});

test('private registry, filtering, concurrent duplicates, disable and expiry', async t => {
  const state = await fixture(t);
  const { device, event, calls, notify, register, directory } = state;
  assert.equal((await notify(event)).status, 202);
  assert.equal(calls.length, 0);
  assert.equal((await register()).status, 204);
  const path = join(directory, 'devices.json');
  assert.equal(statSync(path).mode & 0o777, 0o600);
  const saved = readFileSync(path, 'utf8');
  assert.ok(!saved.includes(device.secret));
  assert.ok(!saved.includes(device.token));
  assert.equal((await fetch(state.base + '/devices', {method:'POST',body:JSON.stringify(device)})).status,403);
  await notify({...event,subscriptionId:'removed'});
  assert.equal(calls.length, 0);
  assert.deepEqual(Object.keys(JSON.parse(saved)), [createHash('sha256').update(device.secret).digest('hex')]);
  await notify({ ...event, changeType: 'updated' }, { ...event, resource: "me/mailFolders('sentitems')/messages/two" });
  assert.equal(calls.length, 0);
  await notify(event, event);
  await notify(event);
  assert.equal(calls.length, 1);
  const next = { ...event, resource: "me/mailFolders('inbox')/messages", resourceData: { id: 'two' } };
  device.enabled = false;
  await register();
  await notify(next);
  assert.equal(calls.length, 1);
  device.enabled = true;
  await register();
  await notify(next);
  assert.equal(calls.length, 2);
  state.now += 8 * 86400000;
  await notify({ ...event, resource: 'users/example/messages/three' });
  assert.equal(calls.length, 2);
});

test('retry after throttling, failed sends remain retryable and 410 unregisters', async t => {
  const state = await fixture(t);
  const { register, notify, event, calls } = state;
  await register();
  state.status = 429;
  const response = await notify(event);
  assert.equal(response.status, 503);
  assert.equal(response.headers.get('retry-after'), '5');
  await notify(event);
  assert.equal(calls.length, 1);
  state.now += 5001;
  state.status = 500;
  assert.equal((await notify(event)).status, 502);
  state.status = 410;
  assert.equal((await notify(event)).status, 202);
  await notify(event);
  assert.equal(calls.length, 3);
});
