-- Year-end 2 (#132): an Angabe of a yearly return, a fact only the Mandant knows (an amount, yes or
-- no, a choice, a list of shareholdings) or the person's own amount on a flag, with its reason and
-- the document it comes from. Insert-only: a change is a new row; the newest per (meldungsart,
-- jahr, zeile) counts. Part of the Meldungsstand and its hash.
create table meldung_angabe (
  mandant_id uuid not null references mandant,
  id uuid not null,
  meldungsart text not null,
  jahr int not null,
  zeile text not null,
  wert jsonb not null,
  grund text not null,
  beleg_id uuid,
  actor jsonb not null,
  erfasst_am timestamptz not null,
  primary key (mandant_id, id)
);
create index on meldung_angabe (mandant_id, meldungsart, jahr, zeile, erfasst_am);
select decuma_mandant_table('meldung_angabe');
select decuma_insert_only('meldung_angabe');
