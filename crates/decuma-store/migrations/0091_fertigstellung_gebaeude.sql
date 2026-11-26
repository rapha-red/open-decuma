-- Books 7: an Anlage im Bau completed into a building (kb jahresabschluss/anlagenverzeichnis-und-afa.md,
-- "Anlagen im Bau und geleistete Anzahlungen"): the building's yearly rate (§ 7 Abs. 4 EStG) from the
-- day of completion and the person's answer how its first year is counted.
alter table anlage_aenderung add column satz numeric check (satz > 0),
  add column erstes_jahr text check (erstes_jahr in ('volle_monate_mit_anschaffungsmonat'));
