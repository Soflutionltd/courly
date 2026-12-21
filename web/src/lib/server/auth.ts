import { betterAuth } from 'better-auth';
import { Pool } from 'pg';

// Same Entra registration as the desktop app (Soflution tenant, any work or
// personal account). The server signs in as a confidential client: its
// callback is registered as a "Web" redirect URI, and Microsoft gives it a
// refresh token that lasts weeks instead of the day a browser gets.
const MICROSOFT_CLIENT_ID = '178b55ed-5064-4094-a26e-c081f946e49c';

/**
 * What the mailbox is asked for, on top of what the provider already asks
 * for the sign-in itself (profile, User.Read and offline_access, which is
 * what gets us a refresh token).
 */
const GRAPH_SCOPES = ['Mail.ReadWrite', 'Mail.Send', 'MailboxSettings.Read'];

type Env = Record<string, string | undefined>;

function required(env: Env, name: string): string {
	const value = env[name];
	if (!value) throw new Error(`${name} is not set`);
	return value;
}

/**
 * The Courly account service for one request. A Worker may not keep a
 * database connection from one request to the next, so each request opens
 * its own and `close` gives it back once the response is ready.
 */
export function createAuth(env: Env) {
	const baseURL = required(env, 'BETTER_AUTH_URL');
	const pool = new Pool({ connectionString: required(env, 'DATABASE_URL'), max: 1 });
	const auth = betterAuth({
		appName: 'Courly',
		baseURL,
		secret: required(env, 'BETTER_AUTH_SECRET'),
		trustedOrigins: [baseURL],
		database: pool,
		// The mailbox tokens are encrypted before they reach the database.
		account: { encryptOAuthTokens: true },
		socialProviders: {
			microsoft: {
				clientId: MICROSOFT_CLIENT_ID,
				clientSecret: required(env, 'MICROSOFT_CLIENT_SECRET'),
				tenantId: 'common',
				prompt: 'select_account',
				scope: GRAPH_SCOPES,
				disableProfilePhoto: true
			}
		},
		rateLimit: { enabled: true, storage: 'database', window: 60, max: 100 },
		advanced: { ipAddress: { ipAddressHeaders: ['cf-connecting-ip'] } }
	});
	return { auth, pool, close: () => pool.end() };
}
