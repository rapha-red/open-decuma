-- #141: the incoming Bankumsätze a Freigabe under Istversteuerung was given without, each with the
-- person's reason ([{umsatz_id, grund}]).
alter table meldung_freigabe add column ohne_bankumsaetze jsonb not null default '[]';

-- #141: the Organkreis is a Stammdatum with dates. "ja" holds from `ab` to `bis` (both inclusive;
-- `bis` null: open-ended). Answers given before carry no date: they hold from the beginning.
alter table organkreis_antwort add column ab date, add column bis date;
alter table organkreis_antwort add constraint organkreis_antwort_daten
  check ((antwort = 'ja' or (ab is null and bis is null)) and (ab is null or bis is null or bis >= ab));

-- § 14c UStG (kb umsatzsteuer/storno-und-14c.md, Entscheidungstabelle b1 and c): the Folgefrage
-- of a correction "Steuer zu hoch" (is the recipient an Unternehmer, Abschnitt 14c.1 Abs. 1a UStAE)
-- and the reductions of Kennzahl 69 that are due in a period (the corrected invoice received, or the
-- Finanzamt's consent with its period and amount). How a reduction is entered no source settles:
-- the period is gated, nothing is booked for it.
alter table rechnung add column empfaenger_unternehmer boolean;
create table steuerausweis_berichtigung (
  mandant_id uuid not null references mandant,
  id uuid primary key,
  rechnung_id uuid not null references rechnung,
  absatz int not null check (absatz in (1, 2)),
  tag date not null,
  betrag numeric(15, 2) not null check (betrag > 0),
  mitgeteilt_am date,
  actor jsonb not null,
  erfasst_am timestamptz not null
);
select decuma_mandant_table('steuerausweis_berichtigung');
select decuma_insert_only('steuerausweis_berichtigung');
alter table rechnung drop constraint rechnung_grund_check;
alter table rechnung add constraint rechnung_grund_check check (grund in ('entgelt_geaendert', 'steuer_zu_hoch', 'steuer_zu_niedrig',
  'unberechtigter_steuerausweis', 'angaben_falsch', 'neu_ausstellen'));
