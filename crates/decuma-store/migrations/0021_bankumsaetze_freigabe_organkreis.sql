-- #141: the incoming Bankumsätze a Freigabe under Istversteuerung was given without, each with the
-- person's reason ([{umsatz_id, grund}]).
alter table meldung_freigabe add column ohne_bankumsaetze jsonb not null default '[]';

-- #141: the Organkreis is a Stammdatum with dates. "ja" holds from `ab` to `bis` (both inclusive;
-- `bis` null: open-ended). Answers given before carry no date: they hold from the beginning.
alter table organkreis_antwort add column ab date, add column bis date;
alter table organkreis_antwort add constraint organkreis_antwort_daten
  check ((antwort = 'ja' or (ab is null and bis is null)) and (ab is null or bis is null or bis >= ab));

-- § 14c UStG (kb umsatzsteuer/storno-und-14c.md, Entscheidungstabelle b1 and c, "Minderung der
-- Kennzahl 69"): the Folgefrage of a correction "Steuer zu hoch" (is the recipient an Unternehmer,
-- Abschnitt 14c.1 Abs. 1a UStAE); the Finanzamt's consents to a correction under § 14c Abs. 2 with
-- the period and amount it named (each also booked as a reduction); the expense Konto of tax shown
-- without right, asked once (stammdaten_verlauf).
alter table rechnung add column empfaenger_unternehmer boolean;
create table steuerausweis_berichtigung (
  mandant_id uuid not null references mandant,
  id uuid primary key,
  rechnung_id uuid not null references rechnung,
  absatz int not null check (absatz = 2),
  tag date not null,
  betrag numeric(15, 2) not null check (betrag > 0),
  mitgeteilt_am date not null,
  actor jsonb not null,
  erfasst_am timestamptz not null
);
select decuma_mandant_table('steuerausweis_berichtigung');
select decuma_insert_only('steuerausweis_berichtigung');
alter table rechnung drop constraint rechnung_grund_check;
alter table rechnung add constraint rechnung_grund_check check (grund in ('entgelt_geaendert', 'steuer_zu_hoch', 'steuer_zu_niedrig',
  'unberechtigter_steuerausweis', 'angaben_falsch', 'neu_ausstellen'));
alter table stammdaten_verlauf drop constraint stammdaten_verlauf_feld_check;
alter table stammdaten_verlauf add constraint stammdaten_verlauf_feld_check
  check (feld in ('besteuerungsart', 'voranmeldungszeitraum', 'kleinunternehmer', 'wirtschaftsjahr_beginn_monat',
    'dauerfristverlaengerung', 'finanzamt_land', 'kleinunternehmer_verzicht', 'kleinunternehmer_wechsel', 'taetigkeit_beginn',
    'steuer_vorjahr', 'gewinnermittlung', 'aufwandskonto_14c'));
