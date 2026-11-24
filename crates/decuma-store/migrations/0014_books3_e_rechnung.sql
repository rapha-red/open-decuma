-- Books 3, second step (#123, ADR 0029): the e-invoice file of a Rechnung, the reason of a Storno
-- or Korrektur with its day, Teilleistungen, an agreed calendar date of payment, and the records
-- of the USt-IdNr. confirmation (each query a row of its own, never overwritten).

alter table regelwerk_version drop constraint regelwerk_version_art_check;
alter table regelwerk_version add constraint regelwerk_version_art_check
  check (art in ('kontenrahmen', 'steuerschluessel', 'kategorie', 'formulardefinition', 'frist', 'grenze', 'zins',
                 'e_rechnung', 'ustid'));

alter table rechnung drop constraint rechnung_art_check;
alter table rechnung add constraint rechnung_art_check check (art in ('rechnung', 'storno', 'korrektur', 'berichtigung'));
alter table rechnung
  add column teilleistungen boolean not null default false,
  add column zahlungstermin_vereinbart boolean not null default false,
  add column grund text check (grund in ('entgelt_geaendert', 'steuer_zu_niedrig', 'angaben_falsch', 'neu_ausstellen')),
  add column wirksam_am date,
  add column format text not null default 'pdf' check (format in ('pdf', 'zugferd', 'xrechnung')),
  add column xml bytea;

alter table geschaeftspartner
  add column leitweg_id text,
  add column e_rechnung text check (e_rechnung in ('zugferd', 'xrechnung', 'pdf'));

create table ustid_abfrage (
  mandant_id uuid not null references mandant,
  id uuid primary key,
  geschaeftspartner_id uuid references geschaeftspartner,
  ust_idnr text not null,
  art text not null check (art in ('einfach', 'qualifiziert', 'format')),
  anfrage jsonb not null,
  antwort jsonb,
  status text,
  ergebnis text not null check (ergebnis in ('bestaetigt', 'ungueltig', 'nicht_moeglich')),
  quelle text not null,
  angefragt_am timestamptz not null
);
create index on ustid_abfrage (geschaeftspartner_id);
select decuma_mandant_table('ustid_abfrage');
select decuma_insert_only('ustid_abfrage');
