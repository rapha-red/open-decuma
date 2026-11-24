-- The Gesamtumsatz of the previous year as master data per year: the transition of § 27 Abs. 38
-- Nr. 2 UStG for e-invoices and the Kleinunternehmer check of the previous year (owner decision
-- 2026-11-24).
alter table stammdaten_verlauf drop constraint stammdaten_verlauf_feld_check;
alter table stammdaten_verlauf add constraint stammdaten_verlauf_feld_check
  check (feld in ('besteuerungsart', 'voranmeldungszeitraum', 'kleinunternehmer', 'wirtschaftsjahr_beginn_monat',
    'dauerfristverlaengerung', 'finanzamt_land', 'kleinunternehmer_verzicht', 'kleinunternehmer_wechsel', 'taetigkeit_beginn',
    'steuer_vorjahr', 'gewinnermittlung', 'aufwandskonto_14c', 'gesamtumsatz_vorjahr'));
