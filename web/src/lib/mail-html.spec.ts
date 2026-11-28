import { describe, expect, it } from 'vitest';
import { escapeHtml, hasRemoteImages, mailDocument } from './mail-html';

describe('mail document', () => {
	it('blocks remote images until they are allowed', () => {
		const body = { contentType: 'html' as const, content: '<img src="https://tracker.example/p.gif">' };
		expect(mailDocument(body, false)).toContain("img-src data:;");
		expect(mailDocument(body, true)).toContain('img-src data: https: http:;');
	});

	it('escapes a plain-text body', () => {
		const document = mailDocument({ contentType: 'text', content: '<script>x</script>' }, false);
		expect(document).toContain('&lt;script&gt;x&lt;/script&gt;');
		expect(document).not.toContain('<script>');
	});

	it('finds remote images in tags and in CSS', () => {
		expect(hasRemoteImages("<IMG alt='' SRC='http://a.example/x.png'>")).toBe(true);
		expect(hasRemoteImages('<td style="background:url(https://a.example/bg.png)">')).toBe(true);
		expect(hasRemoteImages('<img src="data:image/png;base64,AAAA">')).toBe(false);
		expect(hasRemoteImages('<img src="cid:logo">')).toBe(false);
	});

	it('escapes quotes', () => {
		expect(escapeHtml(`"a" & 'b'`)).toBe('&quot;a&quot; &amp; &#39;b&#39;');
	});
});
