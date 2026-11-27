-- Migration (#204): contacts and Belege come along with an Umstieg. `kontakte` and `belege` are the
-- files added (stored unchanged in the Belegablage, by hash); `angelegt` records what applying
-- created besides Buchungen (partner ids, Vorgänge of files without a Buchung), so roll back
-- removes it again.
alter table umstieg
  add column kontakte jsonb not null default '[]',
  add column belege jsonb not null default '[]',
  add column angelegt jsonb not null default '{}';
