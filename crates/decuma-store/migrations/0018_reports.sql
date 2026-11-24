-- Reports 1 (#129, ADR 0032): rule sets of the Gliederung and the BWA.
alter table regelwerk_version drop constraint regelwerk_version_art_check;
alter table regelwerk_version add constraint regelwerk_version_art_check
  check (art in ('kontenrahmen', 'steuerschluessel', 'kategorie', 'formulardefinition', 'frist', 'grenze', 'zins',
                 'e_rechnung', 'ustid', 'gliederung', 'bwa'));

-- Kostenstellen: an optional dimension on a Buchungszeile. Archiving and deleting are Commands, so
-- the row is not insert-only; a Kostenstelle that a line names cannot be deleted (foreign key).
create table kostenstelle (
  mandant_id uuid not null references mandant,
  id uuid primary key,
  nummer text not null check (nummer <> ''),
  bezeichnung text not null check (bezeichnung <> ''),
  angelegt_am timestamptz not null,
  archiviert_am timestamptz,
  unique (mandant_id, nummer)
);
select decuma_mandant_table('kostenstelle');

alter table buchungszeile add column kostenstelle_id uuid references kostenstelle;

-- Master data: how the profit is determined (balance sheet or Einnahmenüberschussrechnung).
alter table stammdaten_verlauf drop constraint stammdaten_verlauf_feld_check;
alter table stammdaten_verlauf add constraint stammdaten_verlauf_feld_check
  check (feld in ('besteuerungsart', 'voranmeldungszeitraum', 'kleinunternehmer', 'wirtschaftsjahr_beginn_monat',
    'dauerfristverlaengerung', 'finanzamt_land', 'kleinunternehmer_verzicht', 'kleinunternehmer_wechsel', 'taetigkeit_beginn',
    'gewinnermittlung'));

-- Search and reports read per Mandant and date; plain indexes, the query limits the rest.
create index on buchung (mandant_id, datum);
create index on belegdaten (mandant_id);

-- Personenkonten: Debitoren 10000-69999 and Kreditoren 70000-99999 are own Konten of five digits.
alter table konto_eigen drop constraint konto_eigen_nummer_check;
alter table konto_eigen add constraint konto_eigen_nummer_check check (nummer ~ '^[0-9]{4,5}$');
