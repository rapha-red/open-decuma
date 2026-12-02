-- Bankzugang (ADR 0058): one row per consent the account holder gave at the bank, per Mandant. A renewal is a
-- new row with `renews`, never an update in place. The provider session id is no column: it is a secret
-- (geheimnis, art 'bank_session', ref_id = id).
create table bank_connection (
  mandant_id uuid not null references mandant,
  id uuid primary key,
  provider text not null,
  aspsp_name text not null,
  aspsp_country text not null check (aspsp_country ~ '^[A-Z]{2}$'),
  psu_type text not null check (psu_type in ('business', 'personal')),
  state text not null check (state in ('pending', 'active', 'expired', 'revoked', 'superseded', 'failed')),
  valid_until timestamptz,
  renews uuid references bank_connection,
  -- The callback correlation while pending: SHA-256 of the state token, single use.
  state_token_hash bytea check (length(state_token_hash) = 32),
  state_expires_at timestamptz,
  created_at timestamptz not null,
  completed_at timestamptz,
  ended_at timestamptz,
  end_reason text,
  -- Sync health; a transient error changes only these. `last_error` is a provider code, never a body.
  last_attempt_at timestamptz,
  last_success_at timestamptz,
  failure_count int not null default 0,
  next_attempt_at timestamptz,
  last_error text,
  actor jsonb not null
);
select decuma_mandant_table('bank_connection');

-- A bound Bankkonto: its Bankzugang, the provider's identity of the account and the sync position (the last
-- day delivered), which a renewal continues from.
alter table bankkonto
  add column bank_connection_id uuid references bank_connection,
  add column identification_hash text,
  add column last_delivered_day date;
-- One bank account, one open Bankkonto bound to it.
create unique index bankkonto_identification_bound on bankkonto (mandant_id, identification_hash)
  where bank_connection_id is not null and geschlossen_am is null;
-- One active Bankzugang per Bankkonto: it moves to another only when its Bankzugang is no longer active.
create function bankkonto_one_active_connection() returns trigger language plpgsql as $$
begin
  if old.bank_connection_id is not null and new.bank_connection_id is not null
     and new.bank_connection_id <> old.bank_connection_id
     and exists (select 1 from bank_connection where id = old.bank_connection_id and state = 'active') then
    raise exception 'the Bankkonto is bound to another active Bankzugang' using errcode = 'unique_violation';
  end if;
  return new;
end $$;
create trigger bankkonto_one_active_connection before update of bank_connection_id on bankkonto
  for each row execute function bankkonto_one_active_connection();

alter table geheimnis drop constraint geheimnis_art_check;
alter table geheimnis add constraint geheimnis_art_check
  check (art in ('webhook', 'elster_certificate', 'elster_pin', 'bank_session'));
