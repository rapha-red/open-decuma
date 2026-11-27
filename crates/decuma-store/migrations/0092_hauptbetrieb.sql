-- R-F-09: the main Betrieb of a Mandant, the one a query or Command without betrieb_id acts on;
-- the first one created. Stated, because two Betriebe created in the same instant have no order.
alter table betrieb add column haupt boolean not null default false;
update betrieb b set haupt = true
  where b.id = (select x.id from betrieb x where x.mandant_id = b.mandant_id order by x.angelegt_am, x.id limit 1);
create unique index betrieb_ein_hauptbetrieb on betrieb (mandant_id) where haupt;
