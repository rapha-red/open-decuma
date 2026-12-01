-- Questions of a Command to a model port. The port is asked between two runs of the handler, with
-- no transaction and no lock open; its answer is kept here in a transaction of its own, so a rerun,
-- a retry or a second caller of the same question reads it instead of asking again. `used_at` is
-- set in the transaction of the Command that used it (its log entry has the same time); a used row
-- stays as the evidence of what was asked and answered.
create table port_answer (
  mandant_id uuid not null references mandant,
  id uuid not null,
  kind text not null,
  key bytea not null,
  question jsonb not null,
  asked_at timestamptz not null,
  -- whoever holds the claim asks; past this time it counts as dead
  claimed_until timestamptz not null,
  answer jsonb,
  answered_at timestamptz,
  used_at timestamptz,
  primary key (mandant_id, id),
  unique (id)
);
create unique index port_answer_open on port_answer (mandant_id, key) where used_at is null;
create index on port_answer (mandant_id, key);
select decuma_mandant_table('port_answer');

-- What the call of an answer nobody used yet consumed, in the port's own form (figures of the
-- installation, not the Mandant's). Gone once a Command uses the answer, and with the answer, also
-- when its Mandant is deleted. No `mandant_id` column: no Mandant table, in no export. A
-- transaction sees the rows of the answers it sees.
create table port_usage (
  answer_id uuid primary key references port_answer (id) on delete cascade,
  usage jsonb not null
);
alter table port_usage enable row level security;
create policy of_answer on port_usage
  using (exists (select 1 from port_answer a where a.id = answer_id))
  with check (exists (select 1 from port_answer a where a.id = answer_id));
grant select, insert, delete on port_usage to decuma_app;

-- How often a Beleg was read, counted under the chain lock (`beleg.read_again`).
create index event_reading on event (mandant_id, (payload->>'beleg_id'))
  where type in ('beleg.reading_failed', 'beleg.reading_outcome');
