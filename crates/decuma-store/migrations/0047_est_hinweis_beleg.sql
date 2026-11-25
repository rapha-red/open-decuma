-- Privat 1 (#130): a Hinweis a provider derived from reading a Beleg names that Beleg, so the
-- Beleg shows the Hinweis that waits for it.
alter table est_hinweis add column beleg_id uuid references beleg;
