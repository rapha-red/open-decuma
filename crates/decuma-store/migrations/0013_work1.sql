-- Work 1 (#125, ADR 0030): Zugriffe and invitations, Regeln and pending confirmations,
-- outbound and inbound webhooks, the e-mail receiver, notifications.

-- ---------- Team and Zugriffe ----------

-- The Account side of a Mandant: owned (inhaber) or reached through a Zugriff.
alter table account_mandant add column art text not null default 'inhaber' check (art in ('inhaber', 'zugriff'));

-- A grant by the Inhaber to another Account. Name and address as accepted, so that the Verlauf
-- keeps the name after a revocation.
create table zugriff (
  mandant_id uuid not null references mandant,
  id uuid primary key,
  mitglied uuid not null,
  name text not null,
  email text not null,
  rechte jsonb not null,
  nur_lesen boolean not null default false,
  zustand text not null check (zustand in ('erteilt', 'widerrufen')),
  erteilt_am timestamptz not null,
  widerrufen_am timestamptz
);
create unique index on zugriff (mandant_id, mitglied) where zustand = 'erteilt';
select decuma_mandant_table('zugriff');

create table einladung (
  mandant_id uuid not null references mandant,
  id uuid primary key,
  email text not null,
  rechte jsonb not null,
  token_hash bytea not null,
  eingeladen_von text not null,
  erstellt_am timestamptz not null,
  laeuft_ab_am timestamptz not null,
  zurueckgezogen_am timestamptz,
  angenommen_am timestamptz,
  zugriff_id uuid references zugriff
);
select decuma_mandant_table('einladung');

-- The Account that created an API-Schlüssel (a team member's keys end with the Zugriff).
alter table api_schluessel add column erstellt_von uuid;

-- The team member column of the Freigaberichtlinie, and conditions.
alter table freigaberichtlinie drop constraint freigaberichtlinie_actor_kind_check;
alter table freigaberichtlinie add constraint freigaberichtlinie_actor_kind_check
  check (actor_kind in ('api_schluessel', 'regel', 'agent', 'teammitglied'));
alter table freigaberichtlinie drop constraint freigaberichtlinie_bedingung_check;
-- `freigabe` (only in the class filing): this Actor may also give the Freigabe of a Meldung
-- (D-260). The shipped policy has no such row; widening is a change of data, not of code.
alter table freigaberichtlinie drop constraint freigaberichtlinie_entscheidung_check;
alter table freigaberichtlinie add constraint freigaberichtlinie_entscheidung_check
  check (entscheidung in ('allow', 'ask') or (entscheidung = 'freigabe' and freigabeklasse = 'filing'));

-- Secrets at rest, encrypted with the instance key (webhook signing secrets); left out of the
-- Mandant export.
create table geheimnis (
  mandant_id uuid not null references mandant,
  art text not null check (art in ('webhook')),
  ref_id uuid not null,
  wert bytea not null,
  primary key (mandant_id, art, ref_id)
);
select decuma_mandant_table('geheimnis');

-- ---------- Regeln ----------

create table regel (
  mandant_id uuid not null references mandant,
  id uuid primary key,
  name text not null,
  art text not null check (art in ('kontierungsregel', 'automatisierung', 'webhook_aktion')),
  ausloeser text not null,
  bedingung jsonb,
  aktion jsonb not null,
  aktiv boolean not null default false,
  pausiert_grund text check (pausiert_grund in ('von_hand', 'schleife')),
  erstellt_am timestamptz not null,
  geaendert_am timestamptz not null
);
select decuma_mandant_table('regel');

-- A Command of a Regel the Freigaberichtlinie did not allow alone: waits for a person.
create table bestaetigung (
  mandant_id uuid not null references mandant,
  id uuid primary key,
  regel_id uuid not null references regel,
  command text not null,
  payload jsonb not null,
  begruendung text not null unique,
  zustand text not null check (zustand in ('offen', 'angenommen', 'abgelehnt')),
  erstellt_am timestamptz not null,
  entschieden_am timestamptz,
  entschieden_von jsonb
);
select decuma_mandant_table('bestaetigung');

-- ---------- Outbound webhooks ----------

create table webhook (
  mandant_id uuid not null references mandant,
  id uuid primary key,
  url text not null,
  ereignisse text[] not null,
  beschreibung text,
  aktiv boolean not null default true,
  pausiert_grund text check (pausiert_grund in ('von_hand', 'fehler')),
  fehlschlaege_in_folge int not null default 0,
  erstellt_am timestamptz not null,
  geloescht_am timestamptz
);
select decuma_mandant_table('webhook');

create table webhook_zustellung (
  mandant_id uuid not null references mandant,
  id uuid primary key,
  webhook_id uuid not null references webhook,
  event_id uuid not null,
  ereignis_typ text not null,
  erstellt_am timestamptz not null,
  status text not null check (status in ('offen', 'zugestellt', 'fehlgeschlagen')),
  http_code int,
  dauer_ms bigint,
  versuche int not null default 0,
  letzter_versuch_am timestamptz,
  fehler text,
  unique (webhook_id, event_id)
);
select decuma_mandant_table('webhook_zustellung');

-- ---------- Inbound webhook ----------

create table eingang_webhook (
  mandant_id uuid primary key references mandant,
  geheimnis_hash bytea not null,
  erstellt_am timestamptz not null,
  rotiert_am timestamptz
);
select decuma_mandant_table('eingang_webhook');

alter table einlieferung drop constraint einlieferung_kanal_check;
alter table einlieferung add constraint einlieferung_kanal_check
  check (kanal in ('app', 'api', 'datei_import', 'webhook', 'email'));

-- ---------- E-mail receiver ----------

create table email_adresse (
  mandant_id uuid primary key references mandant,
  adresse text not null unique,
  absender text[] not null default '{}',
  erstellt_am timestamptz not null
);
select decuma_mandant_table('email_adresse');

-- The receiver must find the Mandant of an address before any setting is known: local part and
-- Mandant id, nothing else (like login_email for Accounts).
create table empfangsadresse (
  adresse text primary key,
  mandant uuid not null
);
grant select, insert, update, delete on empfangsadresse to decuma_app;
grant select, delete on empfangsadresse to decuma_deletion;

create table email_nachricht (
  mandant_id uuid not null references mandant,
  id uuid primary key,
  message_id text not null,
  von text not null,
  betreff text,
  empfangen_am timestamptz not null,
  ergebnis text not null check (ergebnis in ('angenommen', 'abgelehnt')),
  grund text check (grund in ('absender_nicht_erlaubt', 'ohne_anhang', 'zu_gross')),
  datei bytea,
  einlieferung_id uuid references einlieferung,
  beleg_ids uuid[] not null default '{}',
  rueckfrage_id uuid,
  -- SPF or DKIM aligned by DMARC, as a trusted relay reports it (DECUMA_EMAIL_AUTHSERV_ID).
  absender_geprueft boolean not null default false
);
create unique index on email_nachricht (mandant_id, message_id) where ergebnis = 'angenommen';
select decuma_mandant_table('email_nachricht');

-- ---------- Notifications ----------

create table benachrichtigung (
  mandant_id uuid not null references mandant,
  id uuid primary key,
  empfaenger uuid not null,
  anlass text not null,
  schluessel text not null,
  text text not null,
  link text,
  erstellt_am timestamptz not null,
  gelesen_am timestamptz,
  email_gesendet boolean not null default false,
  push_gesendet boolean not null default false,
  unique (mandant_id, empfaenger, anlass, schluessel)
);
select decuma_mandant_table('benachrichtigung');

create table benachrichtigung_einstellung (
  account_id uuid primary key,
  aus jsonb not null default '[]',
  frist_vorlauf_tage int not null default 7 check (frist_vorlauf_tage between 0 and 60)
);
select decuma_account_table('benachrichtigung_einstellung');

create table push_abo (
  account_id uuid not null,
  id uuid primary key,
  endpoint text not null,
  p256dh text not null,
  auth text not null,
  erstellt_am timestamptz not null
);
select decuma_account_table('push_abo');

-- Every Mandant's id, for the jobs of the installation (Fristen reminders). Kept by triggers.
create table mandant_verzeichnis (id uuid primary key);
grant select on mandant_verzeichnis to decuma_app;
grant select, delete on mandant_verzeichnis to decuma_deletion;
-- The owner reads every Mandant once, without the forced policy.
alter table mandant no force row level security;
insert into mandant_verzeichnis select mandant_id from mandant;
alter table mandant force row level security;

create function decuma_mandant_verzeichnis() returns trigger
language plpgsql security definer set search_path = pg_catalog, public as $$
begin
  if tg_op = 'INSERT' then
    insert into mandant_verzeichnis values (new.mandant_id) on conflict do nothing;
    return new;
  end if;
  delete from mandant_verzeichnis where id = old.mandant_id;
  delete from empfangsadresse where mandant = old.mandant_id;
  return old;
end $$;
create trigger mandant_verzeichnis after insert or delete on mandant
  for each row execute function decuma_mandant_verzeichnis();
