-- Lohnsteuer-Anmeldung (Lohn 1, ADR 0040): the number of Arbeitnehmer (Kennzahl 86) a person
-- confirmed for an Anmeldungszeitraum whose staff changed, with the proposal it answered. A typed
-- record of that Meldung (ADR 0037); a new answer is a new row, the newest counts.
create table lsta_zahl_arbeitnehmer (
  mandant_id uuid not null references mandant,
  id uuid primary key,
  meldung text not null,
  vorschlag int not null check (vorschlag >= 0),
  anzahl int not null check (anzahl >= 0),
  actor jsonb not null,
  erfasst_am timestamptz not null
);
create index on lsta_zahl_arbeitnehmer (mandant_id, meldung, erfasst_am);
select decuma_mandant_table('lsta_zahl_arbeitnehmer');
select decuma_insert_only('lsta_zahl_arbeitnehmer');
