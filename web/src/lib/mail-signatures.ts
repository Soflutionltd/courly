import { blake3 } from '@noble/hashes/blake3.js';
import { bytesToHex } from '@noble/hashes/utils.js';
import DOMPurify from 'dompurify';

type Signature = {
	id: string;
	body_html: string;
	body_text: string | null;
	is_default: boolean;
	is_reply_default: boolean;
	sort_order: number;
};

type Page<T> = { value: T[]; '@odata.nextLink'?: string };
type Read = <T>(path: string) => Promise<T>;

async function pages<T>(read: Read, first: string): Promise<T[]> {
	const items: T[] = [];
	const visited = new Set<string>();
	let path: string | undefined = first;
	while (path) {
		if (visited.has(path)) throw new Error('Repeated mailbox page');
		visited.add(path);
		const page: Page<T> = await read(path);
		items.push(...page.value);
		path = page['@odata.nextLink'];
		if (path && !path.startsWith('https://graph.microsoft.com/v1.0/me/mailFolders')) {
			throw new Error('Invalid mailbox page');
		}
	}
	return items;
}

export async function readSignatures(read: Read): Promise<Signature[]> {
	const folders = await pages<{ id: string; displayName: string; isHidden: boolean }>(
		read, '/me/mailFolders?includeHiddenFolders=true&$select=id,displayName,isHidden&$top=250'
	);
	const folder = folders.find(item => item.isHidden && item.displayName === 'Courly');
	if (!folder) return [];
	const docs = await pages<{ subject: string; lastModifiedDateTime: string; body: { content: string } }>(
		read, `/me/mailFolders/${encodeURIComponent(folder.id)}/messages?$select=subject,lastModifiedDateTime,body&$top=100&$filter=subject%20eq%20%27signatures%27`
	);
	const latest = docs.filter(item => item.subject === 'signatures')
		.sort((left, right) => right.lastModifiedDateTime.localeCompare(left.lastModifiedDateTime))[0];
	if (!latest) return [];
	const packed = latest.body.content.replace(/\s/g, '');
	if (packed.length > 2796204) throw new Error('Signature document too large');
	const bytes = Uint8Array.from(atob(packed), char => char.charCodeAt(0));
	const doc = JSON.parse(new TextDecoder('utf-8', { fatal: true }).decode(bytes)) as {
		version: unknown; signatures: Signature[];
	} | null;
	const ids = new Set<string>();
	if (doc?.version !== 1 || !Array.isArray(doc.signatures)) throw new Error('Unknown signature format');
	for (const entry of doc.signatures) {
		if (!entry || typeof entry.id !== 'string' || !entry.id || ids.has(entry.id)
			|| typeof entry.body_html !== 'string' || (entry.body_text != null && typeof entry.body_text !== 'string')
			|| typeof entry.is_default !== 'boolean' || typeof entry.is_reply_default !== 'boolean'
			|| !Number.isSafeInteger(entry.sort_order)) throw new Error('Invalid signature');
		ids.add(entry.id);
	}
	return doc.signatures;
}

export function selectSignature(entries: Signature[], reply: boolean, recipient?: string) {
	const address = recipient?.trim().toLowerCase();
	const ordered = [...entries].sort((left, right) => left.sort_order - right.sort_order || left.id.localeCompare(right.id));
	if (address?.includes('@')) {
		for (const key of [address, address.slice(address.lastIndexOf('@'))]) {
			const hash = bytesToHex(blake3(new TextEncoder().encode(key)));
			const match = ordered.find(entry => entry.body_html.startsWith(`<!--courly-rule:${hash}-->`));
			if (match) return match;
		}
	}
	return (reply ? ordered.find(entry => entry.is_reply_default) : undefined)
		?? ordered.find(entry => entry.is_default);
}

function asHtml(text: string) {
	return text.replaceAll('&', '&amp;').replaceAll('<', '&lt;').replaceAll('>', '&gt;').replace(/\r?\n/g, '<br>');
}

export function composeHtml(text: string, signature?: Signature) {
	const body = asHtml(text);
	if (!signature) return body;
	const clean = DOMPurify.sanitize(signature.body_html, {
		ALLOWED_TAGS: ['div','p','span','br','strong','b','em','i','u','a','img','table','tbody','tr','td','font','small'],
		ALLOWED_ATTR: ['style','href','src','width','height','alt','color','size','face','align','valign','cellspacing','cellpadding'],
		RETURN_DOM_FRAGMENT: true, ALLOW_DATA_ATTR: false, ALLOW_ARIA_ATTR: false,
		ALLOWED_URI_REGEXP: /^(?:https?:|mailto:|tel:)/i
	});
	if (!clean) throw new Error('Signature could not be sanitized');
	// Keep the typography of a desktop signature, never background URLs or positioning.
	for (const element of clean.querySelectorAll<HTMLElement>('[style]')) {
		const declarations = element.style;
		const properties = ['font-family','font-size','font-weight','font-style','color','background-color',
			'text-align','text-decoration','line-height','vertical-align','border-collapse','padding','margin'];
		const safe = properties.map(property => [property, declarations.getPropertyValue(property)]);
		element.removeAttribute('style');
		for (const [property, value] of safe) {
			if (value && !/[()\\]|url|expression|@/i.test(value)) element.style.setProperty(property, value);
		}
	}
	for (const image of clean.querySelectorAll('img')) {
		if (!/^(?:https?:\/\/|data:image\/(?:png|jpeg|gif|webp);base64,)/i.test(image.getAttribute('src') ?? '')) {
			image.replaceWith(image.alt);
		}
	}
	const wrapper = document.createElement('template');
	wrapper.content.append(clean);
	const footer = wrapper.innerHTML.trim() || asHtml(signature.body_text ?? '');
	return footer ? `${body}<br><br><div>${footer}</div>` : body;
}

export function withHistory(content: string, history: string): string {
	const separator = '<hr style="display:block;width:100%;height:0;border:0;border-top:1px solid #b8c2ce;margin:16px 0">';
	const opening = /<body\b[^>]*>/i.exec(history);
	const position = opening ? opening.index + opening[0].length : 0;
	const previous = history.slice(position).replace(/^(?:\s|<br\s*\/?>|<div id="appendonsend"><\/div>)*<hr\b[^>]*>/i, '');
	return history.slice(0, position) + content + separator + previous;
}
