# Courly web

An experimental browser client for Microsoft mailboxes. It is separate from
the desktop app and is not part of its releases.

The pages are static files. Sign-in is not: it goes through an account
service (`/api/auth`, Better Auth on a Cloudflare Worker with a Postgres
database, see `src/lib/server/auth.ts` and `supabase/migrations/`). That
service signs in to Microsoft as a confidential client and stores, for each
user, an account row, sessions with IP address and user agent, and the
Microsoft access and refresh tokens, encrypted by Better Auth. Whoever runs
the service therefore holds tokens that can read and send the mail of its
users. Mail content itself goes from Microsoft Graph straight to the
browser, which keeps its own copy of the mailbox in IndexedDB (Dexie) and
keeps it current with Graph delta queries.

What the code contains today: Microsoft sign-in through the account service,
folders with unread counts, the message list, search, reading a message in a
sandboxed frame with remote images blocked until allowed, message actions and
writing a message. The code asks Microsoft for `Mail.ReadWrite` and
`Mail.Send`. No public address is given here: whether and where it is
deployed is not documented.

The service uses the Microsoft application id
`178b55ed-5064-4094-a26e-c081f946e49c` (`src/lib/server/auth.ts`), the same
id the desktop app uses as a public client, here with a client secret. To
run it, the site's callback address must be accepted as a redirect URI by
that registration, and the four values named in `src/env.ts` must be set.
The registration itself is not described in this repository.

Node 22.12+, 24 or 26+ (what vitest supports; Node 25 is refused).

```bash
pnpm install
pnpm dev
pnpm check
pnpm lint
pnpm test
```

`pnpm build` writes the static site to `build/`, to be served by Cloudflare
as static assets (`wrangler.jsonc`).
