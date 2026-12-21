alter table public.courly_devices add column mailbox_consent_at timestamptz;
create table public.courly_mailboxes (
  owner_id text not null references public."user"(id) on delete cascade,
  mailbox_id uuid not null default gen_random_uuid(),
  provider text not null check (provider in ('microsoft','google','imap')),
  identity_hash text not null check (identity_hash ~ '^[0-9a-f]{64}$'),
  sealed_grant text not null check (length(sealed_grant) between 48 and 65536),
  updated_at timestamptz not null default now(),
  primary key (owner_id, mailbox_id),
  unique (owner_id, provider, identity_hash)
);
alter table public.courly_mailboxes enable row level security;
revoke all on public.courly_mailboxes from public, anon, authenticated;
grant select,insert,update,delete on public.courly_mailboxes to courly_server;
create policy courly_server_mailboxes on public.courly_mailboxes for all to courly_server using (true) with check (true);
