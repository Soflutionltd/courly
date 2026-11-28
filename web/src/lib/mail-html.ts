/**
 * Builds the document shown in a mail's frame. The frame is sandboxed with
 * no scripts and no same-origin access, and this document's own policy keeps
 * remote images (tracking pixels) blocked until the reader allows them, as
 * the desktop app does.
 */

const REMOTE_IMAGE = /<img\b[^>]*\bsrc\s*=\s*["']?\s*https?:/i;
const REMOTE_CSS_URL = /url\(\s*["']?\s*https?:/i;

export function hasRemoteImages(html: string): boolean {
	return REMOTE_IMAGE.test(html) || REMOTE_CSS_URL.test(html);
}

export function escapeHtml(text: string): string {
	return text
		.replaceAll('&', '&amp;')
		.replaceAll('<', '&lt;')
		.replaceAll('>', '&gt;')
		.replaceAll('"', '&quot;')
		.replaceAll("'", '&#39;');
}

export function mailDocument(
	body: { contentType: 'html' | 'text'; content: string },
	allowRemoteImages: boolean
): string {
	const images = allowRemoteImages ? 'data: https: http:' : 'data:';
	const policy = `default-src 'none'; img-src ${images}; style-src 'unsafe-inline'; font-src data:`;
	const content =
		body.contentType === 'html'
			? body.content
			: `<pre style="white-space:pre-wrap;font:inherit;margin:0">${escapeHtml(body.content)}</pre>`;
	return (
		'<!doctype html><html><head><meta charset="utf-8">' +
		`<meta http-equiv="Content-Security-Policy" content="${policy}">` +
		'<base target="_blank">' +
		'<style>html{color-scheme:light}body{margin:16px 24px;font:13px/1.5 Inter,system-ui,sans-serif;' +
		'color:#242424;background:#fff;overflow-wrap:anywhere}img{max-width:100%;height:auto}</style>' +
		`</head><body>${content}</body></html>`
	);
}
