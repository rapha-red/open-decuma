-- The seat of a Geschäftspartner chosen by a person's answer to the question on who owes the tax
-- shown (kb reverse-charge-eingangsleistungen.md, Regel 6): it answers for later invoices of that
-- issuer whose Belegdaten tell no seat.
alter table geschaeftspartner add column seat_chosen boolean not null default false;
