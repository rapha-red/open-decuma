-- #141: the incoming Bankumsätze a Freigabe under Istversteuerung was given without, each with the
-- person's reason ([{umsatz_id, grund}]).
alter table meldung_freigabe add column ohne_bankumsaetze jsonb not null default '[]';
