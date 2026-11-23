-- Books 1: Eingang (Einlieferung, Beleg, Belegdaten, Vorgang, Rückfrage), Kontenplan and Journal.
-- A stored file is a `datei` now; a Beleg is an ordered list of them. Buchungen, Buchungszeilen,
-- Belegdaten and Einlieferungen are insert-only; a Vorgang and a Rückfrage change state through
-- Commands (the Command-Log keeps every change).

alter table beleg rename to datei;
alter index beleg_pkey rename to datei_pkey;

alter table regelwerk_version drop constraint regelwerk_version_art_check;
alter table regelwerk_version add constraint regelwerk_version_art_check
  check (art in ('kontenrahmen', 'steuerschluessel', 'kategorie', 'formulardefinition', 'frist'));

-- The duplicates setting of the Eingang.
create table eingang_einstellung (
  mandant_id uuid primary key references mandant,
  dubletten text not null check (dubletten in ('ablehnen', 'zulassen')),
  geaendert_am timestamptz not null
);
select decuma_mandant_table('eingang_einstellung');

-- One receipt over one Kanal; `schluessel` is the idempotency key of the call, else the hex of the
-- Beleg identity.
create table einlieferung (
  mandant_id uuid not null references mandant,
  id uuid primary key,
  kanal text not null check (kanal in ('app', 'api')),
  actor jsonb not null,
  schluessel text not null,
  seiten bytea[] not null,
  eingegangen_am timestamptz not null
);
select decuma_mandant_table('einlieferung');
select decuma_insert_only('einlieferung');

-- Unit of work. `vorher` is the state before the current Buchung, for "Rückgängig".
create table vorgang (
  mandant_id uuid not null references mandant,
  id uuid primary key,
  betrieb_id uuid not null references betrieb,
  zustand text not null check (zustand in ('neu', 'gelesen', 'vorgeschlagen', 'rueckfrage', 'gebucht', 'erledigt_ohne_buchung')),
  vorher text,
  vorschlag jsonb,
  erstellt_am timestamptz not null,
  erstellt_von jsonb not null,
  gebucht_von jsonb,
  gebucht_am timestamptz,
  erledigt_grund text,
  erledigt_notiz text,
  geaendert_am timestamptz not null
);
select decuma_mandant_table('vorgang');

-- A Beleg: ordered pages (hashes of `datei`), identity = SHA-256 over the ordered page hashes.
-- An Eigenbeleg has no pages and its fields in `eigenbeleg`. Never changes.
create table beleg (
  mandant_id uuid not null references mandant,
  id uuid primary key,
  nummer bigint not null,
  identitaet bytea not null check (length(identitaet) = 32),
  seiten bytea[] not null,
  einlieferung_id uuid references einlieferung,
  vorgang_id uuid references vorgang,
  dublette_von uuid references beleg,
  ersetzt uuid[] not null default '{}',
  eigenbeleg jsonb,
  eingang_am timestamptz not null,
  unique (mandant_id, nummer)
);
create index on beleg (mandant_id, identitaet);
select decuma_mandant_table('beleg');
select decuma_insert_only('beleg');

-- One reading or correction of a Beleg's data; a correction is a new record naming the earlier.
create table belegdaten (
  mandant_id uuid not null references mandant,
  id uuid primary key,
  beleg_id uuid not null references beleg,
  quelle text not null check (quelle in ('person', 'port', 'struktur')),
  actor jsonb not null,
  erfasst_am timestamptz not null,
  felder jsonb not null,
  begruendung text,
  ersetzt uuid references belegdaten
);
create index on belegdaten (beleg_id, erfasst_am);
select decuma_mandant_table('belegdaten');
select decuma_insert_only('belegdaten');

create table rueckfrage (
  mandant_id uuid not null references mandant,
  id uuid primary key,
  vorgang_id uuid not null references vorgang,
  art text not null,
  antworten jsonb not null,
  andere_beleg_id uuid references beleg,
  zustand text not null check (zustand in ('offen', 'beantwortet', 'zurueckgezogen')),
  antwort text,
  erstellt_am timestamptz not null,
  beantwortet_am timestamptz
);
select decuma_mandant_table('rueckfrage');

-- The Kontenplan of a Betrieb: the Kontenrahmen version it started from, plus its own Konten.
create table kontenplan (
  mandant_id uuid not null references mandant,
  betrieb_id uuid primary key references betrieb,
  kontenrahmen text not null,
  kontenrahmen_ab date not null,
  angelegt_am timestamptz not null
);
select decuma_mandant_table('kontenplan');
select decuma_insert_only('kontenplan');

create table konto_eigen (
  mandant_id uuid not null references mandant,
  betrieb_id uuid not null references betrieb,
  nummer text not null check (nummer ~ '^[0-9]{4}$'),
  art text not null check (art in ('aktiv', 'passiv', 'eigenkapital', 'ertrag', 'aufwand', 'steuer')),
  bezeichnung text not null,
  angelegt_am timestamptz not null,
  primary key (betrieb_id, nummer)
);
select decuma_mandant_table('konto_eigen');
select decuma_insert_only('konto_eigen');

-- The Journal: one per Betrieb, numbered gaplessly under the chain lock of the Command-Log.
create table buchung (
  mandant_id uuid not null references mandant,
  id uuid primary key,
  betrieb_id uuid not null references betrieb,
  nummer bigint not null,
  datum date not null,
  text text not null,
  storno_von uuid unique references buchung,
  korrektur_von uuid references buchung,
  vorgang_id uuid references vorgang,
  erfassung jsonb,
  erstellt_am timestamptz not null,
  actor jsonb not null,
  unique (betrieb_id, nummer)
);
select decuma_mandant_table('buchung');
select decuma_insert_only('buchung');

create table buchungszeile (
  mandant_id uuid not null references mandant,
  buchung_id uuid not null references buchung,
  pos int not null,
  konto text not null,
  seite text not null check (seite in ('soll', 'haben')),
  betrag numeric(15, 2) not null check (betrag > 0),
  steuerschluessel text,
  steuerschluessel_ab date,
  rolle text check (rolle in ('basis', 'steuer', 'vorsteuer', 'nicht_abziehbar')),
  meldedatum date,
  primary key (buchung_id, pos),
  check ((steuerschluessel is null) = (rolle is null))
);
create index on buchungszeile (mandant_id, konto);
select decuma_mandant_table('buchungszeile');
select decuma_insert_only('buchungszeile');

-- The evidence of a Buchung: at creation at least one row; later a further Beleg may be added.
create table buchung_beleg (
  mandant_id uuid not null references mandant,
  buchung_id uuid not null references buchung,
  beleg_id uuid not null references beleg,
  hinzugefuegt_am timestamptz not null,
  primary key (buchung_id, beleg_id)
);
select decuma_mandant_table('buchung_beleg');
select decuma_insert_only('buchung_beleg');

-- Download references now also stand for the ZIP of the original files.
alter table datei_ref drop constraint datei_ref_inhalt_check;
alter table datei_ref add constraint datei_ref_inhalt_check check (inhalt in ('export', 'belege'));
