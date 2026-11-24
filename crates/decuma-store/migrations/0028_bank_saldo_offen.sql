-- Imports of CSV files without a balance column whose balance check is open: per entry the
-- Einlieferung and the first and last booking day; removed when the closing balance is entered.
alter table bankkonto add column saldo_offen jsonb not null default '[]';

-- The end-to-end reference of a line (camt EndToEndId, MT940 EREF+), used by the Abgleich before
-- the reference text; and for an item of a batch entry the entry's total (its bank reference is
-- the line's bankreferenz), so that the items show as one statement entry.
alter table bankumsatz add column ende_zu_ende_referenz text, add column eintrag_betrag numeric;
