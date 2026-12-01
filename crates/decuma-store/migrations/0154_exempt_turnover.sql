-- Whether the Mandant has steuerfreie Umsätze ohne Vorsteuerabzug (§ 15 Abs. 2 Satz 1 Nr. 1 UStG): it
-- decides whether a supply whose tax the Mandant owes is asked about at the turn of the year.
alter table stammdaten_verlauf drop constraint stammdaten_verlauf_feld_check;
alter table stammdaten_verlauf add constraint stammdaten_verlauf_feld_check
  check (feld in ('besteuerungsart', 'voranmeldungszeitraum', 'kleinunternehmer', 'wirtschaftsjahr_beginn_monat',
    'dauerfristverlaengerung', 'finanzamt_land', 'kleinunternehmer_verzicht', 'kleinunternehmer_wechsel', 'taetigkeit_beginn',
    'steuer_vorjahr', 'gewinnermittlung', 'aufwandskonto_14c', 'gesamtumsatz_vorjahr', 'berater_fuer_erklaerungen',
    'gwg_als_abgang', 'bundesfinanzamtsnummer', 'steuerbeguenstigt', 'unternehmer',
    'wirtschaftlicher_geschaeftsbetrieb_receipts', 'gewerbeertrag', 'fehlbetrag_festgestellt', 'requested_returns',
    'erwerbsschwelle', 'exempt_turnover'));
