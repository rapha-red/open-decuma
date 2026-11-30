-- A Kunde at home whose kind nothing states (fix47; kb umsatzsteuer/rechnungsanforderungen-
-- vorsteuer.md, "Kundenart unbekannt auf einer kleinen Inlandsrechnung"): never stored as Verbraucher.
alter table geschaeftspartner drop constraint geschaeftspartner_kundenart_check;
alter table geschaeftspartner add constraint geschaeftspartner_kundenart_check
  check (kundenart in ('unternehmer', 'verbraucher', 'juristische_person_ohne_unternehmen')
         or (kundenart = 'unbekannt' and sitz = 'inland'));
