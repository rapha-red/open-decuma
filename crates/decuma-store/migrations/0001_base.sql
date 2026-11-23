-- Base of the schema: settings for row-level security, the helpers every later
-- migration uses for its tables, the mandant table, tombstones and the deletion procedure.
-- Runs as decuma_owner. The roles decuma_app and decuma_deletion exist already
-- (see decuma_store::bootstrap_roles); decuma_owner is a member of decuma_deletion.

revoke all on schema public from public;
grant usage on schema public to decuma_app, decuma_deletion;

-- The Mandant and the Account a transaction acts for. Set with set_config(..., true)
-- per transaction; unset means NULL, and NULL matches no row.
create function decuma_current_mandant() returns uuid
language sql stable as $$ select nullif(current_setting('decuma.mandant_id', true), '')::uuid $$;

create function decuma_current_account() returns uuid
language sql stable as $$ select nullif(current_setting('decuma.account_id', true), '')::uuid $$;

-- Mandant table: column mandant_id, row-level security enabled and forced, one policy for
-- read and write. The application role may read and write; the deletion role may delete.
create function decuma_mandant_table(t regclass) returns void language plpgsql as $$
begin
  execute format('alter table %s enable row level security', t);
  execute format('alter table %s force row level security', t);
  execute format('create policy mandant_isolation on %s using (mandant_id = decuma_current_mandant()) with check (mandant_id = decuma_current_mandant())', t);
  execute format('grant select, insert, update, delete on %s to decuma_app', t);
  execute format('grant select, delete on %s to decuma_deletion', t);
end $$;

-- Account-scoped table: the same with column account_id and the Account setting.
create function decuma_account_table(t regclass) returns void language plpgsql as $$
begin
  execute format('alter table %s enable row level security', t);
  execute format('alter table %s force row level security', t);
  execute format('create policy account_isolation on %s using (account_id = decuma_current_account()) with check (account_id = decuma_current_account())', t);
  execute format('grant select, insert, update, delete on %s to decuma_app', t);
  execute format('grant select, delete on %s to decuma_deletion', t);
end $$;

-- Insert-only: the application role keeps select and insert; a trigger refuses update,
-- delete and truncate for everyone, except a delete by the deletion role.
create function decuma_refuse_change() returns trigger language plpgsql as $$
begin
  if tg_op = 'DELETE' and current_user = 'decuma_deletion' then
    return old;
  end if;
  raise exception '% on insert-only table %', tg_op, tg_table_name using errcode = 'insufficient_privilege';
end $$;

create function decuma_insert_only(t regclass) returns void language plpgsql as $$
begin
  execute format('revoke update, delete, truncate on %s from decuma_app', t);
  execute format('create trigger insert_only before update or delete on %s for each row execute function decuma_refuse_change()', t);
  execute format('create trigger insert_only_truncate before truncate on %s for each statement execute function decuma_refuse_change()', t);
end $$;

create table mandant (
  mandant_id uuid primary key,
  anzeigename text not null,
  erstellt_am timestamptz not null
);
select decuma_mandant_table('mandant');

-- What is left of a deleted Mandant or Account: no content, only the fact.
create table tombstone (
  id uuid primary key default gen_random_uuid(),
  scope text not null check (scope in ('mandant', 'account')),
  subject_id uuid not null,
  deleted_at timestamptz not null,
  actor text not null,
  row_counts jsonb not null,
  last_chain_hash bytea
);
select decuma_insert_only('tombstone');
grant select, insert on tombstone to decuma_deletion;

-- Deletes every row of one Mandant (scope 'mandant', column mandant_id) or one Account
-- (scope 'account', column account_id) from every table carrying that column, children
-- before parents, and writes a tombstone. Runs as decuma_deletion, the only role the
-- insert-only trigger lets delete. The caller must have set the same id for the transaction.
create function decuma_delete(p_scope text, p_id uuid, p_actor text, p_at timestamptz) returns uuid
language plpgsql security definer set search_path = pg_catalog, public as $$
declare
  col text := case p_scope when 'mandant' then 'mandant_id' when 'account' then 'account_id' end;
  r record;
  n bigint;
  counts jsonb := '{}';
  tomb uuid;
begin
  if col is null then
    raise exception 'unknown scope %', p_scope;
  end if;
  if p_id is distinct from (case p_scope when 'mandant' then decuma_current_mandant() else decuma_current_account() end) then
    raise exception 'the % to delete is not the one set for this transaction', p_scope using errcode = 'insufficient_privilege';
  end if;
  for r in
    with recursive tabs as (
      select c.oid from pg_class c join pg_attribute a on a.attrelid = c.oid
      where c.relnamespace = 'public'::regnamespace and c.relkind in ('r', 'p') and not c.relispartition
        and a.attname = col and not a.attisdropped
    ), edges as (
      select conrelid as child, confrelid as parent from pg_constraint
      where contype = 'f' and conrelid <> confrelid
        and conrelid in (select oid from tabs) and confrelid in (select oid from tabs)
    ), depth(oid, d) as (
      select oid, 0 from tabs
      union all
      select e.child, depth.d + 1 from depth join edges e on e.parent = depth.oid where depth.d < 64
    )
    select oid::regclass as t from depth group by oid order by max(d) desc
  loop
    execute format('delete from %s where %I = $1', r.t, col) using p_id;
    get diagnostics n = row_count;
    counts := counts || jsonb_build_object(r.t::text, n);
  end loop;
  insert into tombstone (scope, subject_id, deleted_at, actor, row_counts)
    values (p_scope, p_id, p_at, p_actor, counts) returning id into tomb;
  return tomb;
end $$;

grant create on schema public to decuma_deletion;
alter function decuma_delete(text, uuid, text, timestamptz) owner to decuma_deletion;
revoke create on schema public from decuma_deletion;
revoke all on function decuma_delete(text, uuid, text, timestamptz) from public;
grant execute on function decuma_delete(text, uuid, text, timestamptz) to decuma_app;
