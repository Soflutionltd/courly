import {
	InteractionRequiredAuthError,
	PublicClientApplication,
	type AccountInfo
} from '@azure/msal-browser';

// Same Entra registration as the desktop app (Soflution tenant, any work or
// personal account). The web origin must be registered as a "Single-page
// application" redirect URI on it.
const MICROSOFT_CLIENT_ID = '178b55ed-5064-4094-a26e-c081f946e49c';
const AUTHORITY = 'https://login.microsoftonline.com/common';

export const GRAPH_SCOPES = ['User.Read', 'Mail.ReadWrite'];

let client: PublicClientApplication | undefined;

function redirectUri(): string {
	return `${window.location.origin}/`;
}

/**
 * Starts MSAL and finishes a sign-in that is coming back from Microsoft.
 * Returns the signed-in account, or undefined when nobody is signed in.
 */
export async function startAuth(): Promise<AccountInfo | undefined> {
	const instance = new PublicClientApplication({
		auth: {
			clientId: MICROSOFT_CLIENT_ID,
			authority: AUTHORITY,
			redirectUri: redirectUri(),
			postLogoutRedirectUri: redirectUri()
		},
		// Survives a closed tab, so reopening Courly does not ask to sign in
		// again while Microsoft's session is valid.
		cache: { cacheLocation: 'localStorage' }
	});
	await instance.initialize();
	client = instance;

	const result = await instance.handleRedirectPromise();
	if (result?.account) {
		instance.setActiveAccount(result.account);
		return result.account;
	}
	const active = instance.getActiveAccount() ?? instance.getAllAccounts()[0];
	if (active) instance.setActiveAccount(active);
	return active ?? undefined;
}

function requireClient(): PublicClientApplication {
	if (!client) throw new Error('Microsoft sign-in is not started');
	return client;
}

export async function signIn(): Promise<void> {
	await requireClient().loginRedirect({ scopes: GRAPH_SCOPES, prompt: 'select_account' });
}

/** Forgets the account in this browser. The Microsoft session itself stays. */
export async function signOut(account: AccountInfo): Promise<void> {
	await requireClient().clearCache({ account });
}

/**
 * An access token for Microsoft Graph. When Microsoft wants the person to
 * sign in again (session expired, new consent), the page goes to Microsoft
 * and this promise never settles.
 */
export async function graphToken(account: AccountInfo): Promise<string> {
	const instance = requireClient();
	try {
		const result = await instance.acquireTokenSilent({ scopes: GRAPH_SCOPES, account });
		return result.accessToken;
	} catch (error) {
		if (error instanceof InteractionRequiredAuthError) {
			await instance.acquireTokenRedirect({ scopes: GRAPH_SCOPES, account });
			return new Promise<string>(() => {});
		}
		throw error;
	}
}
