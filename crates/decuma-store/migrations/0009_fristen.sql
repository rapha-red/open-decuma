-- Filing 1, Fristen (ADR 0026): two more master data with a valid-from date, the
-- Dauerfristverlängerung and the Land of the Finanzamt. Fristen themselves are computed on read.
alter table stammdaten_verlauf drop constraint stammdaten_verlauf_feld_check;
alter table stammdaten_verlauf add constraint stammdaten_verlauf_feld_check
  check (feld in ('besteuerungsart', 'voranmeldungszeitraum', 'kleinunternehmer', 'wirtschaftsjahr_beginn_monat',
                  'dauerfristverlaengerung', 'finanzamt_land'));
