-- The client label of a Mandant (mandant.set_client): how its Inhaber groups the Mandanten of the
-- Account in "Alle Mandanten", e.g. by the client a set of Mandanten belongs to. Free text, set by
-- the Inhaber only; null when not given.
alter table mandant add column client text check (char_length(client) between 1 and 100);
