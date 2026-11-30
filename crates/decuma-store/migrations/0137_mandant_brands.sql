-- The Mandant's own brands (fix47): an invoice made out to one of them names the Mandant (kb
-- umsatzsteuer/rechnungsanforderungen-vorsteuer.md, "Falscher oder ungenauer Rechnungsempfänger").
alter table mandant add column brands jsonb not null default '[]' check (jsonb_typeof(brands) = 'array');
