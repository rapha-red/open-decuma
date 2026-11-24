-- The Tätigkeit of a Betrieb: Beginn and optional Ende, one field for the Kleinunternehmer status,
-- the founders' rule of § 18 Abs. 2 UStG and later the Einkommensteuer. Replaces the Stammdatum
-- `taetigkeit_beginn` of the Mandant (its newest stated day moves to every Betrieb of the Mandant).
alter table betrieb add column taetigkeit_beginn date;
alter table betrieb add column taetigkeit_ende date;
alter table betrieb add constraint betrieb_taetigkeit_check check (taetigkeit_ende >= taetigkeit_beginn);
update betrieb b set taetigkeit_beginn = s.tag
  from (select mandant_id, max(gueltig_ab) as tag from stammdaten_verlauf
        where feld = 'taetigkeit_beginn' and wert = 'true'::jsonb group by mandant_id) s
  where s.mandant_id = b.mandant_id;
