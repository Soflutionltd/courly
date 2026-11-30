/**
 * What protects the reader of a mail: tracking pixels taken out, links
 * cleaned of the parameters that tell the sender who clicked, links whose
 * text names another site than they open marked as such, and the signs that
 * a sender is not who it says. The rules are the desktop app's, kept few
 * and strict so a warning stays worth reading.
 */
import { getDomain, parse } from 'tldts';

const TRACKING_PARAMS = new Set([
	'utm_source',
	'utm_medium',
	'utm_campaign',
	'utm_term',
	'utm_content',
	'utm_id',
	'fbclid',
	'fb_action_ids',
	'fb_action_types',
	'fb_ref',
	'fb_source',
	'gclid',
	'gclsrc',
	'dclid',
	'mc_cid',
	'mc_eid',
	'_hsenc',
	'_hsmi',
	'__hstc',
	'__hsfp',
	'__hssc',
	'mkt_tok',
	'__s',
	'vero_id',
	'vero_conv',
	'msclkid'
]);

const TRACKER_PATHS = [
	'list-manage.com/track',
	'sendgrid.net/wf/open',
	'track.hubspot.com',
	'beacon.krxd.net',
	'mail.google.com/mail/u/0/images/cleardot.gif',
	'tse-mercury.com'
];
const TRACKER_SUBDOMAINS = ['open.', 'track.', 'pixel.', 'beacon.', 'trk.'];

/** Domains shared by strangers: a neighbour of one impersonates nobody. */
const MAILBOX_PROVIDERS = new Set([
	'gmail.com',
	'googlemail.com',
	'outlook.com',
	'hotmail.com',
	'live.com',
	'msn.com',
	'yahoo.com',
	'icloud.com',
	'me.com',
	'mac.com',
	'aol.com',
	'proton.me',
	'protonmail.com',
	'gmx.com',
	'gmx.net',
	'mail.com',
	'fastmail.com',
	'zoho.com'
]);

function decodeEntities(text: string): string {
	return text
		.replaceAll('&amp;', '&')
		.replaceAll('&#38;', '&')
		.replaceAll('&nbsp;', ' ')
		.replaceAll('&#160;', ' ')
		.replaceAll(' ', ' ')
		.replaceAll('​', '');
}

function escapeAttribute(text: string): string {
	return text.replaceAll('&', '&amp;').replaceAll('"', '&quot;').replaceAll('<', '&lt;').replaceAll('>', '&gt;');
}

/** Whether one `name=value` piece of a query string is a tracking parameter. */
function isTrackingSegment(segment: string): boolean {
	const rawName = segment.split('=')[0] ?? '';
	let name: string;
	try {
		name = decodeURIComponent(rawName.replaceAll('+', ' '));
	} catch {
		name = rawName;
	}
	return TRACKING_PARAMS.has(name.toLowerCase());
}

/**
 * The address without the parameters that tell the sender who clicked. Only
 * those parameters are cut out: every other character stays as written, so a
 * sign-in or reset token keeps its `+` and its escapes and still opens the
 * address the message contained.
 */
export function stripTrackingParams(address: string): string {
	let url: URL;
	try {
		url = new URL(address);
	} catch {
		return address;
	}
	if (url.protocol !== 'http:' && url.protocol !== 'https:') return address;
	const fragmentAt = address.indexOf('#');
	const beforeFragment = fragmentAt < 0 ? address : address.slice(0, fragmentAt);
	const fragment = fragmentAt < 0 ? '' : address.slice(fragmentAt);
	const queryAt = beforeFragment.indexOf('?');
	if (queryAt < 0) return address;
	const segments = beforeFragment.slice(queryAt + 1).split('&');
	const kept = segments.filter((segment) => !isTrackingSegment(segment));
	if (kept.length === segments.length) return address;
	return beforeFragment.slice(0, queryAt) + (kept.length > 0 ? `?${kept.join('&')}` : '') + fragment;
}

const HREF_ATTRIBUTE = /\bhref(\s*=\s*)("[^"]*"|'[^']*'|[^\s>]+)/gi;
const SAFE_LINK = /^(https?:|mailto:|tel:|#)/;

/** A link address as the browser would read it, to tell its scheme. */
function readAsBrowser(value: string): string {
	const decoded = value
		.replace(/&#x([0-9a-f]+);?/gi, (_, hex: string) => codePoint(Number.parseInt(hex, 16)))
		.replace(/&#(\d+);?/g, (_, decimal: string) => codePoint(Number.parseInt(decimal, 10)))
		.replace(/&colon;?/gi, ':')
		.replace(/&(tab|newline);?/gi, '');
	// Browsers drop tabs, line ends and other control characters from an address.
	return [...decoded]
		.filter((character) => (character.codePointAt(0) ?? 0) > LAST_CONTROL_OR_SPACE)
		.join('')
		.toLowerCase();
}

/** Space, and every control character below it. */
const LAST_CONTROL_OR_SPACE = 0x20;

/** The character of a numeric reference, or the replacement character when it names none. */
function codePoint(value: number): string {
	return Number.isInteger(value) && value > 0 && value <= 0x10ffff ? String.fromCodePoint(value) : '�';
}

/**
 * The markup with every link kept only when it opens a web page, a mail
 * address or a phone number. A mail's frame runs no script, but a link
 * clicked in it opens a new tab outside the frame: a `javascript:` or
 * `data:` address would run the sender's code there. Anything that is not
 * plainly one of the allowed kinds loses its address.
 */
export function withoutUnsafeLinks(html: string): string {
	return html.replace(HREF_ATTRIBUTE, (whole: string, _equals: string, quoted: string) => {
		const value = /^["']/.test(quoted) ? quoted.slice(1, -1) : quoted;
		return SAFE_LINK.test(readAsBrowser(value)) ? whole : 'data-blocked-href=""';
	});
}

function isKnownTracker(address: string): boolean {
	const lower = address.toLowerCase();
	if (TRACKER_PATHS.some((path) => lower.includes(path))) return true;
	const host = lower.split('://')[1]?.split('/')[0] ?? '';
	return TRACKER_SUBDOMAINS.some((prefix) => host.startsWith(prefix));
}

const IMG_TAG = /<img\b[^>]*>/gi;
const ATTRIBUTE = (name: string) => new RegExp(`\\b${name}\\s*=\\s*(?:"([^"]*)"|'([^']*)'|([^\\s>]+))`, 'i');
const SRC = ATTRIBUTE('src');
const WIDTH = ATTRIBUTE('width');
const HEIGHT = ATTRIBUTE('height');
const STYLE = ATTRIBUTE('style');

function attribute(tag: string, pattern: RegExp): string | undefined {
	const found = pattern.exec(tag);
	return found?.[1] ?? found?.[2] ?? found?.[3];
}

function isTiny(value: string | undefined): boolean {
	return value !== undefined && /^[01](?:px)?$/i.test(value.trim());
}

function isTrackingPixel(tag: string): boolean {
	const source = attribute(tag, SRC);
	if (!source || !/^https?:/i.test(source.trim())) return false;
	if (isKnownTracker(decodeEntities(source))) return true;
	if (isTiny(attribute(tag, WIDTH)) && isTiny(attribute(tag, HEIGHT))) return true;
	const style = attribute(tag, STYLE) ?? '';
	if (/\bdisplay\s*:\s*none\b/i.test(style) || /\bvisibility\s*:\s*hidden\b/i.test(style)) return true;
	return /\bwidth\s*:\s*[01]px/i.test(style) && /\bheight\s*:\s*[01]px/i.test(style);
}

/**
 * Takes out the images that show nothing and only report the opening.
 * Returns the markup and how many were removed.
 */
export function withoutTrackingPixels(html: string): { html: string; removed: number } {
	let removed = 0;
	const cleaned = html.replace(IMG_TAG, (tag) => {
		if (!isTrackingPixel(tag)) return tag;
		removed += 1;
		return '';
	});
	return { html: cleaned, removed };
}

const ANCHOR = /(<a\b[^>]*?\bhref\s*=\s*)(?:"([^"]*)"|'([^']*)')([^>]*>)([\s\S]*?)(<\/a\s*>)/gi;
const TAG = /<[^>]*>/g;
const SHOWN_ADDRESS = /^(?:https?:\/\/)?(?:[a-z0-9-]+\.)+[a-z]{2,}(?:[/?#]\S*)?$/i;

/** The site an address opens: its registrable domain, or its host. */
function siteOf(address: string): string | undefined {
	try {
		const url = new URL(address);
		if (url.protocol !== 'http:' && url.protocol !== 'https:') return undefined;
		return getDomain(url.hostname) ?? url.hostname;
	} catch {
		return undefined;
	}
}

/** The site a link text shows, when the text is nothing but a web address. */
function siteShownBy(text: string): string | undefined {
	const trimmed = text.trim();
	if (!SHOWN_ADDRESS.test(trimmed)) return undefined;
	const address = /^https?:\/\//i.test(trimmed) ? trimmed : `https://${trimmed}`;
	try {
		// A name whose ending is no public suffix (report.docx) is a file.
		const parsed = parse(new URL(address).hostname);
		return parsed.isIcann && parsed.domain ? parsed.domain : undefined;
	} catch {
		return undefined;
	}
}

export type DeceptiveLink = { shown: string; target: string };

/**
 * Cleans every link of its tracking parameters, and writes the real
 * destination after a link whose text names another site. The frame runs no
 * script, so the warning has to be in the markup itself.
 * `label` turns the destination into the words shown to the reader.
 */
export function safeLinks(
	html: string,
	label: (target: string) => string
): { html: string; deceptive: DeceptiveLink[] } {
	const deceptive: DeceptiveLink[] = [];
	const rewritten = html.replace(
		ANCHOR,
		(_match, open: string, double: string | undefined, single: string | undefined, rest: string, inner: string, close: string) => {
			const quote = double !== undefined ? '"' : "'";
			const address = stripTrackingParams(decodeEntities((double ?? single ?? '').trim()));
			const link = `${open}${quote}${escapeAttribute(address)}${quote}${rest}${inner}${close}`;
			const target = siteOf(address);
			const shown = siteShownBy(decodeEntities(inner.replace(TAG, '')));
			if (!target || !shown || shown === target) return link;
			deceptive.push({ shown, target });
			return (
				link +
				' <span style="display:inline-block;padding:0 6px;border-radius:4px;background:#fff4ce;' +
				`color:#7a4a00;font:12px/1.6 system-ui,sans-serif">${escapeAttribute(label(target))}</span>`
			);
		}
	);
	return { html: rewritten, deceptive };
}

export type SenderWarning =
	| { kind: 'lookalike'; domain: string; resembles: string }
	| { kind: 'nameShowsOtherAddress'; shown: string; actual: string }
	| { kind: 'unverified'; domain: string };

function addressDomain(address: string): string | undefined {
	const host = address.trim().toLowerCase().split('@').at(-1);
	if (!host || !address.includes('@')) return undefined;
	return getDomain(host) ?? undefined;
}

/** The reader's own domains, for the lookalike check. */
export function ownDomains(addresses: string[]): string[] {
	const domains = addresses
		.map(addressDomain)
		.filter((domain): domain is string => domain !== undefined && !MAILBOX_PROVIDERS.has(domain));
	return [...new Set(domains)].sort();
}

function skeleton(domain: string): string {
	return domain.replaceAll('rn', 'm').replaceAll('vv', 'w').replaceAll('0', 'o').replaceAll(/[1i]/g, 'l');
}

function withinOneEdit(a: string, b: string): boolean {
	const [short, long] = a.length <= b.length ? [a, b] : [b, a];
	if (long.length - short.length > 1) return false;
	let prefix = 0;
	while (prefix < short.length && short[prefix] === long[prefix]) prefix += 1;
	let suffix = 0;
	while (
		suffix < short.length - prefix &&
		short[short.length - 1 - suffix] === long[long.length - 1 - suffix]
	) {
		suffix += 1;
	}
	return long.length - prefix - suffix <= 1;
}

const MIN_GUARDED_NAME = 5;

function isLookalike(domain: string, own: string): boolean {
	if (domain === own) return false;
	if (skeleton(domain) === skeleton(own)) return true;
	return (own.split('.')[0]?.length ?? 0) >= MIN_GUARDED_NAME && withinOneEdit(domain, own);
}

function dmarcFailed(authResults: string | undefined): boolean {
	if (!authResults) return false;
	let failed = false;
	for (const found of authResults.toLowerCase().matchAll(/(?<![a-z0-9])dmarc=(pass|fail)/g)) {
		if (found[1] === 'pass') return false;
		failed = true;
	}
	return failed;
}

const NAME_ADDRESS = /[a-z0-9._%+-]+@(?:[a-z0-9-]+\.)+[a-z]{2,}/i;

/** The most serious reason to doubt this sender, if there is one. */
export function senderWarning(
	sender: { name?: string; address?: string; authResults?: string },
	own: string[]
): SenderWarning | undefined {
	const address = sender.address?.trim().toLowerCase();
	const domain = address ? addressDomain(address) : undefined;
	if (!address || !domain) return undefined;

	const resembles = own.find((candidate) => isLookalike(domain, candidate));
	if (resembles) return { kind: 'lookalike', domain, resembles };

	const shown = NAME_ADDRESS.exec(sender.name ?? '')?.[0].toLowerCase();
	const shownDomain = shown ? addressDomain(shown) : undefined;
	if (shown && shownDomain && shownDomain !== domain) {
		return { kind: 'nameShowsOtherAddress', shown, actual: address };
	}
	if (dmarcFailed(sender.authResults)) return { kind: 'unverified', domain };
	return undefined;
}
