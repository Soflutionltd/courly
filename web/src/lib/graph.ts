const GRAPH_ROOT = 'https://graph.microsoft.com/v1.0';
const MAX_THROTTLE_RETRIES = 3;

export class GraphError extends Error {
	constructor(
		readonly status: number,
		readonly code: string,
		message: string
	) {
		super(message);
		this.name = 'GraphError';
	}
}

export type TokenSource = () => Promise<string>;

type GraphErrorBody = { error?: { code?: string; message?: string } };

function sleep(ms: number): Promise<void> {
	return new Promise((resolve) => setTimeout(resolve, ms));
}

function retryDelayMs(response: Response, attempt: number): number {
	const header = Number(response.headers.get('Retry-After'));
	return Number.isFinite(header) && header > 0 ? header * 1000 : 2 ** attempt * 1000;
}

/** One Graph request. Waits and retries when Microsoft throttles. */
export async function graphFetch(
	token: TokenSource,
	pathOrUrl: string,
	init: RequestInit = {}
): Promise<Response> {
	const url = pathOrUrl.startsWith('https://') ? pathOrUrl : `${GRAPH_ROOT}${pathOrUrl}`;
	if (new URL(url).origin !== "https://graph.microsoft.com") throw new GraphError(400, "InvalidGraphLink", "Microsoft Graph");
	for (let attempt = 0; ; attempt++) {
		const headers = new Headers(init.headers);
		headers.set('Authorization', `Bearer ${await token()}`);
		const response = await fetch(url, { ...init, headers, redirect: "error" });
		if (response.ok) return response;

		const throttled = response.status === 429 || response.status === 503 || response.status === 504;
		if (throttled && (init.method !== 'POST' || response.status === 429) && attempt < MAX_THROTTLE_RETRIES) {
			await sleep(retryDelayMs(response, attempt));
			continue;
		}
		const body = (await response.json().catch(() => ({}))) as GraphErrorBody;
		throw new GraphError(
			response.status,
			body.error?.code ?? 'unknown',
			body.error?.message ?? `Microsoft Graph answered ${response.status}`
		);
	}
}

export async function graphJson<T>(
	token: TokenSource,
	pathOrUrl: string,
	init: RequestInit = {}
): Promise<T> {
	const response = await graphFetch(token, pathOrUrl, init);
	return (await response.json()) as T;
}

export type GraphFolder = {
	id: string;
	displayName: string;
	parentFolderId: string;
	unreadItemCount: number;
	totalItemCount: number;
};

export type GraphRecipient = { emailAddress?: { name?: string; address?: string } };

export type GraphMessage = {
	categories?: string[];
	isDraft?: boolean;
	id: string;
	subject?: string | null;
	from?: GraphRecipient | null;
	receivedDateTime?: string;
	isRead?: boolean;
	bodyPreview?: string;
	hasAttachments?: boolean;
	flag?: { flagStatus?: string };
	conversationId?: string;
	'@removed'?: { reason: string };
};

export type GraphMessageDetail = {
	categories?: string[];
	uniqueBody?: { contentType: 'html' | 'text'; content: string };
	id: string;
	subject?: string | null;
	from?: GraphRecipient | null;
	toRecipients?: GraphRecipient[];
	ccRecipients?: GraphRecipient[];
	receivedDateTime?: string;
	body?: { contentType: 'html' | 'text'; content: string };
	/** Absent on a message the mailbox wrote itself (drafts, sent items). */
	internetMessageHeaders?: { name: string; value: string }[];
};

/** The receiving server's verdicts on who sent the message, when recorded. */
export function authenticationResults(detail: GraphMessageDetail): string | undefined {
	const values = (detail.internetMessageHeaders ?? [])
		.filter((header) => header.name.toLowerCase() === 'authentication-results')
		.map((header) => header.value);
	return values.length > 0 ? values.join('; ') : undefined;
}

type Page<T> = { value: T[]; '@odata.nextLink'?: string; '@odata.deltaLink'?: string };

export async function listTopFolders(token: TokenSource): Promise<GraphFolder[]> {
	const folders: GraphFolder[] = [];
	let next: string | undefined =
		'/me/mailFolders?$top=250&$select=id,displayName,parentFolderId,unreadItemCount,totalItemCount';
	while (next) {
		const page: Page<GraphFolder> = await graphJson(token, next);
		folders.push(...page.value);
		next = page['@odata.nextLink'];
	}
	return folders;
}

export const FOLDER_ROLES = ['inbox', 'drafts', 'sentitems', 'archive', 'junkemail', 'deleteditems'] as const;
export type FolderRole = (typeof FOLDER_ROLES)[number];

// Exchange runs at most 4 requests at once per mailbox and app, and runs the
// requests of a batch in parallel: batches stay under that.
const BATCH_SIZE = 3;

type BatchResponse = {
	id: string;
	status: number;
	headers?: Record<string, string>;
	body?: { id?: string; error?: { code?: string; message?: string } };
};

async function wellKnownBatch(token: TokenSource, roles: FolderRole[]): Promise<BatchResponse[]> {
	for (let attempt = 0; ; attempt++) {
		const answer = await graphJson<{ responses: BatchResponse[] }>(token, '/$batch', {
			method: 'POST',
			headers: { 'Content-Type': 'application/json' },
			body: JSON.stringify({
				requests: roles.map((role) => ({ id: role, method: 'GET', url: `/me/mailFolders/${role}?$select=id` }))
			})
		});
		const throttled = answer.responses.filter((response) => response.status === 429 || response.status >= 500);
		if (throttled.length === 0) return answer.responses;
		if (attempt >= MAX_THROTTLE_RETRIES) {
			const first = throttled[0];
			throw new GraphError(
				first?.status ?? 503,
				first?.body?.error?.code ?? 'unknown',
				first?.body?.error?.message ?? 'Microsoft Graph kept refusing the folder lookup'
			);
		}
		const header = Number(throttled[0]?.headers?.['Retry-After']);
		await sleep(Number.isFinite(header) && header > 0 ? header * 1000 : 2 ** attempt * 1000);
	}
}

/**
 * The id of each well-known folder the mailbox has. Only a 404 means the
 * mailbox has no such folder; any other failure is an error, never a
 * folder silently losing its role.
 */
export async function wellKnownFolderIds(token: TokenSource): Promise<Map<string, FolderRole>> {
	const roles = new Map<string, FolderRole>();
	for (let start = 0; start < FOLDER_ROLES.length; start += BATCH_SIZE) {
		const responses = await wellKnownBatch(token, FOLDER_ROLES.slice(start, start + BATCH_SIZE));
		for (const response of responses) {
			const role = FOLDER_ROLES.find((candidate) => candidate === response.id);
			if (!role || response.status === 404) continue;
			if (response.status !== 200 || !response.body?.id) {
				throw new GraphError(
					response.status,
					response.body?.error?.code ?? 'unknown',
					response.body?.error?.message ?? `Microsoft Graph could not find the ${role} folder`
				);
			}
			roles.set(response.body.id, role);
		}
	}
	return roles;
}

export const MESSAGE_FIELDS =
	'subject,from,receivedDateTime,isRead,bodyPreview,hasAttachments,flag,conversationId,categories';

export type DeltaPage = { messages: GraphMessage[]; next?: string; deltaLink?: string };

/**
 * One page of changes in a folder. Without a link, starts a new delta that
 * covers the messages received since `since`.
 */
export async function messageDeltaPage(
	token: TokenSource,
	folderId: string,
	link: string | undefined,
	since: Date
): Promise<DeltaPage> {
	const url =
		link ??
		`/me/mailFolders/${encodeURIComponent(folderId)}/messages/delta?$select=${MESSAGE_FIELDS}` +
			`&$filter=receivedDateTime+ge+${since.toISOString()}&$orderby=receivedDateTime+desc`;
	const page = await graphJson<Page<GraphMessage>>(token, url, {
		headers: { Prefer: 'odata.maxpagesize=100' }
	});
	return { messages: page.value, next: page['@odata.nextLink'], deltaLink: page['@odata.deltaLink'] };
}

export async function messageDetail(token: TokenSource, id: string): Promise<GraphMessageDetail> {
	return graphJson(
		token,
		`/me/messages/${encodeURIComponent(id)}?$select=subject,from,toRecipients,ccRecipients,receivedDateTime,body,uniqueBody,categories,internetMessageHeaders`,
		{ headers: { Prefer: 'outlook.body-content-type="html"' } }
	);
}

export async function setRead(token: TokenSource, id: string, isRead: boolean): Promise<void> {
	await graphFetch(token, `/me/messages/${encodeURIComponent(id)}`, {
		method: 'PATCH',
		headers: { 'Content-Type': 'application/json' },
		body: JSON.stringify({ isRead })
	});
}

function jsonPost(body: unknown): RequestInit {
	return { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body) };
}

/**
 * Moves a message to the Archive or Deleted Items folder of its mailbox.
 * Nothing is ever deleted for good from here: a deleted message can be
 * taken back out of Deleted Items.
 */
export async function moveMessage(
	token: TokenSource,
	id: string,
	destination: 'archive' | 'deleteditems'
): Promise<void> {
	await graphFetch(token, `/me/messages/${encodeURIComponent(id)}/move`, jsonPost({ destinationId: destination }));
}

/** A message found by a search, with the folder it lives in. */
export type GraphFoundMessage = GraphMessage & { parentFolderId?: string };

/** How many messages a search shows. */
export const SEARCH_LIMIT = 50;

/** The messages of the whole mailbox that match `query`, best matches first. */
export async function searchMessages(token: TokenSource, query: string): Promise<GraphFoundMessage[]> {
	// Graph reads the search text as a quoted phrase: a quote or a backslash
	// inside it would end the phrase early.
	const phrase = query.replace(/["\\]/g, ' ').trim();
	const page = await graphJson<Page<GraphFoundMessage>>(
		token,
		`/me/messages?$search=${encodeURIComponent(`"${phrase}"`)}&$top=${SEARCH_LIMIT}` +
			`&$select=${MESSAGE_FIELDS},parentFolderId`
	);
	return page.value;
}

export type Recipient = { name?: string; address: string };

function toGraphRecipients(recipients: Recipient[]): GraphRecipient[] {
	return recipients.map((recipient) => ({
		emailAddress: recipient.name ? { name: recipient.name, address: recipient.address } : { address: recipient.address }
	}));
}

export type OutgoingMail = { to: Recipient[]; cc: Recipient[]; subject: string; text: string };

async function signedHtml(token: TokenSource, mail: OutgoingMail, reply: boolean) {
	const { composeHtml, readSignatures, selectSignature } = await import('./mail-signatures');
	const entries = await readSignatures(<T>(path: string) => graphJson<T>(token, path, {
		headers: { Prefer: 'outlook.body-content-type="text"' }
	}));
	return composeHtml(mail.text, selectSignature(entries, reply, mail.to.length === 1 ? mail.to[0].address : undefined));
}

function messageFields(mail: OutgoingMail, content: string) {
	return {
		subject: mail.subject,
		body: { contentType: 'HTML', content },
		toRecipients: toGraphRecipients(mail.to),
		ccRecipients: toGraphRecipients(mail.cc)
	};
}

export async function sendMail(token: TokenSource, mail: OutgoingMail): Promise<void> {
	const content = await signedHtml(token, mail, false);
	await graphFetch(token, '/me/sendMail', jsonPost({ message: messageFields(mail, content) }));
}

export type AnswerKind = 'reply' | 'replyAll' | 'forward';

type ReplyDraft = { id: string; body: { contentType: string; content: string } };
export type ReplyAttempt = { draft?: ReplyDraft };

// Let Exchange construct the conversation, original body and forwarded attachments.
export async function answerMessage(
	token: TokenSource,
	id: string,
	kind: AnswerKind,
	mail: OutgoingMail,
	attempt: ReplyAttempt = {}
): Promise<void> {
	const content = await signedHtml(token, mail, true);
	const action = {reply: 'createReply', replyAll: 'createReplyAll', forward: 'createForward'}[kind];
	let draft = attempt.draft ??= await graphJson<ReplyDraft>(
		token, `/me/messages/${encodeURIComponent(id)}/${action}`, jsonPost({})
	);
	if (!draft.id) {
		delete attempt.draft;
		throw new Error('Missing Exchange draft ID');
	}
	const path = `/me/messages/${encodeURIComponent(draft.id)}`;
	const hasHistory = (value: ReplyDraft) =>
		value.body?.contentType?.toLowerCase() === 'html' && value.body.content?.trim();
	if (!hasHistory(draft)) {
		const refreshed = await graphJson<ReplyDraft>(token, `${path}?$select=id,body`, {
			headers: { Prefer: 'outlook.body-content-type="html"' }
		});
		if (refreshed.id !== draft.id || !hasHistory(refreshed)) {
			throw new Error('Missing quoted message in Exchange draft');
		}
		draft = attempt.draft = refreshed;
	}
	const { withHistory } = await import('./mail-signatures');
	const message = messageFields(mail, withHistory(content, draft.body.content));
	await graphFetch(token, path, { ...jsonPost(message), method: 'PATCH' });
	await graphFetch(token, path + '/send', { method: 'POST' });
}

export async function messagesFromSender(token: TokenSource, address: string): Promise<GraphFoundMessage[]> {
	const sender = address.trim().toLowerCase();
	const filter = new URLSearchParams({
		$filter: "from/emailAddress/address eq '" + sender.replaceAll("'", "''") + "'",
		$select: MESSAGE_FIELDS + ',parentFolderId', $top: '100'
	});
	let next: string | undefined = GRAPH_ROOT + '/me/messages?' + filter.toString();
	const found = new Map<string, GraphFoundMessage>();
	const seen = new Set<string>();
	while (next) {
		if (!next.startsWith(GRAPH_ROOT + '/me/messages?') || seen.has(next)) throw new Error('Invalid message page');
		seen.add(next);
		const page: Page<GraphFoundMessage> = await graphJson(token, next);
		for (const message of page.value) {
			if (message.id && message.from?.emailAddress?.address?.toLowerCase() === sender) found.set(message.id,message);
		}
		next = page['@odata.nextLink'];
	}
	return [...found.values()].sort((first, second) => (second.receivedDateTime ?? '').localeCompare(first.receivedDateTime ?? ''));
}
