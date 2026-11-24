-- Books 4 (#124, ADR 0031): BMF exchange rates as rule data, rates entered by a person, the
-- conversion a Buchung was booked with.
alter table regelwerk_version drop constraint regelwerk_version_art_check;
alter table regelwerk_version add constraint regelwerk_version_art_check
  check (art in ('kontenrahmen', 'steuerschluessel', 'kategorie', 'formulardefinition', 'frist', 'grenze', 'zins',
                 'e_rechnung', 'ustid', 'gliederung', 'bwa', 'einkommensteuer', 'lohn', 'kurs'));

-- A monthly rate entered by a person from the official publication (insert-only).
create table kurs_eingabe (
  mandant_id uuid not null references mandant,
  id uuid not null,
  waehrung text not null check (waehrung ~ '^[A-Z]{3}$' and waehrung <> 'EUR'),
  monat date not null check (extract(day from monat) = 1),
  kurs numeric(12, 6) not null check (kurs > 0),
  veroeffentlicht_am date not null,
  fundstelle text not null check (fundstelle <> ''),
  erfasst_am timestamptz not null,
  actor jsonb not null,
  primary key (mandant_id, id),
  unique (mandant_id, waehrung, monat)
);

select decuma_mandant_table('kurs_eingabe');
select decuma_insert_only('kurs_eingabe');

-- The conversion a Buchung was booked with (insert-only, with the immutable Buchung).
create table umrechnung (
  mandant_id uuid not null references mandant,
  buchung_id uuid not null,
  waehrung text not null,
  monat date not null,
  kurs numeric(12, 6) not null,
  quelle text not null check (quelle in ('regelwerk', 'person')),
  fundstelle text not null,
  quelle_url text,
  betraege jsonb not null,
  primary key (mandant_id, buchung_id)
);
select decuma_mandant_table('umrechnung');
select decuma_insert_only('umrechnung');

-- The write-off of the remainder of a Forderung (§ 17 Abs. 2 Nr. 1 UStG); it ends with the Storno
-- of its Buchung.
create table forderungsausfall (
  mandant_id uuid not null references mandant,
  buchung_id uuid not null,
  posten_id uuid not null,
  datum date not null,
  grund text not null check (grund in ('insolvenz', 'uneinbringlich')),
  betrag numeric(15, 2) not null check (betrag > 0),
  primary key (mandant_id, buchung_id)
);
select decuma_mandant_table('forderungsausfall');
select decuma_insert_only('forderungsausfall');

-- The Kassenbuch (D-279): a Kasse with a fixed opening balance, its entries insert-only.
create table kasse (
  mandant_id uuid not null references mandant,
  id uuid not null,
  betrieb_id uuid not null,
  name text not null check (name <> ''),
  konto text not null,
  anfangsbestand numeric(15, 2) not null check (anfangsbestand >= 0),
  eroeffnet_am date not null,
  angelegt_am timestamptz not null,
  primary key (mandant_id, id),
  unique (mandant_id, konto)
);
select decuma_mandant_table('kasse');
select decuma_insert_only('kasse');

create table kassenbuch_eintrag (
  mandant_id uuid not null references mandant,
  id uuid not null,
  kasse_id uuid not null,
  nummer bigint not null check (nummer > 0),
  datum date not null,
  erfasst_am timestamptz not null,
  art text not null check (art in ('betriebseinnahme', 'betriebsausgabe', 'privateinlage', 'privatentnahme',
                                   'geldtransit', 'tagesabschluss', 'kassendifferenz', 'storno')),
  betrag numeric(15, 2) not null check (betrag <> 0),
  text text not null,
  beleg_id uuid,
  buchung_id uuid not null,
  storno_von uuid,
  actor jsonb not null,
  primary key (mandant_id, id),
  unique (mandant_id, kasse_id, nummer),
  unique (mandant_id, storno_von)
);
select decuma_mandant_table('kassenbuch_eintrag');
select decuma_insert_only('kassenbuch_eintrag');
