-- Books 6: the unentgeltliche Wertabgabe of an object wholly assigned to the business and used
-- privately (§ 3 Abs. 9a Nr. 1, § 10 Abs. 4 Satz 1 Nr. 2 UStG; kb umsatzsteuer/gemischte-nutzung-
-- und-unentgeltliche-wertabgabe.md): the distribution recorded with the capture of the purchase,
-- one Buchung per month of use.
create table wertabgabe (
  mandant_id uuid not null references mandant,
  id uuid not null,
  betrieb_id uuid not null,
  buchung_id uuid not null,
  bezeichnung text not null,
  netto numeric not null check (netto > 0),
  privat numeric not null check (privat > 0 and privat <= 100),
  satz numeric not null,
  monate int not null check (monate > 0),
  erster_monat date not null,
  gegenkonto text not null,
  gesellschafter_id uuid,
  erfasst_am timestamptz not null,
  primary key (mandant_id, id)
);
select decuma_mandant_table('wertabgabe');
select decuma_insert_only('wertabgabe');

create table wertabgabe_monat (
  mandant_id uuid not null references mandant,
  wertabgabe_id uuid not null,
  monat date not null,
  buchung_id uuid not null,
  primary key (mandant_id, wertabgabe_id, monat),
  foreign key (mandant_id, wertabgabe_id) references wertabgabe (mandant_id, id)
);
select decuma_mandant_table('wertabgabe_monat');
select decuma_insert_only('wertabgabe_monat');
