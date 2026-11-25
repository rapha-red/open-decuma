-- Year-end 2 (#132): how a Geschäftspartner stands to the Mandant (Gesellschafter, Geschäftsführer,
-- nahestehende Person). A Buchung linked to such a partner is a trigger of the flag of a verdeckte
-- Gewinnausschüttung in the Körperschaftsteuererklärung; it computes no amount.
alter table geschaeftspartner add column beziehung text
  check (beziehung in ('gesellschafter', 'geschaeftsfuehrer', 'nahestehende_person'));
