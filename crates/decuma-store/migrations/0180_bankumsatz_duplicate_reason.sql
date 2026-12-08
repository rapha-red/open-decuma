-- A Bankumsatz retired by a person as a duplicate (`bank_transaction.retire_duplicate`, issue #44) keeps
-- the person's reason beside the mark, so the data access export shows why the line no longer counts
-- (§ 146 Abs. 4 AO, GoBD Rz. 59). Marks of the repair (`bank_transaction.mark_duplicates`) carry none.
alter table bankumsatz_duplicate add column reason text;
