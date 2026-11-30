import { describe, expect, it } from 'vitest';
import { mailDocument } from './mail-html';
import { ownDomains, safeLinks, senderWarning, stripTrackingParams, withoutTrackingPixels } from './mail-safety';

const label = (target: string) => `opens ${target}`;

describe('tracking', () => {
	it('strips tracking parameters and keeps the rest', () => {
		expect(stripTrackingParams('https://example.com/p?utm_source=mail&id=5#top')).toBe(
			'https://example.com/p?id=5#top'
		);
		expect(stripTrackingParams('https://example.com/p?UTM_SOURCE=x&fbclid=y')).toBe('https://example.com/p');
		expect(stripTrackingParams('mailto:a@example.org?utm_source=x')).toBe('mailto:a@example.org?utm_source=x');
		expect(stripTrackingParams('not a url')).toBe('not a url');
	});

	it('removes invisible images and known trackers, and keeps real pictures', () => {
		const html =
			'<img src="https://cdn.example.com/logo.png" width="200" height="40">' +
			'<img src="https://mail.example.com/o?id=1" width="1" height="1">' +
			'<img style="display:none" src="https://mail.example.com/hidden.gif">' +
			'<img src="https://track.example.com/open.gif">' +
			'<img src="data:image/gif;base64,AA" width="1" height="1">';
		const cleaned = withoutTrackingPixels(html);
		expect(cleaned.removed).toBe(3);
		expect(cleaned.html).toContain('cdn.example.com/logo.png');
		expect(cleaned.html).toContain('data:image/gif');
		expect(cleaned.html).not.toContain('mail.example.com');
		expect(cleaned.html).not.toContain('track.example.com');
	});

	it('leaves tracking pixels out of the document even when images are allowed', () => {
		const html = '<img src="https://cdn.example.com/a.png"><img src="https://mail.example.com/o" width="1" height="1">';
		const shown = mailDocument({ contentType: 'html', content: html }, true);
		expect(shown).toContain('cdn.example.com/a.png');
		expect(shown).not.toContain('mail.example.com/o');
	});
});

describe('links', () => {
	it('marks a link whose text names another site', () => {
		const html = '<p><a href="https://login.example.net/a?x=1&amp;utm_source=m"><b>www.example.org</b></a></p>';
		const result = safeLinks(html, label);
		expect(result.deceptive).toEqual([{ shown: 'example.org', target: 'example.net' }]);
		expect(result.html).toContain('href="https://login.example.net/a?x=1"');
		expect(result.html).toContain('opens example.net');
	});

	it('leaves honest links unmarked', () => {
		const html =
			'<a href="https://www.example.org/login">https://example.org/login</a>' +
			'<a href="https://click.example.net/x">Read the report.</a>' +
			"<a href='https://click.example.net/z'>report.docx</a>" +
			'<a href="mailto:a@example.org">www.example.org</a>';
		const result = safeLinks(html, label);
		expect(result.deceptive).toEqual([]);
		expect(result.html).not.toContain('opens ');
		expect(result.html).toContain("href='https://click.example.net/z'");
	});

	it('escapes the destination it writes', () => {
		const html = '<a href="https://example.net/?q=%22%3E">example.org</a>';
		const result = safeLinks(html, (target) => `opens <${target}>`);
		expect(result.html).toContain('opens &lt;example.net&gt;');
	});
});

describe('sender warning', () => {
	const own = ownDomains(['lea@courly-mail.com', 'lea@gmail.com']);

	it('guards the own domains, mailbox providers left out', () => {
		expect(own).toEqual(['courly-mail.com']);
		expect(senderWarning({ name: 'Marc', address: 'marc@courly-mail.com' }, own)).toBeUndefined();
	});

	it('reports a near copy of an own domain', () => {
		for (const address of ['m@courly-mai1.com', 'm@courlymail.com', 'm@courly-rnail.com']) {
			expect(senderWarning({ name: 'Marc', address }, own)?.kind, address).toBe('lookalike');
		}
		expect(senderWarning({ name: 'Shop', address: 'news@shop.com' }, own)).toBeUndefined();
	});

	it('reports a name that shows an address of another domain', () => {
		expect(senderWarning({ name: 'billing@example.org', address: 'x@example.net' }, own)).toEqual({
			kind: 'nameShowsOtherAddress',
			shown: 'billing@example.org',
			actual: 'x@example.net'
		});
		expect(senderWarning({ name: 'billing@example.org', address: 'b@mail.example.org' }, own)).toBeUndefined();
	});

	it('reports a DMARC failure unless another check passed', () => {
		const sender = { name: 'Bank', address: 'a@example.org' };
		expect(senderWarning({ ...sender, authResults: 'mx; spf=pass; dmarc=fail action=none' }, own)).toEqual({
			kind: 'unverified',
			domain: 'example.org'
		});
		expect(senderWarning({ ...sender, authResults: 'mx; dmarc=fail; arc; dmarc=pass' }, own)).toBeUndefined();
		expect(senderWarning({ ...sender, authResults: 'mx; dkim=pass' }, own)).toBeUndefined();
	});
});
