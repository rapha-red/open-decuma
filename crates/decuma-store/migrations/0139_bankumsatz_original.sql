-- The original amount, currency and rate a statement names beside a euro line (fix47, a card payment
-- abroad): read from a CSV column, evidence for the Abgleich, no booking basis.
alter table bankumsatz add column original jsonb;
