-- Pausing everything that fires by itself with a reason (D-285): `pausiert_durch` names why a
-- Regel, a series of Rechnungen, a Fixkosten series or the automatic Mahnwesen is paused, `_am`
-- since when. What a person paused has no reason and is never resumed with one. Nothing is deleted
-- or changed. `ab` keeps what fell due while paused from being caught up (as `serie.ab`).
alter table regel
  add column pausiert_durch text,
  add column pausiert_durch_am timestamptz,
  add check ((pausiert_durch is null) = (pausiert_durch_am is null));
alter table serie
  add column pausiert_durch text,
  add check (pausiert_durch is null or pausiert_am is not null);
alter table fixkosten
  add column pausiert_durch text,
  add column pausiert_durch_am timestamptz,
  add column ab date,
  add check ((pausiert_durch is null) = (pausiert_durch_am is null));
alter table mahnwesen
  add column pausiert_durch text,
  add column pausiert_durch_am timestamptz,
  add column ab date,
  add check ((pausiert_durch is null) = (pausiert_durch_am is null));
