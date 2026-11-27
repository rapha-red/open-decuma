-- The payee account of an Arbeitnehmer for the transfer file of the net wages (security review of
-- api-fix, ADR 0052): administration, set by employee.set_bank_details apart from the dated state.
-- Insert-only: the newest row holds the account (iban null: removed).
create table arbeitnehmer_bankverbindung (
  mandant_id uuid not null references mandant,
  id uuid primary key,
  arbeitnehmer_id uuid not null references arbeitnehmer,
  iban text,
  actor jsonb not null,
  angelegt_am timestamptz not null
);
select decuma_mandant_table('arbeitnehmer_bankverbindung');
select decuma_insert_only('arbeitnehmer_bankverbindung');
