import { describe, expect, it } from 'vitest';
import type { GraphMessageDetail } from './graph';
import { composeStart, parseRecipients } from './recipients';

describe('recipients field', () => {
	it('reads bare and named addresses, split by commas or semicolons', () => {
		expect(parseRecipients('lea@example.org; "Hugo B." <hugo@example.net>, Ines <ines@example.org>')).toEqual({
			recipients: [
				{ address: 'lea@example.org' },
				{ name: 'Hugo B.', address: 'hugo@example.net' },
				{ name: 'Ines', address: 'ines@example.org' }
			],
			invalid: []
		});
	});

	it('reports what is not an address and keeps one copy of a repeated one', () => {
		expect(parseRecipients('lea@example.org, LEA@example.org, nobody, a@b')).toEqual({
			recipients: [{ address: 'lea@example.org' }],
			invalid: ['nobody', 'a@b']
		});
		expect(parseRecipients('  ')).toEqual({ recipients: [], invalid: [] });
	});
});

describe('compose start', () => {
	const original: GraphMessageDetail = {
		id: 'm',
		subject: 'Planning',
		from: { emailAddress: { name: 'Lea', address: 'lea@example.org' } },
		toRecipients: [
			{ emailAddress: { name: 'Me', address: 'Me@example.com' } },
			{ emailAddress: { address: 'hugo@example.net' } }
		],
		ccRecipients: [
			{ emailAddress: { name: 'Ines', address: 'ines@example.org' } },
			{ emailAddress: { address: 'hugo@example.net' } }
		]
	};
	const own = ['me@example.com'];

	it('answers the sender alone', () => {
		expect(composeStart('reply', original, own)).toEqual({
			to: 'Lea <lea@example.org>',
			cc: '',
			subject: 'RE: Planning'
		});
	});

	it('answers everyone but the reader, nobody twice', () => {
		expect(composeStart('replyAll', original, own)).toEqual({
			to: 'Lea <lea@example.org>, hugo@example.net',
			cc: 'Ines <ines@example.org>',
			subject: 'RE: Planning'
		});
	});

	it('forwards to nobody yet and does not stack prefixes', () => {
		expect(composeStart('forward', original, own)).toEqual({ to: '', cc: '', subject: 'TR: Planning' });
		expect(composeStart('reply', { ...original, subject: 're: Planning' }, own).subject).toBe('re: Planning');
	});
});
