-- Command layer: Command-Log with hash chain, attempts, Events with per-consumer cursors and
-- dead letters. Each exists twice: per Mandant (column mandant_id) and per Account (account_id),
-- because Commands without a Mandant are logged in a chain per Account. The chain order is
-- serialised by a transaction-level advisory lock per Mandant or Account (decuma-commands).

create table command_log (
  mandant_id uuid not null references mandant,
  seq bigint not null check (seq > 0),
  at timestamptz not null,
  actor jsonb not null,
  command text not null,
  payload jsonb not null,
  result jsonb not null,
  freigabeklasse text,
  begruendung text,
  idempotency_key text,
  prev_hash bytea not null,
  hash bytea not null,
  primary key (mandant_id, seq)
);
create unique index command_log_idempotency on command_log (mandant_id, command, idempotency_key, actor) where idempotency_key is not null;
select decuma_mandant_table('command_log');
select decuma_insert_only('command_log');

create table account_command_log (
  account_id uuid not null,
  seq bigint not null check (seq > 0),
  at timestamptz not null,
  actor jsonb not null,
  command text not null,
  payload jsonb not null,
  result jsonb not null,
  freigabeklasse text,
  begruendung text,
  idempotency_key text,
  prev_hash bytea not null,
  hash bytea not null,
  primary key (account_id, seq)
);
create unique index account_command_log_idempotency on account_command_log (account_id, command, idempotency_key, actor) where idempotency_key is not null;
select decuma_account_table('account_command_log');
select decuma_insert_only('account_command_log');

-- Refused and failed attempts, outside the chain. Payload with secrets replaced.
create table command_attempt (
  id uuid primary key,
  mandant_id uuid not null references mandant,
  at timestamptz not null,
  actor jsonb not null,
  command text not null,
  payload jsonb not null,
  begruendung text,
  code text not null,
  message text not null
);
select decuma_mandant_table('command_attempt');
select decuma_insert_only('command_attempt');

create table account_command_attempt (
  id uuid primary key,
  account_id uuid not null,
  at timestamptz not null,
  actor jsonb not null,
  command text not null,
  payload jsonb not null,
  begruendung text,
  code text not null,
  message text not null
);
select decuma_account_table('account_command_attempt');
select decuma_insert_only('account_command_attempt');

-- Events in the order of the log: seq is taken under the same lock as the log entry.
create table event (
  mandant_id uuid not null references mandant,
  seq bigint not null,
  id uuid not null unique,
  type text not null,
  payload jsonb not null,
  at timestamptz not null,
  log_seq bigint not null,
  primary key (mandant_id, seq)
);
select decuma_mandant_table('event');
select decuma_insert_only('event');

create table account_event (
  account_id uuid not null,
  seq bigint not null,
  id uuid not null unique,
  type text not null,
  payload jsonb not null,
  at timestamptz not null,
  log_seq bigint not null,
  primary key (account_id, seq)
);
select decuma_account_table('account_event');
select decuma_insert_only('account_event');

-- Delivery state per consumer: the last delivered seq and the retry state of the next one.
create table consumer_cursor (
  mandant_id uuid not null references mandant,
  consumer text not null,
  delivered_seq bigint not null default 0,
  failures int not null default 0,
  next_attempt_at timestamptz,
  primary key (mandant_id, consumer)
);
select decuma_mandant_table('consumer_cursor');

create table account_consumer_cursor (
  account_id uuid not null,
  consumer text not null,
  delivered_seq bigint not null default 0,
  failures int not null default 0,
  next_attempt_at timestamptz,
  primary key (account_id, consumer)
);
select decuma_account_table('account_consumer_cursor');

create table dead_letter (
  mandant_id uuid not null references mandant,
  consumer text not null,
  event_seq bigint not null,
  at timestamptz not null,
  error text not null,
  primary key (mandant_id, consumer, event_seq)
);
select decuma_mandant_table('dead_letter');
select decuma_insert_only('dead_letter');

create table account_dead_letter (
  account_id uuid not null,
  consumer text not null,
  event_seq bigint not null,
  at timestamptz not null,
  error text not null,
  primary key (account_id, consumer, event_seq)
);
select decuma_account_table('account_dead_letter');
select decuma_insert_only('account_dead_letter');

-- Global index of Mandanten and Accounts with Events to deliver: ids only, no content.
-- version grows with every Command that adds Events, so the dispatcher removes a row only
-- when nothing arrived while it worked.
create table pending_event (
  scope text not null check (scope in ('mandant', 'account')),
  id uuid not null,
  version bigint not null default 1,
  primary key (scope, id)
);
grant select, insert, update, delete on pending_event to decuma_app;
grant select, delete on pending_event to decuma_deletion;

-- The tombstone now records the last hash of the deleted chain, and the pending row goes too.
create or replace function decuma_delete(p_scope text, p_id uuid, p_actor text, p_at timestamptz) returns uuid
language plpgsql security definer set search_path = pg_catalog, public as $$
declare
  col text := case p_scope when 'mandant' then 'mandant_id' when 'account' then 'account_id' end;
  r record;
  n bigint;
  counts jsonb := '{}';
  last_hash bytea;
  tomb uuid;
begin
  if col is null then
    raise exception 'unknown scope %', p_scope;
  end if;
  if p_id is distinct from (case p_scope when 'mandant' then decuma_current_mandant() else decuma_current_account() end) then
    raise exception 'the % to delete is not the one set for this transaction', p_scope using errcode = 'insufficient_privilege';
  end if;
  if p_scope = 'mandant' then
    select hash into last_hash from command_log where mandant_id = p_id order by seq desc limit 1;
  else
    select hash into last_hash from account_command_log where account_id = p_id order by seq desc limit 1;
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
  delete from pending_event where scope = p_scope and id = p_id;
  insert into tombstone (scope, subject_id, deleted_at, actor, row_counts, last_chain_hash)
    values (p_scope, p_id, p_at, p_actor, counts, last_hash) returning id into tomb;
  return tomb;
end $$;
