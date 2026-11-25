-- Verwaltung 1b (#134): what a recorded tax payment paid, so the year-end checks find a final
-- payment of a year (art bescheid, Steuerart, Jahr of the Bescheid), and the Begründung of a Konto
-- given by hand instead of the rule data.
alter table steuerzahlung add column art text;
alter table steuerzahlung add column steuerart text;
alter table steuerzahlung add column jahr int;
alter table steuerzahlung add column konto text;
alter table steuerzahlung add column begruendung text;
