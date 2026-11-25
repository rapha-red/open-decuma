-- Lohn (#133 blocks 6 and 8): a payment of an item of a payroll month recorded by hand, with the
-- Buchung it posted (it ends with the Storno of that Buchung), and the record that a person sent a
-- prepared report in the SV-Meldeportal (taken back by setting zurueckgenommen_am).
create table lohn_zahlung (
  mandant_id uuid not null references mandant,
  id uuid primary key,
  betrieb_id uuid not null references betrieb,
  monat date not null,
  schluessel text not null,
  datum date not null,
  betrag numeric(15, 2) not null,
  buchung_id uuid not null references buchung,
  angelegt_am timestamptz not null
);
select decuma_mandant_table('lohn_zahlung');
select decuma_insert_only('lohn_zahlung');

create table sv_meldung_vermerk (
  mandant_id uuid not null references mandant,
  id uuid primary key,
  betrieb_id uuid not null references betrieb,
  schluessel text not null,
  am date not null,
  angelegt_am timestamptz not null,
  zurueckgenommen_am timestamptz
);
select decuma_mandant_table('sv_meldung_vermerk');
