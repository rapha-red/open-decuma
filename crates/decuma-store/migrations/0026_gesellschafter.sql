-- Books 4 block 3: the Gesellschafter of a Personengesellschaft (verdict 11) and the waived rest
-- of a Posten. The Gesellschafter of a Personengesellschaft, each with an Entnahme and an Einlage Konto of the Vollhafter blocks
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

-- open_item.write_off_remainder: a waived rest settles its Posten as a payment of the way 'erlass'.
alter table zahlung drop constraint zahlung_weg_check;
alter table zahlung add constraint zahlung_weg_check check (weg in ('bank', 'bar', 'privat_ausgelegt', 'erlass'));

-- The Anschrift of the Mandant as master data (§ 14 Abs. 4 Satz 1 Nr. 1 UStG: on outgoing invoices,
-- and compared with the recipient of incoming ones).
alter table mandant add column strasse text, add column plz text, add column ort text;

-- Books 4 block 3: the insolvency events of Abschnitt 17.1 Abs. 12, 13 and 16 UStAE as grounds of a
-- write-off; a row on a Verbindlichkeit is the debtor's Vorsteuer correction.
alter table forderungsausfall drop constraint forderungsausfall_grund_check;
alter table forderungsausfall add constraint forderungsausfall_grund_check
  check (grund in ('insolvenz', 'vorlaeufiger_verwalter', 'abweisung_mangels_masse', 'uneinbringlich'));
