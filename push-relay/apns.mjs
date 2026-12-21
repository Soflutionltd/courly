import { connect } from 'node:http2';
import { createPrivateKey, sign } from 'node:crypto';
import { readFileSync } from 'node:fs';
import { isAbsolute, join } from 'node:path';

const encode = value => Buffer.from(JSON.stringify(value)).toString('base64url');

export function credentials({ APNS_KEY_ID, CREDENTIALS_DIRECTORY }) {
  if (!/^[A-Z0-9]{10}$/.test(APNS_KEY_ID ?? '')) throw new Error('Invalid APNS_KEY_ID');
  if (!isAbsolute(CREDENTIALS_DIRECTORY ?? '')) throw new Error('Invalid CREDENTIALS_DIRECTORY');
  return createSender(APNS_KEY_ID, createPrivateKey(readFileSync(join(CREDENTIALS_DIRECTORY, 'apns'))));
}

export function createSender(keyId, key, dial = connect) {
  if (key.asymmetricKeyDetails?.namedCurve !== 'prime256v1') throw new Error('Expected APNs P-256 key');
  let session, jwt, issued;
  function bearer() {
    const now = Math.floor(Date.now() / 1000);
    if (!jwt || now - issued >= 3000 || now < issued) {
      const input = encode({ alg: 'ES256', kid: keyId }) + '.' + encode({ iss: 'TB8CC687M3', iat: now });
      jwt = input + '.' + sign('sha256', Buffer.from(input), { key, dsaEncoding: 'ieee-p1363' }).toString('base64url');
      issued = now;
    }
    return 'bearer ' + jwt;
  }

  return function send({ token, sound, preview }) {
    if (!session || session.closed || session.destroyed) {
      const current = dial('https://api.sandbox.push.apple.com');
      session = current;
      current.on('error', () => current.destroy());
      current.once('goaway', () => current.close());
    }
    const current = session;
    return new Promise((resolve, reject) => {
      const stream = current.request({
        ':method': 'POST', ':path': '/3/device/' + token, authorization: bearer(),
        'apns-topic': 'com.soflution.courly', 'apns-push-type': 'alert',
        'apns-priority': '10', 'apns-expiration': '0'
      });
      const timer = setTimeout(() => {
        reject(new Error('APNs timeout'));
        current.destroy();
      }, 6000);
      let headers;
      stream.on('response', value => { headers = value; });
      stream.on('error', () => {
        clearTimeout(timer);
        reject(new Error('APNs transport failure'));
        current.close();
      });
      stream.once('close', () => {
        clearTimeout(timer);
        reject(new Error('APNs disconnected'));
      });
      stream.on('end', () => {
        clearTimeout(timer);
        if (!headers) return reject(new Error('Missing APNs status'));
        resolve({ status: headers[':status'], retry: Number(headers['retry-after']) });
      });
      stream.resume();
      const aps = { alert: { 'loc-key': 'COURLY_NEW_MAIL' } };
      if (sound) aps.sound = 'Courly-Plume.wav';
      const payload = { aps };
      if (preview) {
        aps['mutable-content'] = 1;
        aps.alert.title = 'Courly';
        payload.mailbox = preview.mailbox;
        payload.item = preview.item;
      }
      stream.end(JSON.stringify(payload));
    });
  };
}
