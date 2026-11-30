/**
 * Builds the document shown in a mail's frame. The frame is sandboxed with
 * no scripts and no same-origin access, and this document's own policy keeps
 * remote images (tracking pixels) blocked until the reader allows them, as
 * the desktop app does.
 */

import { safeLinks, withoutTrackingPixels, withoutUnsafeLinks } from './mail-safety';

const REMOTE_IMAGE = /<img\b[^>]*\bsrc\s*=\s*["']?\s*https?:/i;
const REMOTE_CSS_URL = /url\(\s*["']?\s*https?:/i;
const REMOTE_IMAGE_SRC = /(<img\b[^>]*?\s)src(\s*=\s*["']?\s*https?:)/gi;
const REMOTE_IMAGE_SRCSET = /(<(?:img|source)\b[^>]*?\s)srcset(\s*=)/gi;

/**
 * Takes remote image addresses out of the markup while images are blocked,
 * so the browser never asks for them. The frame's policy still blocks
 * anything left, such as a CSS background.
 */
export function withoutRemoteImages(html: string): string {
	return html.replace(REMOTE_IMAGE_SRC, '$1data-blocked-src$2').replace(REMOTE_IMAGE_SRCSET, '$1data-blocked-srcset$2');
}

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

/**
 * The markup of an HTML mail made safe to show: links that would run code
 * are disarmed, tracking pixels are gone even when images are allowed,
 * links have lost their tracking parameters, and a link whose text names
 * another site says where it really goes (`linkLabel` writes those words).
 */
function safeHtml(html: string, allowRemoteImages: boolean, linkLabel: (target: string) => string): string {
	const untracked = withoutTrackingPixels(withoutUnsafeLinks(html)).html;
	const linked = safeLinks(untracked, linkLabel).html;
	return allowRemoteImages ? linked : withoutRemoteImages(linked);
}

export function mailDocument(
	body: { contentType: 'html' | 'text'; content: string },
	allowRemoteImages: boolean,
	linkLabel: (target: string) => string = (target) => target
): string {
	const images = allowRemoteImages ? 'data: https: http:' : 'data:';
	const policy = `default-src 'none'; img-src ${images}; style-src 'unsafe-inline'; font-src data:`;
	const content =
		body.contentType === 'html'
			? safeHtml(body.content, allowRemoteImages, linkLabel)
			:`<pre style="white-space:pre-wrap;font:inherit;margin:0">${escapeHtml(body.content)}</pre>`;
	return (
		'<!doctype html><html><head><meta charset="utf-8">' +
		`<meta http-equiv="Content-Security-Policy" content="${policy}">` +
		'<base target="_blank">' +
		'<style>html{color-scheme:light}body{margin:16px 24px;font:13px/1.5 Inter,system-ui,sans-serif;' +
		'color:#242424;background:#fff;overflow-wrap:anywhere}img{max-width:100%;height:auto}</style>' +
		`</head><body>${content}</body></html>`
	);
}
