---
title: Zusammenfassende Meldung
description: "File the Zusammenfassende Meldung with OpenDecuma: one line per USt-IdNr. of the Kunde, computed from the Buchungen of the Voranmeldung, checked against it, released and transmitted."
---

The Zusammenfassende Meldung reports your supplies and services to business customers in other EU states, one line per USt-IdNr. of the Kunde and kind. OpenDecuma computes it from the same Buchungen that feed Kennzahl 41, 21 and 42 of the Umsatzsteuer-Voranmeldung, so the two cannot drift apart unnoticed. It is offered only where there is a reportable turnover and never to a Kleinunternehmer.

## The steps

1. **See it.** `filing.list` lists the Zusammenfassende Meldungen beside the Voranmeldungen; `frist.list` adds their Fristen. A Meldung is named `zm-2026-Q4` (a quarter) or `zm-2026-05` (a month).
2. **Check it.** `zusammenfassende_meldung.get {meldung: "zm-2026-Q4"}` gives the lines (USt-IdNr., kind L, S or D, amount in full euros, the Buchungen behind it), the check against the transmitted Voranmeldungen of the quarter, the Frist and the hash. A Kunde without a USt-IdNr. is listed under `ohne_ustid`.
3. **Release.** A person of the Mandant with the second factor gives the Freigabe for exactly those lines (`zusammenfassende_meldung.release`). It is refused while a turnover has no USt-IdNr. of the Kunde, while the lines differ from a transmitted Voranmeldung of the quarter, or without the Mandant's own USt-IdNr.
4. **Transmit.** `zusammenfassende_meldung.transmit` returns the input sheet of the valid Freigabe; you enter the lines in Mein ELSTER and record the Transferticket with `zusammenfassende_meldung.mark_as_transmitted`. The period is then locked.

A Zusammenfassende Meldung filed elsewhere is recorded with `zusammenfassende_meldung.record_external`; differences to the Buchungen come back as the warning `external_differs`. A later change to a reported line shows as a Berichtigung with its lines.

The USt-IdNr. of a Kunde can be confirmed with the official service from the Geschäftspartner; an unconfirmed one is the warning `ust_idnr_not_confirmed`.
