-- A value of the master data set again for the same valid-from day corrects it: the newest entry
-- wins. The history stays insert-only; each entry gets an order number, and the view
-- stammdaten_stand shows the newest entry per field and day, for every reader.
alter table stammdaten_verlauf add column nr bigint generated always as identity;
alter table stammdaten_verlauf drop constraint stammdaten_verlauf_pkey;
alter table stammdaten_verlauf add primary key (mandant_id, feld, gueltig_ab, nr);
create view stammdaten_stand with (security_invoker = true) as
  select distinct on (mandant_id, feld, gueltig_ab) mandant_id, feld, gueltig_ab, wert, erfasst_am
  from stammdaten_verlauf
  order by mandant_id, feld, gueltig_ab, nr desc;
grant select on stammdaten_stand to decuma_app, decuma_deletion;
