-- ADR 0059: the identity (`kennung`) of a Bankumsatz reads its reference text normalised: case
-- folded, whitespace runs and the wrap separator '; ' collapsed to one space, trimmed (Rust
-- `bank::normalisiert`, the same steps). Every stored line is recomputed: SHA-256 of
-- 'day|amount|text|rank', the rank counted anew among the lines of a Bankkonto with equal day,
-- amount and normalised text (in the order they came in), so lines that only differed by wrapping
-- become ranks of one identity. Per Mandant (the migration owner reads under forced row-level
-- security); a collision left after that fails the migration loudly at the unique key
-- (bankkonto_id, kennung), which names the Bankkonto.
alter table bankumsatz disable trigger insert_only;
do $$
declare
  m uuid;
begin
  for m in select id from mandant_verzeichnis loop
    perform set_config('decuma.mandant_id', m::text, true);
    -- A unique placeholder first, so that ranks can trade places.
    update bankumsatz set kennung = sha256(convert_to(id::text, 'UTF8'));
    update bankumsatz u set kennung = x.kennung
      from (select b.id, sha256(convert_to(
                     to_char(b.buchungstag, 'YYYY-MM-DD') || '|' || coalesce(b.betrag_waehrung, b.betrag)::text || '|'
                     || n.text || '|' || row_number() over (
                       partition by b.bankkonto_id, b.buchungstag, coalesce(b.betrag_waehrung, b.betrag), n.text
                       order by e.eingegangen_am, b.position, b.id), 'UTF8')) as kennung
              from bankumsatz b
              join einlieferung e on e.id = b.einlieferung_id
              cross join lateral (select btrim(regexp_replace(replace(
                       btrim(regexp_replace(lower(b.verwendungszweck), '\s+', ' ', 'g')), '; ', ' '), '\s+', ' ', 'g')) as text) n) x
     where x.id = u.id;
  end loop;
  perform set_config('decuma.mandant_id', '', true);
end $$;
alter table bankumsatz enable trigger insert_only;
