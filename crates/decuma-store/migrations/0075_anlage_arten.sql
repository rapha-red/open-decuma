-- Books 6: the kind of an Anlage, buildings, Anlagen im Bau and nachträgliche Anschaffungskosten
-- (kb jahresabschluss/anlagenverzeichnis-und-afa.md).

-- The kind (rule data abschluss anlagearten), a building's yearly rate (§ 7 Abs. 4 EStG) and the
-- person's answer how the year of acquisition is counted.
alter table anlage add column art text,
  add column satz numeric check (satz > 0),
  add column erstes_jahr text check (erstes_jahr in ('volle_monate_mit_anschaffungsmonat'));
-- Grund und Boden and Gebäude of one purchase are two entries of one Buchung.
alter table anlage drop constraint anlage_mandant_id_buchung_id_key;
alter table anlage add unique (mandant_id, buchung_id, konto);

-- The completion of an Anlage im Bau: the Umbuchung to the Konto of its kind, from the day of completion.
alter table anlage_aenderung drop constraint anlage_aenderung_art_check;
alter table anlage_aenderung add check (art in ('nutzungsdauer', 'abgang', 'fertigstellung')),
  add column fertig_am date,
  add column konto text,
  add column art_neu text,
  add column buchung_id uuid;

-- Nachträgliche Anschaffungskosten of an Anlage (a part not usable on its own, § 6 Abs. 2 Satz 2
-- EStG): booked on its Konto, written off from their year over the remaining useful life the
-- person confirmed (R 7.4 Abs. 9 EStR).
create table anlage_nachtrag (
  mandant_id uuid not null references mandant,
  id uuid not null,
  anlage_id uuid not null,
  buchung_id uuid not null,
  datum date not null,
  betrag numeric not null check (betrag > 0),
  restnutzungsdauer int not null check (restnutzungsdauer > 0),
  erfasst_am timestamptz not null,
  primary key (mandant_id, id),
  unique (mandant_id, buchung_id),
  foreign key (mandant_id, anlage_id) references anlage (mandant_id, id)
);
select decuma_mandant_table('anlage_nachtrag');
select decuma_insert_only('anlage_nachtrag');
