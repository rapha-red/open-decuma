# ADR 0039: Trust: no verification state in user-facing text; gate rule

Status: accepted (2026-11-24, owner decision D-262 as refined by the requirements session).

## Context

Screens, API, CLI and MCP answers carried the internal verification state of rules: "[nicht verifiziert]", "vorläufig", "nicht amtlich belegt", pointers into the knowledge base ("kb"), a "Verifikationsstatus" block on the Freigabe screen and `verifikation` / `verifiziert` fields in responses. A user cannot act on that state, and it reads as "the figures may be wrong" without saying what to do.

## Decision

1. **No verification state in user-facing or agent-facing text.** Hinweise, warnings, refusals, labels, tooltips, rule data served by queries and command descriptions do not say "nicht verifiziert", "vorläufig", "nicht amtlich belegt", "Verifikationsstatus", "kb" or "Wissensbasis". The state stays internal: rule data comments (`# internal (ADR 0039, not shown): ...`), fields that are never serialised (`verifikation`, `verifiziert`, a parameter's `hinweis`, a Kategorie's `kb`), code comments, ADRs and the reservation list below.
2. **Gate rule** (criterion refined 2026-11-24 by the requirements session). A rule whose error can change the tax due or a deduction by more than a rounding difference, or the period in which tax is due, ships only verified, or gated: a neutral refusal or failed Prüfung with a next step, or a Rückfrage. The text describes the user's case and the next step, not our gap; for our own gap it does not send the user to a Steuerberater (next step: "Gib diese Meldung von Hand in Mein ELSTER ab und erfasse sie hier als extern abgegeben."). Judgment topics that depend on the user's case stay flagged in plain words about the case; an estimate is still called an estimate.
   A Kennzahl that carries no tax and whose period rests on a reasoned inference from the official Anleitung is computed and listed on the reservation list (Kennzahl 45 and 60 by the Leistungsausführung: NSTB_AUSLAND, UST_13B_AUSGANG). Where the source leaves open whether a payment before the performance moves such a turnover, the payment is refused (`anzahlung_offen`).
3. **Not gated: rounding parameters.** A parameter whose worst case is a rounding difference within the form's tolerance (full-euro Bemessungsgrundlage, base of the computed tax, the rounding of a deductible part of Kennzahl 61 and 67, the cent split of an Ist payment) ships as a versioned parameter, silent to users, on the reservation list.
4. **Not gated: management reports and suggestions.** Rule data that declares no amount in a filing and places no amount in a position of Bilanz or GuV, such as the rows of the BWA (its last row equals the GuV result whatever the rows), ships silent to users as `report`; a list a person confirms on every use ships as `suggestion`.
5. **Reservation list.** `crates/decuma-regelwerk/tests/vorbehalte.rs` lists every rule data item that ships unverified (a version with `quelle = false`, an entry with `verifiziert = false`) and how it ships (`gated`, `rounding`, `report`, `suggestion`); the test fails when that set changes without the list. Unverified items that live in code, not in rule data: the cent split of an Ist payment (`decuma-buchhaltung/src/zahlung.rs`, rounding).
6. **Fristen.** Holidays the data do not check (Gemeindefeiertage, one-off holidays by ordinance) are not mentioned; leaving one out only makes the shown Frist earlier.

## Applied (2026-11-24)

- Meldung: Hinweis `rundung_nicht_verifiziert` removed; `ohne_buchungen` and `rundung_13b_vorsteuer` / `rundung_erwerb_vorsteuer` reworded; Prüfung `zeitraum_nicht_belegt` renamed `zeitraum_offen` (Steuerschlüssel `meldezeitraum = "offen"`, warning `meldezeitraum_offen`) with a neutral text and next step.
- Kennzahl 70: a later Meldung of the year of a change from the Kleinunternehmer status carries the failed Prüfung `kz70_folgemeldung` (whether the date is entered again is open in the kb); the Meldung of the change itself is unchanged. Replaced 2026-11-24 (owner, kb kleinunternehmer-19-ustg.md "Folgen für die Software" Nr. 6): the repetition is the parameter `kz70_folgemeldungen` of the Formulardefinition (`nicht_wiederholen` in 2026, reservation list), the later Meldung is computed and never blocked.
- Kennzahl 61: the period of the Vorsteuer from an innergemeinschaftlicher Erwerb is documented (Abschnitt 15.10 Abs. 3 UStAE, kb `umsatzsteuer/steuerschluessel-und-kennzahlen.md`, 2026-11-24): reworded only, not gated.
- Freigabe screen: the block "Verifikationsstatus der Regeln" became "Regeln dieser Meldung" with their sources.
- Responses: `formular.verifikation`, `regeln[].verifikation`, `rundung[].verifiziert`, `rundung[].hinweis`, `kontenrahmen.verifikation`, `regelwerk.*` `verifikation` and the entry fields `verifiziert`, `kb` and `nummer_geprueft` (also on `Konto`) are no longer serialised.
- Not changed, already gated or tracked: Istversteuerung refusals (tax-free and non-taxable own turnover, overpayment, returned payment), MT940 RC/RD refusal (reworded), Anzahlungen under Ist (warning only, tracked as #65).
