-- The Belegabruf of the Einkommensteuer (#54): each Beleg the tax administration holds for a Person, as fetched with
-- her own ELSTER certificate (ElsterVaStDaten), with its values by Anlage and Zeile. A fetched value counts as an
-- Angabe of the Person only once she adopts it (§ 150 Abs. 7 Satz 2 AO); the adopted Angabe has the origin
-- 'elster' and is named in angabe_id. A later fetch of the same Beleg replaces its row.
create table est_abruf (
  mandant_id uuid not null references mandant,
  id uuid primary key,
  jahr int not null,
  person_id uuid not null,
  -- VaSt_LStB, VaSt_RBM, ... and the id the tax administration gives the Beleg.
  belegart text not null,
  beleg text not null,
  schemaversion text not null,
  -- The issuer as the Beleg names it (ArbGName), shown to tell two Belege apart.
  aussteller text,
  -- [{ kennung, nummer, anlage, zeile, angabe, wert }] after the rule data einkommensteuer vast_lstb.
  werte jsonb not null,
  abgerufen_am timestamptz not null,
  angabe_id uuid,
  actor jsonb not null,
  unique (mandant_id, jahr, person_id, beleg),
  foreign key (mandant_id, jahr) references est_erklaerung (mandant_id, jahr)
);
select decuma_mandant_table('est_abruf');

alter table est_angabe drop constraint est_angabe_herkunft_check;
alter table est_angabe add constraint est_angabe_herkunft_check
  check (herkunft in ('getippt', 'beleg', 'hinweis', 'api', 'betrieb', 'elster'));
