import { defineEnvVars } from '@sveltejs/kit/env';

// All four are secrets of the account routes, read when a request comes in.
// They are declared optional so the build, which runs the app to prerender
// the page, does not need them; the account service refuses to start
// without one of them and names it.
const optional = (value: string | undefined) => value;

export const variables = defineEnvVars({
	BETTER_AUTH_URL: {
		schema: optional,
		description: 'Public address of the site, for example https://courly.example'
	},
	BETTER_AUTH_SECRET: {
		schema: optional,
		description: 'Key that signs sessions and encrypts the mailbox tokens'
	},
	DATABASE_URL: {
		schema: optional,
		description: 'Postgres connection string of the account database'
	},
	MICROSOFT_CLIENT_SECRET: {
		schema: optional,
		description: 'Client secret of the Entra registration'
	}
});
