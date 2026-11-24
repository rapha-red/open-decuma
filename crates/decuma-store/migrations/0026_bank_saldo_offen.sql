-- Imports of CSV files without a balance column whose balance check is open: per entry the
-- Einlieferung and the first and last booking day; removed when the closing balance is entered.
alter table bankkonto add column saldo_offen jsonb not null default '[]';
