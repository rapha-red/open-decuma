---
title: Bank
description: "Bring bank statements into OpenDecuma (camt.053, MT940, CSV, API delivery or a bank port), match every Bankumsatz to its invoice or Beleg, and answer what has none."
---

Every line of a bank statement becomes a Bankumsatz. OpenDecuma matches it to what it pays (an invoice, a Beleg, a transfer between own accounts) or asks you what it is. Nothing is booked from the bank alone without a Beleg or an Eigenbeleg.

## Set up a Bankkonto

`bank_account.create` adds a Bankkonto of a Betrieb: name, IBAN, the Konto it posts to (default the bank Konto of the Kontenplan) and the statement balance at the start of `opened_on`, the first day whose Bankumsätze OpenDecuma holds. The opening balance is not booked; a warning names any difference to the Konto.

## Bring in the lines

| Way | Command |
|---|---|
| Statement file: camt.053.001.08, MT940, or CSV with a mapping profile (`bank_profile.create`) | `bank_file.import` |
| Lines from your own program, with the opening and closing balance of the range | `bank_transaction.deliver` |
| A bank port of the installation | `bank_connection.accounts`, then `bank_transaction.fetch` ([Ports and hooks](/en/docs/developers/ports-hooks#the-bank-port)) |

Every way is checked the same: the file or delivery is kept unchanged as a Beleg, known lines are skipped, and the whole import is refused when its opening balance does not continue the lines already held. Where a format lacks something (an MT940 without a booking day, a file without balances), the import asks a question with the next step.

## Match

`bank_transaction.list` shows each Bankumsatz with its state (offen, zugeordnet, rueckfrage) and whether one candidate fits.

- `bank_transaction.assign_matching` links every line marked `passt` in one step: an unambiguous candidate, its amount to the cent and a second reason (the name on a plausible date, or the Rechnungsnummer it quotes), never the amount alone.
- `bank_transaction.assign` links one line by hand: to Offene Posten (posts the payment Buchung), to a payment recorded before, to a transfer between own Bankkonten, or to a Beleg not booked yet.
- `bank_transaction.clarify` answers a line without candidate: a bank fee without Beleg (the product writes the Eigenbeleg), a refund, a Beleg that follows, or a private payment.
- `bank_transaction.unassign` takes a link back as a Korrektur: the payment Buchung is reversed by a Storno.

Regeln can link recurring lines automatically ([App contract: Regeln](/en/docs/developers/app-contract#regeln)); a payout of a payment provider is marked with `bank_transaction.mark_payout`.
