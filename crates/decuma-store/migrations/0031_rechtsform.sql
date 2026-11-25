-- The Rechtsform of a Mandant that is not a natürliche Person, from one fixed list (D-273), and
-- per Betrieb of a natürliche Person whether it is a Gewerbebetrieb or a freiberufliche Tätigkeit.
-- Both are required for new records by the Commands; older rows may lack them and the app asks.
alter table mandant add column rechtsform text
  check (rechtsform in ('gmbh', 'ug', 'gbr', 'partg', 'partg_mbb', 'ohg', 'kg', 'gmbh_co_kg', 'ag', 'eg', 'ev'));
alter table mandant add constraint mandant_rechtsform_art check (
  rechtsform is null
  or (mandantenart = 'juristische_person' and rechtsform in ('gmbh', 'ug', 'ag', 'eg', 'ev'))
  or (mandantenart = 'personengesellschaft' and rechtsform in ('gbr', 'partg', 'partg_mbb', 'ohg', 'kg', 'gmbh_co_kg')));
alter table betrieb add column taetigkeitsart text check (taetigkeitsart in ('gewerbebetrieb', 'freiberuflich'));

-- Existing Mandanten: derived where the end of the name names exactly one Rechtsform that fits the
-- Mandantenart (the reference Mandant "Muster GmbH" becomes a GmbH); otherwise it stays empty.
update mandant m set rechtsform = d.rechtsform
  from (select mandant_id, case
          when anzeigename ~ ' GmbH & Co\.? KG$' then 'gmbh_co_kg'
          when anzeigename ~ ' UG( \(haftungsbeschränkt\))?$' then 'ug'
          when anzeigename ~ ' PartG mbB$' then 'partg_mbb'
          when anzeigename ~ ' PartG$' then 'partg'
          when anzeigename ~ ' GmbH$' then 'gmbh'
          when anzeigename ~ ' AG$' then 'ag'
          when anzeigename ~ ' eG$' then 'eg'
          when anzeigename ~ ' e\. ?V\.$' then 'ev'
          when anzeigename ~ ' GbR$' then 'gbr'
          when anzeigename ~ ' OHG$' then 'ohg'
          when anzeigename ~ ' KG$' then 'kg'
        end as rechtsform
        from mandant) d
  where d.mandant_id = m.mandant_id
    and (m.mandantenart = 'juristische_person' and d.rechtsform in ('gmbh', 'ug', 'ag', 'eg', 'ev')
      or m.mandantenart = 'personengesellschaft' and d.rechtsform in ('gbr', 'partg', 'partg_mbb', 'ohg', 'kg', 'gmbh_co_kg'));
