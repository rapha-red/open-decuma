-- Lohn (#133 block 5): the documents a run writes, rendered on the server when the month is settled
-- and never rendered again: the Entgeltbescheinigung of each person for the month, and the Lohnkonto
-- of each person for the calendar year as it stands after the run. The file itself lies in the
-- Belegablage (`datei`, by hash); `daten` holds the items behind an Entgeltbescheinigung. `aufbewahren_bis` is the end of the retention period (§ 41 Abs. 1
-- Satz 9 EStG for the Lohnkonto; none where the knowledge base names no period); the row is
-- insert-only, so the database refuses its deletion (only the deletion of the whole Mandant removes it).
create table lohn_dokument (
  mandant_id uuid not null references mandant,
  id uuid primary key,
  lohnlauf_id uuid not null references lohnlauf,
  arbeitnehmer_id uuid not null references arbeitnehmer,
  art text not null check (art in ('entgeltbescheinigung', 'lohnkonto')),
  zeitraum text not null,
  dateiname text not null,
  hash bytea not null,
  daten jsonb,
  aufbewahren_bis date,
  angelegt_am timestamptz not null,
  unique (lohnlauf_id, arbeitnehmer_id, art)
);
select decuma_mandant_table('lohn_dokument');
select decuma_insert_only('lohn_dokument');
