-- The yearly returns the Finanzamt asked for (§ 149 Abs. 1 Satz 2 AO, § 25 Abs. 1 Nr. 7 GewStDV),
-- valid from 1 January of the year (kb fristen/jahreserklaerungen-nach-rechtsform.md).
alter table stammdaten_verlauf drop constraint stammdaten_verlauf_feld_check;
alter table stammdaten_verlauf add constraint stammdaten_verlauf_feld_check
  check (feld in ('besteuerungsart', 'voranmeldungszeitraum', 'kleinunternehmer', 'wirtschaftsjahr_beginn_monat',
    'dauerfristverlaengerung', 'finanzamt_land', 'kleinunternehmer_verzicht', 'kleinunternehmer_wechsel', 'taetigkeit_beginn',
    'steuer_vorjahr', 'gewinnermittlung', 'aufwandskonto_14c', 'gesamtumsatz_vorjahr', 'berater_fuer_erklaerungen',
    'gwg_als_abgang', 'bundesfinanzamtsnummer', 'steuerbeguenstigt', 'unternehmer',
    'wirtschaftlicher_geschaeftsbetrieb_receipts', 'gewerbeertrag', 'fehlbetrag_festgestellt', 'requested_returns'));
