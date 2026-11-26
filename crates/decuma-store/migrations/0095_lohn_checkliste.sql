-- Lohn (kb lohn/meldungen-zur-sozialversicherung.md, "Anwendung"): the guided steps before the first
-- report (Unfallversicherung, Betriebsnummer, SV-Meldeportal, Statusfeststellung, direct debit
-- mandate). Insert-only: the newest row of a Betrieb and step holds its state.
create table lohn_checkliste (
  mandant_id uuid not null references mandant,
  id uuid primary key,
  betrieb_id uuid not null references betrieb,
  schritt text not null,
  erledigt boolean not null,
  wert text,
  actor jsonb not null,
  angelegt_am timestamptz not null
);
select decuma_mandant_table('lohn_checkliste');
select decuma_insert_only('lohn_checkliste');
