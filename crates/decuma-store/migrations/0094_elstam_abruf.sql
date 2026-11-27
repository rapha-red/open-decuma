-- Lohn (kb lohn/lohnsteuer-anmeldung-und-bescheinigungen.md, "ELStAM"): each retrieval of the
-- Lohnsteuerabzugsmerkmale of a person by hand in the official portal, with the day and the source
-- (§ 39e Abs. 5 EStG: asked for and retrieved monthly). Insert-only: the history keeps every state.
create table elstam_abruf (
  mandant_id uuid not null references mandant,
  id uuid primary key,
  arbeitnehmer_id uuid not null references arbeitnehmer,
  abgerufen_am date not null,
  quelle text not null,
  gueltig_ab date not null,
  merkmale jsonb not null,
  geaendert boolean not null,
  actor jsonb not null,
  angelegt_am timestamptz not null
);
select decuma_mandant_table('elstam_abruf');
select decuma_insert_only('elstam_abruf');
create index elstam_abruf_person on elstam_abruf (arbeitnehmer_id, abgerufen_am);
