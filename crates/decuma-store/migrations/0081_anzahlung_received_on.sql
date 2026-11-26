-- Anzahlung 2 (kb buchfuehrung/anzahlung-und-schlussrechnung-sonderfaelle.md): an Anzahlungsrechnung
-- over a payment already received names the day of receipt (§ 14 Abs. 4 Satz 1 Nr. 6 UStG; BT-7
-- when before the invoice date).
alter table rechnung add column received_on date;
