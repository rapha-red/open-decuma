-- An incoming invoice booked without Vorsteuer while the person waits for the corrected invoice
-- (kb buchfuehrung/belegfunktion-und-aufbewahrung.md, "Warten auf eine berichtigte
-- Eingangsrechnung"): the missing details, and once the correction arrived its day, whether it
-- worked back and the new Buchung with the Vorsteuer.
create table berichtigung_erwartet (
  mandant_id uuid not null references mandant,
  beleg_id uuid primary key references beleg,
  buchung_id uuid not null references buchung,
  fehlend text not null,
  actor jsonb not null,
  erfasst_am timestamptz not null,
  zugang date,
  berichtigung_beleg_id uuid references beleg,
  rueckwirkend boolean,
  neue_buchung_id uuid references buchung,
  check ((zugang is null) = (neue_buchung_id is null))
);
select decuma_mandant_table('berichtigung_erwartet');
