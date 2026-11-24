-- Privat 1 (issue #130, ADR 0037): the Einkommensteuererklärung of a household. The Privatsphäre
-- has no Journal; its facts are typed records changed only by Commands (old and new value in the
-- Command-Log). The Freigabe and the Übermittlung reuse the tables of Filing 1 (meldung
-- `est-<jahr>`, `est-<jahr>-a`, `est-<jahr>-b`).

alter table regelwerk_version drop constraint regelwerk_version_art_check;
alter table regelwerk_version add constraint regelwerk_version_art_check
  check (art in ('kontenrahmen', 'steuerschluessel', 'kategorie', 'formulardefinition', 'frist', 'grenze', 'zins',
                 'e_rechnung', 'ustid', 'gliederung', 'bwa', 'einkommensteuer'));

-- One Erklärung per Mandant and Veranlagungsjahr with the household's choices.
create table est_erklaerung (
  mandant_id uuid not null references mandant,
  jahr int not null,
  veranlagungsart text check (veranlagungsart in ('einzelveranlagung', 'zusammenveranlagung', 'einzelveranlagung_ehegatten')),
  haelftig boolean not null default false,
  -- The Person the household names as Person A of the form, correcting the rule of the form.
  person_a uuid,
  -- Under Einzelveranlagung of spouses: Person A's share of the § 35a ceilings both notified.
  aufteilung_35a_a numeric check (aufteilung_35a_a between 0 and 1),
  -- Cases outside the scope answered with yes (keys of the engine's list).
  ausserhalb text[] not null default '{}',
  -- Sections of the interview marked done.
  erledigt text[] not null default '{}',
  -- Codes of rule Hinweise set aside.
  beiseite text[] not null default '{}',
  angelegt_am timestamptz not null,
  primary key (mandant_id, jahr)
);
select decuma_mandant_table('est_erklaerung');

-- Master records that live across years: the tax data of a Person, the marriage, Kinder,
-- Mietobjekte, Renten, the Einkunftsart of a Betrieb. `bezug` is the Person or Betrieb a record
-- belongs to where it has one. `werte` is checked by the Rust type of its kind.
create table est_stamm (
  mandant_id uuid not null references mandant,
  id uuid primary key,
  art text not null check (art in ('person', 'ehe', 'kind', 'mietobjekt', 'rente', 'betrieb')),
  bezug uuid,
  werte jsonb not null,
  geaendert_am timestamptz not null
);
create index on est_stamm (mandant_id, art);
select decuma_mandant_table('est_stamm');

-- The Angaben of one Veranlagungsjahr: one row per stated fact (a Lohnsteuerbescheinigung, a
-- cost, the year of a Mietobjekt, the profit of a Betrieb without books).
create table est_angabe (
  mandant_id uuid not null references mandant,
  id uuid primary key,
  jahr int not null,
  art text not null,
  -- The Person, the master record or the Betrieb the Angabe belongs to.
  bezug uuid,
  werte jsonb not null,
  herkunft text not null check (herkunft in ('getippt', 'beleg', 'hinweis', 'api', 'betrieb')),
  beleg_ids uuid[] not null default '{}',
  geaendert_am timestamptz not null,
  foreign key (mandant_id, jahr) references est_erklaerung (mandant_id, jahr)
);
create index on est_angabe (mandant_id, jahr);
select decuma_mandant_table('est_angabe');

-- Hinweise delivered by a provider (port HinweisQuelle) or through the API; rule Hinweise are
-- computed on every read. A proposal is an Angabe the Command "Übernehmen" writes.
create table est_hinweis (
  mandant_id uuid not null references mandant,
  id uuid primary key,
  jahr int not null,
  quelle text not null check (quelle in ('port', 'api')),
  titel text not null,
  norm text not null,
  vorschlag jsonb not null,
  zustand text not null check (zustand in ('offen', 'uebernommen', 'beiseite')),
  erstellt_am timestamptz not null,
  foreign key (mandant_id, jahr) references est_erklaerung (mandant_id, jahr)
);
select decuma_mandant_table('est_hinweis');
