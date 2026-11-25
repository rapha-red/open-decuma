-- #141: the day an incoming invoice reached the Unternehmer, confirmed by a person before the
-- capture when Belegdatum and Eingang in Decuma lie in different months (the Belegdatum as the
-- proposal, `vorschlag`, or another day). A confirmation is a fact: insert-only, the newest counts.
create table rechnungsbesitz (
  mandant_id uuid not null references mandant,
  id uuid primary key,
  beleg_id uuid not null references beleg,
  erhalten_am date not null,
  vorschlag boolean not null,
  actor jsonb not null,
  erfasst_am timestamptz not null
);
create index on rechnungsbesitz (beleg_id);
select decuma_mandant_table('rechnungsbesitz');
select decuma_insert_only('rechnungsbesitz');
