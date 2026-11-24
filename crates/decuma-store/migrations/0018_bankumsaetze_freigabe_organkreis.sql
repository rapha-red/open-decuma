-- #141: the incoming Bankumsätze a Freigabe under Istversteuerung was given without, each with the
-- person's reason ([{umsatz_id, grund}]).
alter table meldung_freigabe add column ohne_bankumsaetze jsonb not null default '[]';

-- #141: the Organkreis is a Stammdatum with dates. "ja" holds from `ab` to `bis` (both inclusive;
-- `bis` null: open-ended). Answers given before carry no date: they hold from the beginning.
alter table organkreis_antwort add column ab date, add column bis date;
alter table organkreis_antwort add constraint organkreis_antwort_daten
  check ((antwort = 'ja' or (ab is null and bis is null)) and (ab is null or bis is null or bis >= ab));
