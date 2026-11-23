-- Filing 1: Freigabe bound to the hash of a Meldungsstand, Übermittlung and its result, the
-- Rückfrage about the Organkreis, the Sondervorauszahlung (ADR 0025). A Meldung in state Entwurf
-- is computed on every read and stored nowhere; what is stored is insert-only, except the answer
-- about the Organkreis, whose every change is a Command.
-- Numbered 0010: 0009 is the Fristen part of the same ticket (ADR 0026).

-- The hook of Books 2: a line posted at payment (Istversteuerung) counts by its payment day.
alter table buchungszeile add column bei_zahlung boolean not null default false;

-- A Freigabe: the Meldungsstand the person saw, its hash and the Buchungszeilen behind each value.
create table meldung_freigabe (
  mandant_id uuid not null references mandant,
  id uuid primary key,
  meldung text not null,
  version int not null check (version >= 1),
  hash bytea not null check (length(hash) = 32),
  stand jsonb not null,
  werte jsonb not null,
  formular text not null,
  formular_ab date not null,
  stammdaten jsonb not null,
  ohne_vorgaenge uuid[] not null default '{}',
  actor jsonb not null,
  erstellt_am timestamptz not null
);
create index on meldung_freigabe (mandant_id, meldung, erstellt_am);
select decuma_mandant_table('meldung_freigabe');
select decuma_insert_only('meldung_freigabe');

-- One Übermittlung of one version: begun on a way (with the input sheet as its protocol), or
-- recorded as filed elsewhere (`extern`, without a Freigabe). Its result is a row of its own.
create table uebermittlung (
  mandant_id uuid not null references mandant,
  id uuid primary key,
  meldung text not null,
  meldungsart text not null,
  von date not null,
  bis date not null,
  version int not null check (version >= 1),
  freigabe_id uuid references meldung_freigabe,
  weg text not null,
  hash bytea not null check (length(hash) = 32),
  stand jsonb not null,
  stammdaten jsonb not null,
  protokoll jsonb,
  actor jsonb not null,
  begonnen_am timestamptz not null,
  check ((weg = 'extern') = (freigabe_id is null))
);
create index on uebermittlung (mandant_id, meldung);
select decuma_mandant_table('uebermittlung');
select decuma_insert_only('uebermittlung');

create table uebermittlung_ergebnis (
  mandant_id uuid not null references mandant,
  uebermittlung_id uuid primary key references uebermittlung,
  ergebnis text not null check (ergebnis in ('angenommen', 'abgelehnt')),
  transferticket text check (transferticket <> ''),
  grund text,
  uebermittelt_am date,
  protokoll jsonb,
  protokoll_datei bytea,
  actor jsonb not null,
  erfasst_am timestamptz not null,
  check ((ergebnis = 'angenommen') = (transferticket is not null and uebermittelt_am is not null))
);
select decuma_mandant_table('uebermittlung_ergebnis');
select decuma_insert_only('uebermittlung_ergebnis');

-- At most one accepted version per Meldung and version: a second Übermittlung of the same
-- version is refused by the Command and, should two race, by the database.
create table uebermittelt (
  mandant_id uuid not null references mandant,
  meldung text not null,
  version int not null,
  uebermittlung_id uuid not null references uebermittlung,
  primary key (mandant_id, meldung, version)
);
select decuma_mandant_table('uebermittelt');
select decuma_insert_only('uebermittelt');

-- "Gehört das Unternehmen zu einem Organkreis?"
create table organkreis_antwort (
  mandant_id uuid primary key references mandant,
  antwort text not null check (antwort in ('ja', 'nein')),
  beantwortet_am timestamptz not null,
  actor jsonb not null
);
select decuma_mandant_table('organkreis_antwort');

-- A Sondervorauszahlung anmeldet in the portal; the newest record of a year is deducted.
create table sondervorauszahlung (
  mandant_id uuid not null references mandant,
  id uuid primary key,
  jahr int not null,
  betrag numeric(15, 2) not null check (betrag >= 0 and betrag = trunc(betrag)),
  angemeldet_am date not null,
  abzug_in text not null,
  actor jsonb not null,
  erfasst_am timestamptz not null
);
select decuma_mandant_table('sondervorauszahlung');
select decuma_insert_only('sondervorauszahlung');
