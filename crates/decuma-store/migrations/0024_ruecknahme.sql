-- Work 1b (#137, ADR 0041): the Rücknahme of a Regel. No table of its own: a Rücknahme is the log
-- entry of regel.zuruecknehmen with its result (Stornos, skip list); its Stornos are the single
-- Storno of Books 1, each with an entry of its own.

-- The row "Sammelkorrektur" of the Freigaberichtlinie.
alter table freigaberichtlinie drop constraint freigaberichtlinie_freigabeklasse_check;
alter table freigaberichtlinie add constraint freigaberichtlinie_freigabeklasse_check
  check (freigabeklasse in ('ledger_write', 'filing', 'money', 'external_communication', 'sammelkorrektur'));

-- A pending confirmation of a Rücknahme carries the preview it was asked with; an open
-- confirmation of a Regel is withdrawn by its Rücknahme.
alter table bestaetigung add column vorschau jsonb;
alter table bestaetigung drop constraint bestaetigung_zustand_check;
alter table bestaetigung add constraint bestaetigung_zustand_check
  check (zustand in ('offen', 'angenommen', 'abgelehnt', 'zurueckgezogen'));

-- The rule data that says in which period the Storno of a wrongly posted Buchung takes effect;
-- until a version is loaded, Buchungen of a transmitted period are never part of a Rücknahme.
alter table regelwerk_version drop constraint regelwerk_version_art_check;
alter table regelwerk_version add constraint regelwerk_version_art_check
  check (art in ('kontenrahmen', 'steuerschluessel', 'kategorie', 'formulardefinition', 'frist', 'grenze', 'zins',
                 'e_rechnung', 'ustid', 'gliederung', 'bwa', 'einkommensteuer', 'lohn', 'kurs', 'storno'));
