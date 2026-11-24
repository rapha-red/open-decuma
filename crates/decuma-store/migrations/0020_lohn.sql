-- Lohn 1 (ADR 0040): Krankenkassen, Arbeitnehmer with dated states, payroll settings of a Betrieb,
-- Lohnläufe with their stored Abrechnungen and their corrections. Everything here is insert-only:
-- a change is a new row with a valid-from date, a settled run never changes, a correction is a
-- row of its own with the Storno of the run's Buchungen. Numbered after the highest migration on
-- main (0019, merge train 3).

alter table regelwerk_version drop constraint regelwerk_version_art_check;
alter table regelwerk_version add constraint regelwerk_version_art_check
  check (art in ('kontenrahmen', 'steuerschluessel', 'kategorie', 'formulardefinition', 'frist', 'grenze', 'zins',
                 'e_rechnung', 'ustid', 'gliederung', 'bwa', 'einkommensteuer', 'lohn'));

-- A Krankenkasse as master data of the Mandant: one row per state, valid from `gueltig_ab`.
create table krankenkasse (
  mandant_id uuid not null references mandant,
  id uuid not null,
  gueltig_ab date not null,
  name text not null,
  betriebsnummer text not null,
  sitz_land text not null,
  zusatzbeitragssatz numeric(5, 2) not null,
  umlagesatz_u1 numeric(5, 2) not null,
  umlagesatz_u2 numeric(5, 2) not null,
  angelegt_am timestamptz not null,
  primary key (mandant_id, id, gueltig_ab)
);
select decuma_mandant_table('krankenkasse');
select decuma_insert_only('krankenkasse');

create table arbeitnehmer (
  mandant_id uuid not null references mandant,
  id uuid primary key,
  betrieb_id uuid not null references betrieb,
  personalnummer integer not null,
  name text not null,
  angelegt_am timestamptz not null,
  unique (mandant_id, personalnummer)
);
select decuma_mandant_table('arbeitnehmer');
select decuma_insert_only('arbeitnehmer');

-- The three groups of data of an Arbeitnehmer (Beschäftigung, Lohnsteuerabzugsmerkmale,
-- Sozialversicherung) as one state, valid from `gueltig_ab`; a change never rewrites a settled month.
create table arbeitnehmer_stand (
  mandant_id uuid not null references mandant,
  arbeitnehmer_id uuid not null references arbeitnehmer,
  gueltig_ab date not null,
  daten jsonb not null,
  angelegt_am timestamptz not null,
  primary key (arbeitnehmer_id, gueltig_ab)
);
select decuma_mandant_table('arbeitnehmer_stand');
select decuma_insert_only('arbeitnehmer_stand');

create table lohn_einstellung (
  mandant_id uuid not null references mandant,
  betrieb_id uuid not null references betrieb,
  gueltig_ab date not null,
  daten jsonb not null,
  angelegt_am timestamptz not null,
  primary key (betrieb_id, gueltig_ab)
);
select decuma_mandant_table('lohn_einstellung');
select decuma_insert_only('lohn_einstellung');

-- A settled month: the Abrechnung of every person with all inputs and the rule data versions
-- used (`eingaben`, `ergebnis`), the Lohnjournal as Beleg, the Buchungen it posted.
create table lohnlauf (
  mandant_id uuid not null references mandant,
  id uuid primary key,
  betrieb_id uuid not null references betrieb,
  monat date not null,
  lohnzahlung date not null,
  eingaben jsonb not null,
  ergebnis jsonb not null,
  beleg_id uuid not null references beleg,
  buchungen uuid[] not null,
  angelegt_am timestamptz not null
);
select decuma_mandant_table('lohnlauf');
select decuma_insert_only('lohnlauf');

-- A run replaced by `lohnlauf.korrigieren`: the Storno Buchungen; the new run is an ordinary one.
create table lohnlauf_korrektur (
  mandant_id uuid not null references mandant,
  lohnlauf_id uuid primary key references lohnlauf,
  storno uuid[] not null,
  angelegt_am timestamptz not null
);
select decuma_mandant_table('lohnlauf_korrektur');
select decuma_insert_only('lohnlauf_korrektur');
