-- Year-end 2 (#132), two additions. First: how a Geschäftspartner stands to the Mandant
-- (Gesellschafter, Geschäftsführer, nahestehende Person). A Buchung linked to such a partner is a trigger of the flag of a verdeckte
-- Gewinnausschüttung in the Körperschaftsteuererklärung; it computes no amount.
alter table geschaeftspartner add column beziehung text
  check (beziehung in ('gesellschafter', 'geschaeftsfuehrer', 'nahestehende_person'));

-- Master data: an adviser prepares the yearly returns from a day on (§ 149 Abs. 3 AO), which moves
-- their Abgabefrist.
alter table stammdaten_verlauf drop constraint stammdaten_verlauf_feld_check;
alter table stammdaten_verlauf add constraint stammdaten_verlauf_feld_check
  check (feld in ('besteuerungsart', 'voranmeldungszeitraum', 'kleinunternehmer', 'wirtschaftsjahr_beginn_monat',
    'dauerfristverlaengerung', 'finanzamt_land', 'kleinunternehmer_verzicht', 'kleinunternehmer_wechsel', 'taetigkeit_beginn',
    'steuer_vorjahr', 'gewinnermittlung', 'aufwandskonto_14c', 'gesamtumsatz_vorjahr', 'berater_fuer_erklaerungen'));
