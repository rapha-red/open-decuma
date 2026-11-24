-- Books 4 block 3 (verdict 11 of the requirements session): the Gesellschafter of a
-- Personengesellschaft, each with an Entnahme and an Einlage Konto of the Vollhafter blocks
-- (kb jahresabschluss/gliederung-bilanz-und-guv.md). Insert-only.
create table gesellschafter (
  mandant_id uuid not null references mandant,
  id uuid not null,
  betrieb_id uuid not null,
  name text not null check (name <> ''),
  entnahme_konto text not null,
  einlage_konto text not null,
  angelegt_am timestamptz not null,
  primary key (mandant_id, id),
  unique (mandant_id, betrieb_id, entnahme_konto),
  unique (mandant_id, betrieb_id, einlage_konto)
);
select decuma_mandant_table('gesellschafter');
select decuma_insert_only('gesellschafter');
