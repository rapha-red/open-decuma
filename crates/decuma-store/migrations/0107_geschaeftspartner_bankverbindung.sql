-- #224 (ADR 0052, ADR 0035): the bank account of a Geschäftspartner is where a payment goes:
-- administration, set only by business_partner.set_bank_details (with a Begründung), apart from
-- the master data a bookkeeping key may change. Insert-only: the newest row holds (iban null:
-- removed), with the Actor who set it.
create table geschaeftspartner_bankverbindung (
  mandant_id uuid not null references mandant,
  id uuid primary key,
  geschaeftspartner_id uuid not null references geschaeftspartner,
  iban text,
  bic text,
  actor jsonb not null,
  angelegt_am timestamptz not null
);
select decuma_mandant_table('geschaeftspartner_bankverbindung');
select decuma_insert_only('geschaeftspartner_bankverbindung');

-- Kundennummer (DATEV field 99) and the Skonto percentage of a Kunde (field 111): master data.
alter table geschaeftspartner add column kundennummer text, add column skonto_prozent numeric(5, 2);
