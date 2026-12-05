-- A Bankumsatz read twice (ADR 0060, amended 2026-12-04): a line of a later delivery that is a line held already
-- from another source, marked by `bank_transaction.mark_duplicates`. A Bankumsatz is insert-only (ADR 0027) and
-- stays with its Beleg; a deletion mark with its log keeps the original content and the fact of the change
-- recognisable (§ 146 Abs. 4 AO, GoBD Rz. 59 and 110). `line` is the row as it was. A mark is revoked by a row of
-- `bankumsatz_duplicate_revoked`, never changed or deleted.
create table bankumsatz_duplicate (
  mandant_id uuid not null references mandant,
  id uuid primary key,
  umsatz_id uuid not null references bankumsatz,
  original_id uuid not null references bankumsatz,
  line jsonb not null,
  marked_at timestamptz not null,
  actor jsonb not null
);
create index bankumsatz_duplicate_umsatz on bankumsatz_duplicate (umsatz_id);
select decuma_mandant_table('bankumsatz_duplicate');
select decuma_insert_only('bankumsatz_duplicate');

create table bankumsatz_duplicate_revoked (
  mandant_id uuid not null references mandant,
  duplicate_id uuid primary key references bankumsatz_duplicate,
  revoked_at timestamptz not null,
  actor jsonb not null
);
select decuma_mandant_table('bankumsatz_duplicate_revoked');
select decuma_insert_only('bankumsatz_duplicate_revoked');

-- A line under a mark that is not revoked leaves the operational reads of the application (balances, lists,
-- matching, reports). The data access export (GoBD Rz. 108, 173) sets `decuma.with_marked` and keeps it, with the
-- mark beside it; so does the import, which knows a marked line when it is read again.
create policy not_duplicate on bankumsatz as restrictive for select to decuma_app
  using (current_setting('decuma.with_marked', true) = 'on'
         or not exists (select 1 from bankumsatz_duplicate d where d.umsatz_id = bankumsatz.id
                          and not exists (select 1 from bankumsatz_duplicate_revoked r where r.duplicate_id = d.id)));
