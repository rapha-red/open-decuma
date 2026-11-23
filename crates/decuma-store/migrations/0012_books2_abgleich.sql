-- Books 2, second block (ADR 0028): payments, Offene Posten, Abgleich, Istversteuerung,
-- Kleinunternehmer. An Offener Posten is derived from the Journal; what is stored here is
-- insert-only: the parts of a payment Buchung per Posten, the links between a Bankumsatz and a
-- Buchung and their ends, the Vorgang of a Bankumsatz, and payments that do not count toward the
-- Gesamtumsatz of a Kleinunternehmer.

-- A line posted at payment (Istversteuerung) keeps the deciding day of the Rechnung it settles:
-- the Besteuerungsart valid on that day decides whether it counts.
alter table buchungszeile add column leistung_meldedatum date;

alter table regelwerk_version drop constraint regelwerk_version_art_check;
alter table regelwerk_version add constraint regelwerk_version_art_check
  check (art in ('kontenrahmen', 'steuerschluessel', 'kategorie', 'formulardefinition', 'frist', 'grenze'));

-- One part of a payment Buchung: what it pays of one Offener Posten (the Buchung that created
-- it). Negative for a returned payment. A capture paid at once is its own payment (both ids equal).
-- It counts while its Buchung is not reversed.
create table zahlung (
  mandant_id uuid not null references mandant,
  id uuid primary key,
  buchung_id uuid not null references buchung,
  posten_id uuid not null references buchung,
  art text not null check (art in ('forderung', 'verbindlichkeit')),
  betrag numeric(15, 2) not null check (betrag <> 0),
  datum date not null,
  weg text not null check (weg in ('bank', 'bar', 'privat_ausgelegt')),
  konto text not null,
  bankkonto_id uuid references bankkonto,
  angelegt_am timestamptz not null
);
create index on zahlung (posten_id);
create index on zahlung (buchung_id);
select decuma_mandant_table('zahlung');
select decuma_insert_only('zahlung');

-- A Bankumsatz linked to a Buchung; `eigene_buchung`: the link posted it.
create table zuordnung (
  mandant_id uuid not null references mandant,
  id uuid primary key,
  umsatz_id uuid not null references bankumsatz,
  buchung_id uuid not null references buchung,
  betrag numeric(15, 2) not null,
  eigene_buchung boolean not null,
  angelegt_am timestamptz not null
);
create index on zuordnung (umsatz_id);
create index on zuordnung (buchung_id);
select decuma_mandant_table('zuordnung');
select decuma_insert_only('zuordnung');

-- "Zuordnung lösen": the end of a link, with the Storno it posted.
create table zuordnung_loesung (
  mandant_id uuid not null references mandant,
  zuordnung_id uuid primary key references zuordnung,
  storno_id uuid references buchung,
  geloest_am timestamptz not null
);
select decuma_mandant_table('zuordnung_loesung');
select decuma_insert_only('zuordnung_loesung');

-- The Vorgang (with its Rückfrage) of a Bankumsatz without candidate, or of an overpayment.
create table bankumsatz_vorgang (
  mandant_id uuid not null references mandant,
  umsatz_id uuid not null references bankumsatz,
  vorgang_id uuid not null references vorgang,
  primary key (umsatz_id, vorgang_id)
);
select decuma_mandant_table('bankumsatz_vorgang');
select decuma_insert_only('bankumsatz_vorgang');

-- A payment (its Buchung) that does not count toward the Gesamtumsatz (§ 19 Abs. 2 UStG), as a
-- person answered; or the answer that the previous year did not exceed the limit (`jahr`).
create table umsatz_ausnahme (
  mandant_id uuid not null references mandant,
  id uuid primary key,
  buchung_id uuid references buchung,
  jahr int,
  grund text not null check (grund <> ''),
  rueckfrage_id uuid not null references rueckfrage,
  actor jsonb not null,
  erfasst_am timestamptz not null,
  check ((buchung_id is null) <> (jahr is null))
);
select decuma_mandant_table('umsatz_ausnahme');
select decuma_insert_only('umsatz_ausnahme');

-- A Rückfrage of the threshold watch belongs to a Vorgang without Beleg; it names its year.
alter table rueckfrage add column bezug jsonb;

-- Master data of the Kleinunternehmer status: the Verzicht, the reason of a change, the day the
-- business began.
alter table stammdaten_verlauf drop constraint stammdaten_verlauf_feld_check;
alter table stammdaten_verlauf add constraint stammdaten_verlauf_feld_check
  check (feld in ('besteuerungsart', 'voranmeldungszeitraum', 'kleinunternehmer', 'wirtschaftsjahr_beginn_monat',
    'dauerfristverlaengerung', 'finanzamt_land', 'kleinunternehmer_verzicht', 'kleinunternehmer_wechsel', 'taetigkeit_beginn'));
