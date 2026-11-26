-- Books 7: the rates of the day a Bankkonto in another currency converts with (kb umsatzsteuer/
-- waehrungsumrechnung.md, "Bankkonto in fremder Währung", Regel Nr. 3 and 6).

-- The euro reference rates of the ECB as the installation fetched them (a job of `serve`, the same
-- for every Mandant): units of the currency per euro, as published. A published rate never changes.
create table referenzkurs (
  tag date not null,
  waehrung text not null check (waehrung ~ '^[A-Z]{3}$' and waehrung <> 'EUR'),
  kurs numeric not null check (kurs > 0),
  quelle_url text not null,
  abgerufen_am timestamptz not null,
  primary key (tag, waehrung)
);
grant select, insert on referenzkurs to decuma_app;
select decuma_insert_only('referenzkurs');

-- A rate of a day a person recorded from a document (an installation without the feed, or the
-- bank's own rate); it wins over the ECB's of the same day.
create table referenzkurs_eingabe (
  mandant_id uuid not null references mandant,
  id uuid not null,
  waehrung text not null check (waehrung ~ '^[A-Z]{3}$' and waehrung <> 'EUR'),
  tag date not null,
  kurs numeric not null check (kurs > 0),
  nachweis text not null check (nachweis <> ''),
  erfasst_am timestamptz not null,
  actor jsonb not null,
  primary key (mandant_id, id),
  unique (mandant_id, waehrung, tag)
);
select decuma_mandant_table('referenzkurs_eingabe');
select decuma_insert_only('referenzkurs_eingabe');
