---
title: Jahresabschluss
description: "Prepare the Jahresabschluss of a GmbH or UG with OpenDecuma: the workbook, the Abschlussbuchungen, Bilanz and GuV, Feststellung, Offenlegung and the E-Bilanz."
---

The year-end runs as a workbook: `closing.workbook {year}` shows the steps of a Wirtschaftsjahr with their state and the one next step, the checks, the Abschlussbuchungen, the size class with its marks, the dates, and later the stored Jahresabschluss, Feststellung, Offenlegung and the lock. What the year-end covers and leaves out: [Coverage](/en/docs/reference/coverage#annual-returns-cases-outside-the-core-path).

## The steps

1. **Abschlussbuchungen.** `closing.proposals` lists them in order, each `berechnet` (computed), `gefragt` (needs your input) or `markiert` (flagged), with its calculation, Buchungssatz and norm. They count in no report or Meldung until posted. Answer a question with `closing.set_input` (an amount of judgement only from a person or an API-Schlüssel, never from a Regel or an agent), then post with `abschlussbuchung.adopt`; the Steuerrückstellungen come last.
2. **Jahresabschluss.** `jahresabschluss.get` shows Bilanz, GuV, Vermerke and Anlagenspiegel in the form of the size class (as PDF with `format: pdf`). `jahresabschluss.prepare` stores it as a state with its hash; it is refused while an Abschlussbuchung is neither posted nor declined.
3. **Feststellung.** `jahresabschluss.record_feststellung` records the Gesellschafter's Feststellung of the stored Jahresabschluss and the Ergebnisverwendung; `closing.feststellungsbeschluss` drafts the Beschluss from the template.
4. **Offenlegung.** `jahresabschluss.record_disclosure` records the way (Hinterlegung or Veröffentlichung), the day and the register's confirmation.
5. **E-Bilanz and yearly returns.** `ebilanz.get` maps the stored Jahresabschluss onto the official taxonomy with its checks; a person with the second factor gives the Freigabe (`ebilanz.release`), and `ebilanz.file` writes the XBRL file for a program with the official interface. The Körperschaftsteuer, Gewerbesteuer and Umsatzsteuer returns follow the same pattern of get, release and transmit; one filed elsewhere is recorded as such.

A `datev.export` hands the books to a Steuerberater in the DATEV format at any point.
