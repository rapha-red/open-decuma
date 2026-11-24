-- Books 3 (ADR 0029): Einnahmen. Master data (Geschäftspartner, Produkte), Rechnungen with their
-- Nummernkreis, deliveries, Angebote, series and Mahnungen. An issued Rechnung never changes (the
-- trigger below); its state is derived from its Buchung, its Offener Posten and its deliveries.

alter table regelwerk_version drop constraint regelwerk_version_art_check;
alter table regelwerk_version add constraint regelwerk_version_art_check
  check (art in ('kontenrahmen', 'steuerschluessel', 'kategorie', 'formulardefinition', 'frist', 'grenze', 'zins'));

create table geschaeftspartner (
  mandant_id uuid not null references mandant,
  id uuid primary key,
  rollen text[] not null check (rollen <@ array['kunde', 'lieferant'] and cardinality(rollen) > 0),
  name text not null check (name <> ''),
  nummer text,
  strasse text,
  plz text,
  ort text,
  land text not null,
  sitz text not null check (sitz in ('inland', 'eu', 'drittland')),
  email_rechnung text,
  ust_idnr text,
  steuernummer text,
  zahlungsziel_tage int check (zahlungsziel_tage >= 0),
  kundenart text check (kundenart in ('unternehmer', 'verbraucher')),
  ustid_pruefung jsonb,
  erstellt_am timestamptz not null,
  archiviert_am timestamptz
);
select decuma_mandant_table('geschaeftspartner');

create table produkt (
  mandant_id uuid not null references mandant,
  id uuid primary key,
  name text not null check (name <> ''),
  einheit text not null,
  preis_netto numeric(15, 2) not null,
  kategorie text not null,
  steuersatz numeric(5, 2),
  art text not null check (art in ('leistung', 'lieferung')),
  beschreibung text,
  erstellt_am timestamptz not null,
  archiviert_am timestamptz
);
select decuma_mandant_table('produkt');

-- Per Betrieb: the sender, the logo (a stored file), the pattern and next number of its own
-- Nummernkreis, the default payment term.
create table rechnungsangaben (
  mandant_id uuid not null references mandant,
  betrieb_id uuid primary key references betrieb,
  absender jsonb not null default '{}',
  logo bytea,
  muster text not null default 'RE-{jahr}-{nummer:4}',
  naechste bigint not null default 1 check (naechste >= 1),
  zahlungsziel_tage int check (zahlungsziel_tage >= 0)
);
select decuma_mandant_table('rechnungsangaben');

-- A Rechnung: an Entwurf (no number, may change or be deleted) or issued (immutable). `quelle`
-- null: the product's Nummernkreis; else the source of an own or delivered Rechnung, whose
-- number is judged per source. `kunde` and `absender` are the data as issued.
create table rechnung (
  mandant_id uuid not null references mandant,
  id uuid primary key,
  betrieb_id uuid not null references betrieb,
  art text not null check (art in ('rechnung', 'storno', 'korrektur')),
  quelle text,
  nummer text,
  zaehler bigint,
  rechnungsdatum date,
  faellig_am date,
  leistungsdatum date,
  leistung_von date,
  leistung_bis date,
  kunde_id uuid not null references geschaeftspartner,
  kunde jsonb,
  absender jsonb,
  positionen jsonb not null,
  text text,
  zahlungsziel_tage int,
  hinweise jsonb not null default '[]',
  storno_von uuid references rechnung,
  korrektur_von uuid references rechnung,
  angebot_id uuid,
  serie_id uuid,
  buchung_id uuid references buchung,
  datei bytea,
  erstellt_am timestamptz not null,
  erstellt_von jsonb not null,
  ausgestellt_am timestamptz,
  ausgestellt_von jsonb,
  check ((nummer is null) = (ausgestellt_am is null))
);
-- One Unternehmer per Mandant (ADR 0025): a number is unique over all its Betriebe
-- (Abschnitt 14.5 Abs. 11 Satz 4 UStAE), so each Betrieb needs a pattern of its own.
create unique index rechnung_eigene_nummer on rechnung (mandant_id, nummer) where quelle is null and nummer is not null;
create index on rechnung (kunde_id);
select decuma_mandant_table('rechnung');

create function decuma_rechnung_unveraenderlich() returns trigger language plpgsql as $$
begin
  if old.ausgestellt_am is not null and not (tg_op = 'DELETE' and current_user = 'decuma_deletion') then
    raise exception 'an issued Rechnung never changes' using errcode = 'P0001';
  end if;
  return case when tg_op = 'DELETE' then old else new end;
end $$;
create trigger rechnung_unveraenderlich before update or delete on rechnung
  for each row execute function decuma_rechnung_unveraenderlich();

-- A delivery of a Rechnung or a Mahnung: by e-mail with the mail server's answer, or marked as
-- sent another way. A later state (a bounce) is a new row.
create table zustellung (
  mandant_id uuid not null references mandant,
  id uuid primary key,
  rechnung_id uuid references rechnung,
  mahnung_id uuid,
  weg text not null check (weg in ('email', 'post', 'eigenes_mailprogramm', 'persoenlich')),
  an text,
  am timestamptz not null,
  datum date not null,
  zustand text not null check (zustand in ('uebergeben', 'zugestellt', 'zurueckgewiesen')),
  grund text,
  von jsonb not null
);
create index on zustellung (rechnung_id);
select decuma_mandant_table('zustellung');
select decuma_insert_only('zustellung');

create table angebot (
  mandant_id uuid not null references mandant,
  id uuid primary key,
  kunde_id uuid not null references geschaeftspartner,
  nummer text,
  bezeichnung text,
  datum date not null,
  gueltig_bis date,
  netto numeric(15, 2) not null,
  steuersatz numeric(5, 2) not null,
  zustand text not null check (zustand in ('offen', 'angenommen', 'abgelehnt')),
  seiten bytea[] not null default '{}',
  erstellt_am timestamptz not null
);
select decuma_mandant_table('angebot');

create table serie (
  mandant_id uuid not null references mandant,
  id uuid primary key,
  betrieb_id uuid not null references betrieb,
  kunde_id uuid not null references geschaeftspartner,
  positionen jsonb not null,
  intervall text not null check (intervall in ('monat', 'quartal', 'jahr')),
  erster_lauf date not null,
  letzter_tag date,
  text text,
  zahlungsziel_tage int,
  ausstellen boolean not null,
  senden boolean not null,
  pausiert_am timestamptz,
  -- Runs before this day are not caught up (set on Fortsetzen).
  ab date not null,
  erstellt_am timestamptz not null
);
select decuma_mandant_table('serie');

-- One run of a series per due date: the Entwurf it created or the Rückfrage it raised.
create table serie_lauf (
  mandant_id uuid not null references mandant,
  serie_id uuid not null references serie,
  datum date not null,
  rechnung_id uuid references rechnung on delete set null,
  rueckfrage_id uuid references rueckfrage,
  am timestamptz not null,
  primary key (serie_id, datum)
);
select decuma_mandant_table('serie_lauf');

create table mahnwesen (
  mandant_id uuid primary key references mandant,
  einstellungen jsonb not null
);
select decuma_mandant_table('mahnwesen');

create table mahnung (
  mandant_id uuid not null references mandant,
  id uuid primary key,
  rechnung_id uuid not null references rechnung,
  stufe int not null check (stufe between 1 and 4),
  zustand text not null check (zustand in ('entwurf', 'gesendet', 'nicht_zugestellt', 'verworfen')),
  betreff text not null,
  text text not null,
  offen numeric(15, 2) not null,
  gebuehr numeric(15, 2) not null,
  gebuehren_bisher numeric(15, 2) not null,
  zinsen jsonb not null,
  summe numeric(15, 2) not null,
  datei bytea not null,
  erstellt_am timestamptz not null,
  erstellt_von jsonb not null,
  gesendet_am date
);
create index on mahnung (rechnung_id);
select decuma_mandant_table('mahnung');

create table mahnfall_aussetzung (
  mandant_id uuid not null references mandant,
  id uuid primary key,
  rechnung_id uuid not null references rechnung,
  grund text not null check (grund <> ''),
  am timestamptz not null,
  von jsonb not null,
  aufgehoben_am timestamptz
);
select decuma_mandant_table('mahnfall_aussetzung');

-- The Geschäftspartner a Buchung of Books 1 or 2 is linked to (optional).
create table buchung_partner (
  mandant_id uuid not null references mandant,
  buchung_id uuid primary key references buchung,
  geschaeftspartner_id uuid not null references geschaeftspartner
);
select decuma_mandant_table('buchung_partner');
select decuma_insert_only('buchung_partner');

-- Ids of Mandanten with a series or automatic Mahnungen: the instance clock visits these
-- (row-level security hides the Mandanten from a scan). No content; a stale id is skipped.
create table takt (
  id uuid primary key
);
grant select, insert, delete on takt to decuma_app;
