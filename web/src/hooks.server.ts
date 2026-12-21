import type { Handle } from '@sveltejs/kit/hooks';
import { svelteKitHandler } from 'better-auth/svelte-kit';
import { building } from '$app/env';
import {
	BETTER_AUTH_SECRET,
	BETTER_AUTH_URL,
	DATABASE_URL,
	MICROSOFT_CLIENT_SECRET
} from '$app/env/private';
import { devices } from '#lib/server/devices.ts';
import { createAuth } from '#lib/server/auth.ts';

// Only the account routes run code on our side: the app itself is a
// prerendered page, and the mail goes from Microsoft straight to the browser.
export const handle: Handle = async ({ event, resolve }) => {
	const deviceRequest = event.url.pathname.startsWith('/api/courly/');
	if (building || (!deviceRequest && !event.url.pathname.startsWith('/api/auth'))) return resolve(event);
	const { auth, pool, close } = createAuth({
		BETTER_AUTH_SECRET,
		BETTER_AUTH_URL,
		DATABASE_URL,
		MICROSOFT_CLIENT_SECRET
	});
	try {
		if (deviceRequest) {
			return await devices(event.request,pool,new URL(BETTER_AUTH_URL!).origin,async () =>
				(await auth.api.getSession({headers:event.request.headers}))?.user,BETTER_AUTH_SECRET);
		}
		return await svelteKitHandler({ event, resolve, auth, building });
	} finally {
		await close();
	}
};
