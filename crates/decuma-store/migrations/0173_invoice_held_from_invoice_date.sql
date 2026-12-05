-- The Mandant's standing declaration "Rechnungen liegen mir in der Regel am Rechnungsdatum vor"
-- (kb buchfuehrung/belegfunktion-und-aufbewahrung.md, "Tag des Rechnungsbesitzes beim
-- Nacherfassen", Nummer 7): on by default; the one-time notice on the Eingang once seen. A day of
-- receipt the setting gave is marked as such (`by_setting`); a later answer adds a row.
alter table eingang_einstellung
  add column invoice_held_from_invoice_date boolean not null default true,
  add column invoice_held_notice_seen_at timestamptz;
alter table rechnungsbesitz add column by_setting boolean not null default false;
