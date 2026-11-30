-- A Voranmeldung filed outside the product may be recorded without its Transferticket, with another
-- evidence (vw-zahl-023: no norm asks for the ticket). Every other way keeps it: the Commands ask.
alter table uebermittlung_ergebnis drop constraint uebermittlung_ergebnis_check;
alter table uebermittlung_ergebnis add constraint uebermittlung_ergebnis_check check (
  (ergebnis = 'angenommen') = (uebermittelt_am is not null)
  and (ergebnis = 'angenommen' or transferticket is null)
  and (ergebnis = 'abgelehnt' or transferticket is not null or grund is not null));
