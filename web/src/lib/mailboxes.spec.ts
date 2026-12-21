import {expect, test, vi} from 'vitest';
import {linkedAccounts} from './mailboxes';
vi.mock('./auth', () => ({graphToken:vi.fn()}));

test('keeps every distinct mailbox and prefers the direct account', () => {
	const primary = {id:'direct',username:'first@example.org',mailboxId:'first'};
	const addresses = ['first','second','third','second'].map(subject => ({id:subject,email:subject+'@example.org',subject}));
	const rows = linkedAccounts([primary],addresses);
	expect(rows.map(row => row.id)).toEqual(['direct','vault:second','vault:third']);
	expect(rows[2].username).toBe('third@example.org');
});
