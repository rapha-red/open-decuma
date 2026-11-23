-- Accounts and sessions, Mandant with master data, Personen and Betriebe, API-Schlüssel and
-- the Freigaberichtlinie (Foundation 4).

alter table mandant
  add column mandantenart text not null default 'juristische_person'
    check (mandantenart in ('juristische_person', 'personengesellschaft', 'natuerliche_person')),
  add column inhaber_account_id uuid,
  add column steuernummer text,
  add column ust_idnr text,
  add column finanzamt text,
  add column registergericht text,
  add column registernummer text;
alter table mandant alter column mandantenart drop default;

-- A person's login. Password as Argon2id PHC string; second factor as TOTP secret (base32).
create table account (
  account_id uuid primary key,
  email text not null,
  anzeigename text,
  passwort_hash text not null,
  totp_geheimnis text,
  totp_aktiv boolean not null default false,
  erstellt_am timestamptz not null
);
select decuma_account_table('account');

-- Sign-in needs to find the Account by e-mail before any Account is known: the one global
-- table with an Account id. It holds the normalised address and the id, nothing else.
create table login_email (
  email text primary key,
  account_id uuid not null
);
grant select, insert, update, delete on login_email to decuma_app;
grant select, delete on login_email to decuma_deletion;

create table sitzung (
  account_id uuid not null,
  id uuid primary key,
  token_hash bytea not null,
  erstellt_am timestamptz not null,
  laeuft_ab_am timestamptz not null,
  beendet_am timestamptz,
  adresse text
);
select decuma_account_table('sitzung');

-- Failed sign-ins, for throttling per Account and per address.
create table anmeldefehler (
  account_id uuid not null,
  at timestamptz not null
);
create index on anmeldefehler (account_id, at);
select decuma_account_table('anmeldefehler');
select decuma_insert_only('anmeldefehler');

create table anmeldefehler_adresse (
  adresse text not null,
  at timestamptz not null
);
create index on anmeldefehler_adresse (adresse, at);
grant select, insert on anmeldefehler_adresse to decuma_app;

-- The Mandanten an Account owns, for the list a switcher shows. The column is not called
-- mandant_id on purpose: this is an Account-scoped table.
create table account_mandant (
  account_id uuid not null,
  mandant uuid not null,
  primary key (account_id, mandant)
);
select decuma_account_table('account_mandant');

create table person (
  mandant_id uuid not null references mandant,
  id uuid primary key,
  vorname text not null,
  nachname text not null,
  angelegt_am timestamptz not null
);
select decuma_mandant_table('person');

create table betrieb (
  mandant_id uuid not null references mandant,
  id uuid primary key,
  person_id uuid references person,
  bezeichnung text not null,
  angelegt_am timestamptz not null
);
select decuma_mandant_table('betrieb');

-- Master data that change from one year to the next: appended with a valid-from date.
create table stammdaten_verlauf (
  mandant_id uuid not null references mandant,
  feld text not null check (feld in ('besteuerungsart', 'voranmeldungszeitraum', 'kleinunternehmer', 'wirtschaftsjahr_beginn_monat')),
  gueltig_ab date not null,
  wert jsonb not null,
  erfasst_am timestamptz not null,
  primary key (mandant_id, feld, gueltig_ab)
);
select decuma_mandant_table('stammdaten_verlauf');
select decuma_insert_only('stammdaten_verlauf');

create table api_schluessel (
  mandant_id uuid not null references mandant,
  id uuid primary key,
  bezeichnung text not null,
  token_hash bytea not null,
  freigabeklassen text[] not null,
  gueltig_bis timestamptz,
  widerrufen_am timestamptz,
  erstellt_am timestamptz not null
);
select decuma_mandant_table('api_schluessel');

-- Rows of (Actor kind or specific Actor, Freigabeklasse) -> allow or ask. The condition
-- column waits for the condition language of the Regel engine.
create table freigaberichtlinie (
  mandant_id uuid not null references mandant,
  id uuid primary key,
  actor_kind text not null check (actor_kind in ('api_schluessel', 'regel', 'agent')),
  actor_id uuid,
  freigabeklasse text not null check (freigabeklasse in ('ledger_write', 'filing', 'money', 'external_communication')),
  entscheidung text not null check (entscheidung in ('allow', 'ask')),
  bedingung jsonb check (bedingung is null)
);
create unique index on freigaberichtlinie (mandant_id, actor_kind, coalesce(actor_id, '00000000-0000-0000-0000-000000000000'), freigabeklasse);
select decuma_mandant_table('freigaberichtlinie');
