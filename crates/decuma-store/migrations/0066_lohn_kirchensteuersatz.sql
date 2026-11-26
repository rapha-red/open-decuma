-- Lohn (kb lohn/werte-2027.md, "Kirchensteuer 2027"): the Kirchensteuer rate a person confirmed
-- (or entered) for a year and the Land of the Betriebsstätte while the rate of that year is only
-- a proposal in the rule data. Insert-only: the newest row of a Betrieb, year and Land holds.
create table lohn_kirchensteuersatz (
  mandant_id uuid not null references mandant,
  id uuid primary key,
  betrieb_id uuid not null references betrieb,
  jahr integer not null,
  land text not null,
  satz numeric(5, 2) not null,
  vorschlag numeric(5, 2),
  actor jsonb not null,
  angelegt_am timestamptz not null
);
select decuma_mandant_table('lohn_kirchensteuersatz');
select decuma_insert_only('lohn_kirchensteuersatz');
