-- The role the web server connects with. It can read and write the account
-- tables and nothing else, and it is the only one that passes their row
-- level security. Its password is set outside the migrations and kept in
-- the password manager, never here.

do $$
begin
  if not exists (select 1 from pg_roles where rolname = 'courly_server') then
    create role courly_server login;
  end if;
end
$$;

grant usage on schema public to courly_server;
grant select, insert, update, delete
  on "user", "session", "account", "verification", "rateLimit"
  to courly_server;

create policy "server only" on "user" for all to courly_server using (true) with check (true);
create policy "server only" on "session" for all to courly_server using (true) with check (true);
create policy "server only" on "account" for all to courly_server using (true) with check (true);
create policy "server only" on "verification" for all to courly_server using (true) with check (true);
create policy "server only" on "rateLimit" for all to courly_server using (true) with check (true);
