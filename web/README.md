# Courly web

Courly in a browser. Static files only: the browser signs in to Microsoft
with MSAL and talks to Microsoft Graph directly, so mail never passes through
a Courly server. Each browser keeps its own copy of the mailbox in IndexedDB
(Dexie) and keeps it current with Graph delta queries, like the desktop
cache.

What works today: Microsoft sign-in, the top-level folders with unread
counts, the message list (last 90 days of each opened folder, refreshed every
15 s), reading a message in a sandboxed frame with remote images blocked
until allowed, and marking it read.

The origin must be registered as a "Single-page application" redirect URI on
the Courly Entra registration (`178b55ed-5064-4094-a26e-c081f946e49c`).

Node 22.12+, 24 or 26+ (what vitest supports; Node 25 is refused).

```bash
pnpm install
pnpm dev
pnpm check
pnpm lint
pnpm test
```

`pnpm build` writes the static site to `build/`, served by Cloudflare as
static assets (`wrangler.jsonc`), which are not billed per request.
