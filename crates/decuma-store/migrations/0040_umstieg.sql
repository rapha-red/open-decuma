-- Migration 1 (#126): switching from another program. An Umstieg holds the DATEV-Format files
-- (stored unchanged in the Belegablage, by hash), the balances of the old program and the answers
-- of the Mandant until it is applied in one step; `buchungen` are what it posted, reversed as a
-- whole by umstieg.zuruecknehmen.
create table umstieg (
  mandant_id uuid not null references mandant,
  id uuid primary key,
  betrieb_id uuid not null references betrieb,
  art text not null check (art in ('jahresbeginn', 'laufendes_jahr')),
  -- The first day of the books in Decuma; the day before is the cut.
  beginn date not null,
  zustand text not null default 'offen' check (zustand in ('offen', 'angewendet', 'zurueckgenommen')),
  dateien jsonb not null default '[]',
  -- Konto to balance (Soll minus Haben) of the old program at the cut, and the opening values.
  salden jsonb,
  eroeffnung jsonb,
  -- Konto to the reason a difference is accepted.
  akzeptiert jsonb not null default '{}',
  meldungen jsonb not null default '{}',
  antworten jsonb not null default '{}',
  konten jsonb not null default '{}',
  checkliste jsonb not null default '{}',
  buchungen uuid[] not null default '{}',
  analyse_hash text,
  angewendet_am timestamptz,
  erstellt_am timestamptz not null
);
select decuma_mandant_table('umstieg');

-- The Mandant's answer for a BU-Schlüssel or an account with automatic function of the old
-- program: the own Steuerschlüssel, none for no tax. Remembered for the next file.
create table umstieg_zuordnung (
  mandant_id uuid not null references mandant,
  betrieb_id uuid not null references betrieb,
  art text not null check (art in ('bu', 'konto')),
  schluessel text not null,
  steuerschluessel text,
  am timestamptz not null,
  primary key (betrieb_id, art, schluessel)
);
select decuma_mandant_table('umstieg_zuordnung');

-- The numbers the Berater of the Mandant uses in the DATEV-Format header (Vorlaufzeile fields 11
-- and 12); master data the person enters, never invented.
alter table betrieb add column datev_beraternummer integer check (datev_beraternummer between 1001 and 9999999),
  add column datev_mandantennummer integer check (datev_mandantennummer between 1 and 99999);

-- A Buchung that is a Generalumkehr (kb datev-format-export-und-import.md, "Generalumkehr"): its
-- lines stay positive on the side the Kennzeichen names, and the reports count each as a negative
-- amount on the other side, so the turnover totals go down instead of up (datev-zeile-020).
create table buchung_generalumkehr (
  mandant_id uuid not null references mandant,
  buchung_id uuid primary key references buchung
);
select decuma_mandant_table('buchung_generalumkehr');
select decuma_insert_only('buchung_generalumkehr');

-- The rule data of the DATEV-Format keys and accounts (art datev).
alter table regelwerk_version drop constraint regelwerk_version_art_check;
alter table regelwerk_version add constraint regelwerk_version_art_check
  check (art in ('kontenrahmen', 'steuerschluessel', 'kategorie', 'formulardefinition', 'frist', 'grenze', 'zins',
                 'e_rechnung', 'ustid', 'gliederung', 'bwa', 'einkommensteuer', 'lohn', 'kurs', 'storno', 'abschluss',
                 'verwaltung', 'datev'));
