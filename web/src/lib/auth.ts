import { createAuthClient } from 'better-auth/svelte';

const client = createAuthClient();

/** A mailbox connected to the Courly account that is signed in. */
export interface MailAccount {
	/** The Courly account's id of this mailbox: what a token is asked with. */
	id: string;
	/** Microsoft's id of the mailbox owner: names the copy kept in this browser. */
	mailboxId: string;
	username: string;
}

/** A Graph token is asked again when it has less than this left to live. */
const TOKEN_MARGIN_MS = 60_000;

let cachedToken: { accountId: string; value: string; expiresAt: number } | undefined;

function failure(error: { message?: string; statusText: string }): Error {
	return new Error(error.message || error.statusText);
}

/**
 * The mailbox of the Courly account signed in on this browser, or undefined
 * when nobody is signed in.
 */
export async function startAuth(): Promise<MailAccount | undefined> {
	const session = await client.getSession();
	if (session.error) throw failure(session.error);
	if (!session.data) return undefined;

	const accounts = await client.listAccounts();
	if (accounts.error) throw failure(accounts.error);
	const mailbox = accounts.data.find((account) => account.providerId === 'microsoft');
	if (!mailbox) return undefined;
	return { id: mailbox.id, mailboxId: mailbox.accountId, username: session.data.user.email };
}

/** Sends the page to Microsoft; it comes back signed in. */
export async function signIn(): Promise<void> {
	const result = await client.signIn.social({ provider: 'microsoft', callbackURL: '/' });
	if (result.error) throw failure(result.error);
}

/** Ends the Courly session of this browser. The Microsoft session itself stays. */
export async function signOut(): Promise<void> {
	cachedToken = undefined;
	const result = await client.signOut();
	if (result.error) throw failure(result.error);
}

/**
 * An access token for Microsoft Graph. The server holds the mailbox's
 * refresh token and hands out short-lived access tokens; one is reused here
 * until it is about to expire.
 */
export async function graphToken(account: MailAccount): Promise<string> {
	if (
		cachedToken &&
		cachedToken.accountId === account.id &&
		cachedToken.expiresAt - Date.now() > TOKEN_MARGIN_MS
	) {
		return cachedToken.value;
	}
	const result = await client.getAccessToken({ accountId: account.id });
	if (result.error) throw failure(result.error);
	const expiresAt = result.data.accessTokenExpiresAt
		? new Date(result.data.accessTokenExpiresAt).getTime()
		: Date.now();
	cachedToken = { accountId: account.id, value: result.data.accessToken, expiresAt };
	return result.data.accessToken;
}
