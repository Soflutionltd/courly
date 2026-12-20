import { execFile } from 'node:child_process';
import { createHash } from 'node:crypto';

const digest = value => createHash('sha256').update(value).digest('hex');
const minute = 60000;

export function imapStatus(account) {
  return new Promise((resolve, reject) => {
    const child = execFile('/usr/bin/python3', ['-I', 'inbox.py'],
      { timeout: 20000, maxBuffer: 1024, env: {} }, (error, stdout) => {
        if (!error && /^\[\d+, \d+\]\s*$/.test(stdout)) return resolve(JSON.parse(stdout));
        reject(new Error('IMAP unavailable'));
      });
    child.stdin.on('error', () => reject(new Error('IMAP unavailable')));
    child.stdin.end(JSON.stringify(account));
  });
}

export function prepare(accounts, previous, now) {
  if (!Array.isArray(accounts) || accounts.length > 100) throw new Error('Invalid accounts');
  const ids = new Set();
  return accounts.map(account => {
    if (!account || typeof account.id !== 'string' || !account.id || ids.has(account.id))
      throw new Error('Invalid account');
    if (account.kind === 'imap') {
      if (![993,143].includes(account.port) || !['tls','starttls'].includes(account.security) ||
          ![account.user, account.password, account.host].every(field => typeof field === 'string' && field.length > 0))
        throw new Error('Invalid IMAP account');
    } else if (account.kind !== 'graph' || !account.refresh ||
        account.client !== '178b55ed-5064-4094-a26e-c081f946e49c' ||
        account.scope !== 'https://graph.microsoft.com/Mail.ReadWrite offline_access') {
      throw new Error('Invalid provider');
    }
    ids.add(account.id);
    const fingerprint = digest(JSON.stringify(account));
    const old = previous?.find(entry => entry.account.id === account.id);
    if (old?.fingerprint === fingerprint) return old;
    return { fingerprint, account, next: now, created: now, failures: 0 };
  });
}

// Commit against the current registration. A late check cannot restore a
// deleted mailbox, obsolete password, or superseded phone token.
export function scheduler({ devices, update, now, send, inspect = imapStatus, renew }) {
  const running = new Set();
  async function check(id, entry) {
    const current = () => devices.get(id)?.monitors?.includes(entry);
    const key = id + ':' + entry.account.id;
    if (running.has(key) || running.size >= 5 || entry.next > now()) return;
    running.add(key);
    try {
      let patch;
      if (entry.account.kind === 'imap') {
        const [validity, nextUid] = await inspect(entry.account);
        if (!current()) return;
        if (entry.validity === validity && nextUid > entry.nextUid) {
          const device = devices.get(id);
          const { status } = await send(device);
          if (!current()) return;
          if (status === 410 && devices.get(id) === device) return update(id);
          if (status !== 200) throw new Error('Push refused');
        }
        patch = { validity, nextUid, next: now() + minute };
      } else {
        patch = await renew(entry, id);
      }
      if (current()) save(id, entry, { ...patch, failures: 0, success: now() });
    } catch {
      const failures = entry.failures + 1;
      if (current()) save(id, entry, { failures, next: now() + minute * Math.min(60, 2 ** failures) });
    } finally {
      running.delete(key);
    }
  }
  function save(id, entry, patch) {
    const device = devices.get(id);
    const monitors = device.monitors.map(row => row === entry ? { ...row, ...patch } : row);
    const retained = monitors.filter(row => now() - (row.success ?? row.created) < 30 * 86400000);
    if (!retained.length && !device.subscriptions.length) return update(id);
    update(id, { ...device, monitors: retained,
      expires: patch.success ? now() + 30 * 86400000 : device.expires });
  }
  return async () => {
    const jobs = [];
    for (const [id, device] of devices) {
      for (const entry of device.monitors ?? []) jobs.push(check(id, entry));
    }
    await Promise.all(jobs);
  };
}
