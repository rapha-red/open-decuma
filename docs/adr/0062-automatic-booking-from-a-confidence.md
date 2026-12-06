# ADR 0062: Automatic booking from a confidence

Status: accepted (2026-12-06), built. Amends part 2 of ADR 0056 (a Kategorie from the decision port may be a basis) and ADR 0045 (the decision port never books alone). Builds on ADR 0061 (the amount limit).

## Context

The decision port proposes the Kategorie of a read Beleg; a person then confirms each proposal. Where the provider's answers are measurably right, confirming them one by one is work without information. Booking alone must not reach anything the law or a protective rule leaves to the person, must rest on what the provider measured rather than on what it says about itself, and must leave the same evidence as a person's booking.

## Decision

- **A setting of the Mandant, the Inhaber's.** "Automatisch buchen ab Konfidenz" (`auto_booking.get`, `auto_booking.set`; table `auto_booking_setting`): on or off, a threshold per question kind and a default. `.set` is `HUMAN_INHABER_ONLY`, `NUR_INHABER` and needs the second factor; the row names who set it and when, the Command-Log keeps every change. A setting holds only while its author is Inhaber. Without a row it is on (a Mandant created from now on); migration 0176 writes an off row for every Mandant there before. The amount limit is the one of ADR 0061 (`delegation_setting.amount_limit`, default 1,000.00 EUR gross per Beleg, null: none); there is no second one.
- **Calibration from the provider.** `Entscheiden::calibration()` gives per question kind the threshold, the precision measured there, its Wilson lower bound, the number of cases and the provider's version. The open layer ships no numbers: without a calibration and without a threshold of the Inhaber a kind never books alone. The threshold in force is the Inhaber's for the kind, else his default, else the calibrated one; `auto_booking.get` shows each with the calibration beside it.
- **Question kinds.** Closed in code (`auto_booking::KINDS`): `category`, the Kategorie of a line of a Beleg. A new kind is a code change.
- **The gate.** Only the installation runs `case.book_automatically` (`RunBy::Installation`), after the decision port proposed (`case.propose_category` with the result `vorgeschlagen`); a key, an Agent or a person cannot call it, so no caller can claim a confidence. It books the proposal unchanged through `buchung.record` when all hold: the setting is on; the case was not booked alone before; it passes the check of a batch item (a proposal, no hold, no open question, no Beleg from an unauthenticated mail, no gating mark of the reading); a Beleg with pages under the Belegdaten the proposal rests on; no field "bitte prüfen" and no mark of the reading at all; the invoice check (§ 14 Abs. 4 UStG, § 33 UStDV) names nothing missing; the gross amount is known in euro and within the limit; every line's Kategorie is either the most probable option of the decision port's stored answer (`port_answer`) at or above the threshold of its kind and in the closed set the engine asked with, or the Kategorie persons booked for the issuer before; and the capture raises no warning (a filed period among them). Otherwise it is refused (`conflict`) and nothing is booked; the case stays a proposal.
- **Evidence.** The Event `case.booked_automatically`: case, Buchung, basis `autopilot_confidence`, amount and limit, the setting's author and time, and per line the kind, source, answer, options, probabilities, confidence, threshold, check, calibration, the port answer's id and the hash of the port's version. The Buchung is posted by the installation and reversed by `buchung.storno`; a case is booked alone once.
- **`question.groups`** gives the confidence of a proposal from the decision port's stored answer.

## Not built here

The Eingang line "automatisch gebucht" and the Tagesbericht entry; a calibration per Mandant from its own precedents; the bank question kind (a payment without Beleg never books alone).
