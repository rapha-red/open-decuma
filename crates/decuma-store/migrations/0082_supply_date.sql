-- The day of the supply of a Beleg that names none (kb buchfuehrung/belegfunktion-und-aufbewahrung.md,
-- "Tag der Leistung, wenn der Beleg keinen nennt"): confirmed by a person, the Belegdatum as the
-- proposal or another day, in the same confirmation as the day of receipt or on its own.
alter table rechnungsbesitz alter column erhalten_am drop not null;
alter table rechnungsbesitz add column supply_date date;
alter table rechnungsbesitz add constraint rechnungsbesitz_ein_tag check (erhalten_am is not null or supply_date is not null);
