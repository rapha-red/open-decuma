-- A Bankumsatz read twice (ADR 0060, amended 2026-12-04): a line of a later delivery that is a line held already
-- from another source, marked by `bank_transaction.mark_duplicates`. A Bankumsatz is insert-only (ADR 0027) and
-- stays with its Beleg; a deletion mark with its log keeps the original content and the fact of the change
-- recognisable (§ 146 Abs. 4 AO, GoBD Rz. 59 and 110). The mark hides the line from every read of the application
-- (balances, lists, matching, reports) by a restrictive policy; `line` keeps what it said, for the export.
create table bankumsatz_duplicate (
  mandant_id uuid not null references mandant,
  umsatz_id uuid primary key references bankumsatz,
  original_id uuid not null references bankumsatz,
  line jsonb not null,
  marked_at timestamptz not null,
  actor jsonb not null
);
select decuma_mandant_table('bankumsatz_duplicate');
select decuma_insert_only('bankumsatz_duplicate');

create policy not_duplicate on bankumsatz as restrictive for select to decuma_app
  using (not exists (select 1 from bankumsatz_duplicate d where d.umsatz_id = bankumsatz.id));
