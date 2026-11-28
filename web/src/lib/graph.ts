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
	for (let attempt = 0; ; attempt++) {
		const headers = new Headers(init.headers);
		headers.set('Authorization', `Bearer ${await token()}`);
		const response = await fetch(url, { ...init, headers });
		if (response.ok) return response;

		const throttled = response.status === 429 || response.status === 503 || response.status === 504;
		if (throttled && attempt < MAX_THROTTLE_RETRIES) {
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
	id: string;
	subject?: string | null;
	from?: GraphRecipient | null;
	toRecipients?: GraphRecipient[];
	ccRecipients?: GraphRecipient[];
	receivedDateTime?: string;
	body?: { contentType: 'html' | 'text'; content: string };
};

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

/** The id of each well-known folder the mailbox has, in one batch request. */
export async function wellKnownFolderIds(token: TokenSource): Promise<Map<string, FolderRole>> {
	const requests = FOLDER_ROLES.map((role) => ({
		id: role,
		method: 'GET',
		url: `/me/mailFolders/${role}?$select=id`
	}));
	const answer = await graphJson<{
		responses: { id: string; status: number; body?: { id?: string } }[];
	}>(token, '/$batch', {
		method: 'POST',
		headers: { 'Content-Type': 'application/json' },
		body: JSON.stringify({ requests })
	});
	const roles = new Map<string, FolderRole>();
	for (const response of answer.responses) {
		const role = FOLDER_ROLES.find((candidate) => candidate === response.id);
		// A mailbox without an archive folder answers 404 for it: no role then.
		if (role && response.status === 200 && response.body?.id) roles.set(response.body.id, role);
	}
	return roles;
}

const MESSAGE_FIELDS =
	'subject,from,receivedDateTime,isRead,bodyPreview,hasAttachments,flag,conversationId';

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
		`/me/messages/${encodeURIComponent(id)}?$select=subject,from,toRecipients,ccRecipients,receivedDateTime,body`,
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
