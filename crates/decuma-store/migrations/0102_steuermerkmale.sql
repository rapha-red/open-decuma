-- Tax identifiers per holder (#215; kb foundation/steuerliche-identifikationsmerkmale.md): the
-- Identifikationsnummer of a Person (§ 139b AO, never printed on a Rechnung), the Steuernummer and
-- the Wirtschafts-Identifikationsnummer with its Unterscheidungsmerkmal of a Betrieb (§ 139c Abs. 5a
-- AO). The USt-IdNr. stays with the Mandant, one per Unternehmer (Abschnitt 27a.1 UStAE).
-- `merkmal_quelle` maps each field to the day it holds from and where it came from.
alter table person
  add column idnr text,
  add column merkmal_quelle jsonb not null default '{}';
alter table betrieb
  add column steuernummer text,
  add column wirtschafts_idnr text,
  add column merkmal_quelle jsonb not null default '{}';
