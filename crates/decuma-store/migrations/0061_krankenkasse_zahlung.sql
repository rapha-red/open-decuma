-- Lohn (kb lohn/sozialversicherung-beitraege.md, "Zahlung an die Einzugsstelle"): how the
-- contributions reach a Krankenkasse, as master data of its state. `iban`: the account the Kasse
-- publishes for contributions, entered by the person (never estimated); `lastschriftmandat`: the
-- Kasse collects by SEPA mandate, so nothing is transferred; `knappschaft`: the Einzugsstelle is
-- the Deutsche Rentenversicherung Knappschaft-Bahn-See, paid to the published account of the
-- Minijob-Zentrale (rule data). Insert-only like the table: a change is a new state.
alter table krankenkasse add column iban text;
alter table krankenkasse add column lastschriftmandat boolean not null default false;
alter table krankenkasse add column knappschaft boolean not null default false;
