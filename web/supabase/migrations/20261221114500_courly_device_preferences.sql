create table public.courly_devices (
  device_hash text primary key check (device_hash ~ '^[0-9a-f]{64}$'),
  owner_id text not null references public."user"(id) on delete cascade,
  platform text not null check (platform in ('Mac','iPhone','iPad','Android','Windows','Linux')),
  authorized_at timestamptz not null default now(),
  revoked_at timestamptz
);
create index courly_devices_owner on public.courly_devices(owner_id);
create table public.courly_preferences (
  owner_id text not null references public."user"(id) on delete cascade,
  mailbox_hash text not null check (mailbox_hash ~ '^[0-9a-f]{64}$'),
  kind text not null check (kind in ('pin','card')),
  item_hash text not null check (item_hash ~ '^[0-9a-f]{64}$'),
  changed_ms bigint not null check (changed_ms > 0),
  enabled boolean not null,
  primary key (owner_id, mailbox_hash, kind, item_hash)
);
alter table public.courly_devices enable row level security;
alter table public.courly_preferences enable row level security;
revoke all on public.courly_devices, public.courly_preferences from public, anon, authenticated;
grant select,insert,update on public.courly_devices, public.courly_preferences to courly_server;
create policy courly_server_devices on public.courly_devices for all to courly_server using (true) with check (true);
create policy courly_server_preferences on public.courly_preferences for all to courly_server using (true) with check (true);
