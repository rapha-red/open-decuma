-- Books 6: a Bankkonto kept in another currency (kb umsatzsteuer/waehrungsumrechnung.md, "Bankkonto
-- in fremder Währung"): balances and statements in its currency; every line also in euro with its
-- rate, the source of the rate and the day of the rate. `bankumsatz.betrag` stays the euro amount
-- that is booked; `betrag_waehrung` the amount of the statement.
alter table bankkonto add column waehrung text not null default 'EUR' check (waehrung ~ '^[A-Z]{3}$'),
  add column anfangssaldo_eur numeric(15, 2);
alter table bankumsatz add column waehrung text,
  add column betrag_waehrung numeric(15, 2),
  add column kurs numeric,
  add column kursquelle text check (kursquelle in ('ezb', 'umtausch', 'angabe')),
  add column kurstag date,
  add check ((waehrung is null) = (betrag_waehrung is null) and (waehrung is null) = (kursquelle is null));
