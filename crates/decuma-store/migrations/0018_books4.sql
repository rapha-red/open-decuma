-- Books 4 (#124, ADR 0031): BMF exchange rates as rule data, rates entered by a person, the
-- conversion a Buchung was booked with.
alter table regelwerk_version drop constraint regelwerk_version_art_check;
alter table regelwerk_version add constraint regelwerk_version_art_check
  check (art in ('kontenrahmen', 'steuerschluessel', 'kategorie', 'formulardefinition', 'frist', 'grenze', 'zins',
                 'e_rechnung', 'ustid', 'kurs'));

-- A monthly rate entered by a person from the official publication (insert-only).
create table kurs_eingabe (
  mandant_id uuid not null references mandant(id) on delete cascade,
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
  mandant_id uuid not null references mandant(id) on delete cascade,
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
