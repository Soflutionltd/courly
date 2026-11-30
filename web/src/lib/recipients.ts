import type { AnswerKind, GraphMessageDetail, GraphRecipient, Recipient } from './graph';

const ADDRESS = /^[^\s@<>,;"]+@[^\s@<>,;"]+\.[^\s@<>,;"]+$/;

export type ParsedRecipients = { recipients: Recipient[]; invalid: string[] };

/**
 * Reads a recipients field: addresses separated by commas or semicolons,
 * each either bare or written `Name <address>`. What is not an address is
 * reported, never dropped in silence.
 */
export function parseRecipients(field: string): ParsedRecipients {
	const recipients: Recipient[] = [];
	const invalid: string[] = [];
	for (const raw of field.split(/[,;\n]/)) {
		const entry = raw.trim();
		if (!entry) continue;
		const named = /^(.*)<([^<>]+)>$/.exec(entry);
		const address = (named ? (named[2] ?? '') : entry).trim();
		const name = named ? (named[1] ?? '').trim().replace(/^"|"$/g, '') : '';
		if (!ADDRESS.test(address)) {
			invalid.push(entry);
			continue;
		}
		if (recipients.some((known) => known.address.toLowerCase() === address.toLowerCase())) continue;
		recipients.push(name ? { name, address } : { address });
	}
	return { recipients, invalid };
}

function fieldOf(recipients: GraphRecipient[], without: string[]): string {
	const skipped = new Set(without.map((address) => address.toLowerCase()));
	const seen = new Set<string>();
	const entries: string[] = [];
	for (const recipient of recipients) {
		const address = recipient.emailAddress?.address;
		if (!address) continue;
		const key = address.toLowerCase();
		if (skipped.has(key) || seen.has(key)) continue;
		seen.add(key);
		const name = recipient.emailAddress?.name;
		entries.push(name && name !== address ? `${name} <${address}>` : address);
	}
	return entries.join(', ');
}

function prefixed(prefix: string, subject: string): string {
	return subject.toLowerCase().startsWith(prefix.toLowerCase()) ? subject : `${prefix} ${subject}`.trim();
}

export type ComposeStart = { to: string; cc: string; subject: string };

/**
 * The fields a reply or a forward opens with. A reply goes to the sender; a
 * reply to all also keeps the other people of the message, the reader's own
 * addresses left out; a forward starts with nobody.
 */
export function composeStart(kind: AnswerKind, original: GraphMessageDetail, ownAddresses: string[]): ComposeStart {
	const subject = original.subject ?? '';
	if (kind === 'forward') return { to: '', cc: '', subject: prefixed('TR:', subject) };
	const sender = original.from ? [original.from] : [];
	if (kind === 'reply') return { to: fieldOf(sender, []), cc: '', subject: prefixed('RE:', subject) };
	const senderAddress = original.from?.emailAddress?.address;
	const alreadyTo = [...ownAddresses, ...(senderAddress ? [senderAddress] : [])];
	const to = fieldOf([...sender, ...(original.toRecipients ?? [])], ownAddresses);
	const toAddresses = [...alreadyTo, ...(original.toRecipients ?? []).map((r) => r.emailAddress?.address ?? '')];
	return {
		to,
		cc: fieldOf(original.ccRecipients ?? [], toAddresses),
		subject: prefixed('RE:', subject)
	};
}
