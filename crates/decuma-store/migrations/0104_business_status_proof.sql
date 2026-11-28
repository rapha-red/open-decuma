-- Place of supply abroad (#209, dom-open20): the proof that a Kunde outside the EU is a business
-- (Abschnitt 3a.2 Abs. 11 UStAE; kept as a record relevant for taxation, § 147 Abs. 1 Nr. 5 AO): kind,
-- date and the Beleg; and the customer kind of a juristische Person that is no business (§ 14 Abs. 2
-- Satz 2 Nr. 2 UStG). A column of an existing table, no new table.
alter table geschaeftspartner add column business_status_proof jsonb;
alter table geschaeftspartner drop constraint geschaeftspartner_kundenart_check;
alter table geschaeftspartner add constraint geschaeftspartner_kundenart_check
  check (kundenart in ('unternehmer', 'verbraucher', 'juristische_person_ohne_unternehmen'));
