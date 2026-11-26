-- Gründung (#134 block 8; kb verwaltung/gruendung-steuerliche-erfassung.md, "Folgen für die Software"):
-- the numbers a new company receives, each with the day it arrived (Steuernummer and USt-IdNr. exist
-- as columns already): Wirtschafts-Identifikationsnummer (§ 139c AO), Unternehmernummer of the
-- Unfallversicherung, Betriebsnummer (§ 18i SGB IV). `nummern_zugang` maps the field to its day.
alter table mandant
  add column wirtschafts_idnr text,
  add column unternehmernummer text,
  add column betriebsnummer text,
  add column nummern_zugang jsonb not null default '{}';
