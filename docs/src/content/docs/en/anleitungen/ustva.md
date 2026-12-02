---
title: Umsatzsteuer-Voranmeldung
description: "File the Umsatzsteuer-Voranmeldung with OpenDecuma: computed from the Journal, checked, released by a person for exactly the values shown, transmitted by hand in Mein ELSTER or with your own certificate."
---

OpenDecuma computes every Umsatzsteuer-Voranmeldung from the Journal; nobody types a Kennzahl. A person releases exactly the values shown (the Freigabe binds the hash of the Meldungsstand), and only then is it transmitted.

## The steps

1. **See what is due.** `frist.list` gives the Fristen of the year from the master data and the rule data; `filing.list` lists every Voranmeldung with state, amount, Frist and one next action.
2. **Check the Meldung.** `filing.get {meldung: "ustva-2026-05"}` computes it now: every Kennzahl with its exact and reported value and the Buchungen behind it, the checks, the hash of the Meldungsstand and the next step. Open cases in the period are named; a Kennzahl the product does not compute is refused, not left out ([Coverage](/en/docs/reference/coverage)).
3. **Release.** In the web app the Inhaber gives the Freigabe for the values on screen (`filing.release`, a person only, never an API-Schlüssel or an agent). It is refused when the values changed, while open cases are not confirmed, without a Steuernummer or with a failed check.
4. **Transmit.** `filing.transmit` starts the Übermittlung on the chosen way:
   - **By hand** (every installation): the input sheet lists the values in the line order of the official form; you type them into Mein ELSTER and record the Transferticket with `filing.mark_as_transmitted`. The period is then festgeschrieben.
   - **With your own ELSTER certificate** (an installation with the ERiC worker, [self-hosting](/en/docs/self-hosting#filing-with-eric-and-the-own-certificate)): the server transmits and records the outcome; `filing.attempts` lists every attempt.
5. **Correct later.** A Buchung that changes a transmitted period makes it need a Berichtigung: the Meldung shows it, and the next version is released and transmitted the same way.

A Voranmeldung filed outside the product is recorded with `filing.record_external` (date, Transferticket, values), so the next one starts from what the Finanzamt has.

## Why it is safe to automate around it

An agent or a Regel may prepare everything up to the Freigabe; the Freigabe itself and its second factor stay with a person. A Korrektur that leaves every value unchanged leaves the hash unchanged, so a Freigabe is not voided by noise. How the Meldungsstand is hashed: [Architecture](/en/docs/developers/architecture#meldungsstand-format-version-1). How the values are verified: [Verification](/en/docs/developers/verification).
