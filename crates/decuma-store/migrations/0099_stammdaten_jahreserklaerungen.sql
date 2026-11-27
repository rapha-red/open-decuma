-- Facts the list of yearly returns depends on (kb fristen/jahreserklaerungen-nach-rechtsform.md,
-- "Folgen für die Software"): whether a Verein is steuerbegünstigt and Unternehmer, the receipts of
-- its wirtschaftliche Geschäftsbetriebe and the Gewerbeertrag of a year (valid from its 1 January),
-- and a Fehlbetrag festgestellt at the end of the year before.
alter table stammdaten_verlauf drop constraint stammdaten_verlauf_feld_check;
alter table stammdaten_verlauf add constraint stammdaten_verlauf_feld_check
  check (feld in ('besteuerungsart', 'voranmeldungszeitraum', 'kleinunternehmer', 'wirtschaftsjahr_beginn_monat',
    'dauerfristverlaengerung', 'finanzamt_land', 'kleinunternehmer_verzicht', 'kleinunternehmer_wechsel', 'taetigkeit_beginn',
    'steuer_vorjahr', 'gewinnermittlung', 'aufwandskonto_14c', 'gesamtumsatz_vorjahr', 'berater_fuer_erklaerungen',
    'gwg_als_abgang', 'bundesfinanzamtsnummer', 'steuerbeguenstigt', 'unternehmer',
    'wirtschaftlicher_geschaeftsbetrieb_receipts', 'gewerbeertrag', 'fehlbetrag_festgestellt'));
