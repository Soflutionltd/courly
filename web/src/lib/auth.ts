import { t } from './i18n';
import { createAuthClient } from 'better-auth/svelte';

const client = createAuthClient();

/** A mailbox connected to the Courly account that is signed in. */
export interface MailAccount {
	/** The Courly account's id of this mailbox: what a token is asked with. */
	id: string;
	/** Microsoft's id of the mailbox owner: names the copy kept in this browser. */
	mailboxId: string;
	username: string;
	vaultId?: string;
}

/** A Graph token is asked again when it has less than this left to live. */
const TOKEN_MARGIN_MS = 60_000;

const tokens = new Map<string, { value: string; expiresAt: number }>();

function failure(error: { message?: string; statusText: string }): Error {
	return new Error(error.message || error.statusText);
}

/**
 * The mailbox of the Courly account signed in on this browser, or undefined
 * when nobody is signed in.
 */
export async function startAuth(): Promise<MailAccount[]> {
	const session = await client.getSession();
	if (session.error) throw failure(session.error);
	if (!session.data) return [];

	const username = session.data.user.email;
	const accounts = await client.listAccounts();
	if (accounts.error) throw failure(accounts.error);
	return accounts.data.filter(account => account.providerId === 'microsoft').map(account => ({
		id: account.id, mailboxId: account.accountId, username
	}));
}

/** Sends the page to Microsoft; it comes back signed in. */
export async function signIn(): Promise<void> {
	const result = await client.signIn.social({ provider: 'microsoft', callbackURL: '/' });
	if (result.error) throw failure(result.error);
}

/** Ends the Courly session of this browser. The Microsoft session itself stays. */
export async function signOut(): Promise<void> {
	tokens.clear();
	const result = await client.signOut();
	if (result.error) throw failure(result.error);
}

/**
 * An access token for Microsoft Graph. The server holds the mailbox's
 * refresh token and hands out short-lived access tokens; one is reused here
 * until it is about to expire.
 */
export async function graphToken(account: MailAccount): Promise<string> {
	const cached = tokens.get(account.id);
	if (cached && cached.expiresAt - Date.now() > TOKEN_MARGIN_MS) return cached.value;
	if (account.vaultId) {
		const response = await fetch('/api/courly/access', {
			method: 'POST', redirect:'error', cache:'no-store', headers: {'Content-Type':'application/json'},
			body: JSON.stringify({id: account.vaultId})
		});
		if (!response.ok) throw new Error(t.authorizationError);
		const grant = await response.json() as {access:string;expires:number};
		tokens.set(account.id,{value:grant.access,expiresAt:grant.expires*1000});
		return grant.access;
	}
	const result = await client.getAccessToken({ accountId: account.id });
	if (result.error) throw failure(result.error);
	const expiresAt = result.data.accessTokenExpiresAt
		? new Date(result.data.accessTokenExpiresAt).getTime()
		: Date.now();
	tokens.set(account.id,{value: result.data.accessToken, expiresAt});
	return result.data.accessToken;
}
