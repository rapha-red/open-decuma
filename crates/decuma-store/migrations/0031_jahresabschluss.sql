-- Year-end 1 (#131, ADR 0042): Anlagenverzeichnis, records of the closing (answers, posted
-- Abschlussbuchungen, loans), the stored Jahresabschluss with Feststellung and Offenlegung, the
-- year lock and its Berichtigung. Every table is insert-only: a change is a new row.

-- The rule data of the year-end (art abschluss).
alter table regelwerk_version drop constraint regelwerk_version_art_check;
alter table regelwerk_version add constraint regelwerk_version_art_check
  check (art in ('kontenrahmen', 'steuerschluessel', 'kategorie', 'formulardefinition', 'frist', 'grenze', 'zins',
                 'e_rechnung', 'ustid', 'gliederung', 'bwa', 'einkommensteuer', 'lohn', 'kurs', 'storno', 'abschluss'));

-- An Anlage, created from the Buchung of its purchase only.
create table anlage (
  mandant_id uuid not null references mandant,
  id uuid not null,
  betrieb_id uuid not null,
  buchung_id uuid not null,
  konto text not null,
  bezeichnung text not null check (bezeichnung <> ''),
  behandlung text not null check (behandlung in ('anlage', 'gwg', 'sammelposten')),
  anschaffungskosten numeric not null check (anschaffungskosten > 0),
  lieferung date not null,
  kategorie text,
  jahre int check (jahre > 0),
  herkunft text check (herkunft in ('tabelle', 'bmf_computer', 'eigene_schaetzung')),
  begruendung text,
  voll_im_ersten_jahr boolean not null default false,
  angelegt_am timestamptz not null,
  primary key (mandant_id, id),
  unique (mandant_id, buchung_id)
);
select decuma_mandant_table('anlage');
select decuma_insert_only('anlage');

-- A later change of an Anlage: a new useful life, or the Abgang with its day and proceeds.
create table anlage_aenderung (
  mandant_id uuid not null references mandant,
  id uuid not null,
  anlage_id uuid not null,
  art text not null check (art in ('nutzungsdauer', 'abgang')),
  jahre int,
  herkunft text,
  begruendung text,
  abgang date,
  erloes numeric,
  afa_bestaetigt numeric,
  zeitanteil text check (zeitanteil in ('monate_mit_abgangsmonat', 'monate_ohne_abgangsmonat', 'tage')),
  erfasst_am timestamptz not null,
  -- The order of the changes of one Anlage: two at the same instant keep the order they came in.
  nr int not null,
  primary key (mandant_id, id),
  unique (mandant_id, anlage_id, nr),
  foreign key (mandant_id, anlage_id) references anlage (mandant_id, id)
);
select decuma_mandant_table('anlage_aenderung');
select decuma_insert_only('anlage_aenderung');

-- The choice of a Wirtschaftsjahr between Sofortabzug and Sammelposten (§ 6 Abs. 2a Satz 5 EStG).
create table gwg_wahl (
  mandant_id uuid not null references mandant,
  betrieb_id uuid not null,
  jahr int not null,
  wahl text not null check (wahl in ('sofortabzug', 'sammelposten')),
  erfasst_am timestamptz not null,
  primary key (mandant_id, betrieb_id, jahr)
);
select decuma_mandant_table('gwg_wahl');
select decuma_insert_only('gwg_wahl');

-- A loan with its terms, for the accrued interest.
create table darlehen (
  mandant_id uuid not null references mandant,
  id uuid not null,
  betrieb_id uuid not null,
  konto text not null,
  bezeichnung text not null,
  betrag numeric not null check (betrag > 0),
  zins_prozent numeric not null check (zins_prozent >= 0),
  beginn date not null,
  ende date not null,
  gesellschafter boolean not null,
  angelegt_am timestamptz not null,
  primary key (mandant_id, id)
);
select decuma_mandant_table('darlehen');
select decuma_insert_only('darlehen');

-- The person's input to the closing of a year: an amount, a period, a decision or a decline.
-- The newest row per (jahr, schluessel) counts.
create table abschluss_angabe (
  mandant_id uuid not null references mandant,
  id uuid not null,
  betrieb_id uuid not null,
  jahr int not null,
  schluessel text not null,
  wert jsonb not null,
  actor jsonb not null,
  erfasst_am timestamptz not null,
  primary key (mandant_id, id)
);
select decuma_mandant_table('abschluss_angabe');
select decuma_insert_only('abschluss_angabe');

-- A posted Abschlussbuchung with the amount it was posted at; `ersetzt` names the one an
-- Anpassung reversed.
create table abschlussbuchung (
  mandant_id uuid not null references mandant,
  id uuid not null,
  betrieb_id uuid not null,
  jahr int not null,
  schluessel text not null,
  buchung_id uuid not null,
  zeilen jsonb not null,
  ersetzt uuid,
  erstellt_am timestamptz not null,
  primary key (mandant_id, id)
);
select decuma_mandant_table('abschlussbuchung');
select decuma_insert_only('abschlussbuchung');

-- The stored Jahresabschluss: values, hash of their canonical serialisation, the state of the
-- books (last number of the Journal), the rule data versions.
create table jahresabschluss (
  mandant_id uuid not null references mandant,
  id uuid not null,
  betrieb_id uuid not null,
  jahr int not null,
  version int not null,
  werte jsonb not null,
  hash text not null,
  letzte_nummer bigint not null,
  regelwerk jsonb not null,
  actor jsonb not null,
  aufgestellt_am timestamptz not null,
  primary key (mandant_id, id),
  unique (mandant_id, betrieb_id, jahr, version)
);
select decuma_mandant_table('jahresabschluss');
select decuma_insert_only('jahresabschluss');

create table feststellung (
  mandant_id uuid not null references mandant,
  id uuid not null,
  jahresabschluss_id uuid not null,
  beschluss_am date not null,
  ausschuettung numeric not null,
  einstellung_gewinnruecklagen numeric not null,
  vortrag numeric not null,
  beleg_id uuid,
  actor jsonb not null,
  erfasst_am timestamptz not null,
  primary key (mandant_id, id),
  foreign key (mandant_id, jahresabschluss_id) references jahresabschluss (mandant_id, id)
);
select decuma_mandant_table('feststellung');
select decuma_insert_only('feststellung');

create table offenlegung (
  mandant_id uuid not null references mandant,
  id uuid not null,
  jahresabschluss_id uuid not null,
  weg text not null check (weg in ('hinterlegung', 'veroeffentlichung')),
  am date not null,
  beleg_id uuid,
  actor jsonb not null,
  erfasst_am timestamptz not null,
  primary key (mandant_id, id),
  foreign key (mandant_id, jahresabschluss_id) references jahresabschluss (mandant_id, id)
);
select decuma_mandant_table('offenlegung');
select decuma_insert_only('offenlegung');

-- A Berichtigung of a locked year, begun with its reason; closed by the next jahressperre row.
create table berichtigung (
  mandant_id uuid not null references mandant,
  id uuid not null,
  betrieb_id uuid not null,
  jahr int not null,
  grund text not null check (grund <> ''),
  actor jsonb not null,
  begonnen_am timestamptz not null,
  primary key (mandant_id, id)
);
select decuma_mandant_table('berichtigung');
select decuma_insert_only('berichtigung');

-- The year lock: who, when, the state of the books, the Jahresabschluss, the Meldungen resting on
-- it; after a Berichtigung the closing row names it.
create table jahressperre (
  mandant_id uuid not null references mandant,
  id uuid not null,
  betrieb_id uuid not null,
  jahr int not null,
  letzte_nummer bigint not null,
  jahresabschluss_id uuid,
  jahresabschluss_hash text,
  meldungen jsonb not null,
  saldenvortrag_buchung uuid,
  berichtigung_id uuid,
  actor jsonb not null,
  gesperrt_am timestamptz not null,
  primary key (mandant_id, id)
);
select decuma_mandant_table('jahressperre');
select decuma_insert_only('jahressperre');

-- A Buchung dated in a year under Berichtigung carries the reference to it.
alter table buchung add column berichtigung_id uuid;
