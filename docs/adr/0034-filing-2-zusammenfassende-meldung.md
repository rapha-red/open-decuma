# 0034 Filing 2: Zusammenfassende Meldung by hand, portal upload files

Status: accepted (2026-11-25), issue #127.

## Context

A Mandant that sells to businesses in other member states files a Zusammenfassende Meldung (§ 18a UStG) from the same Buchungen that feed Kennzahl 41, 21 and 42 of the Voranmeldung. The rules come from kb `umsatzsteuer/zusammenfassende-meldung.md` and the Fristen catalog (`fristen-zm-*`). Where the portal accepts a file, the released Meldung should be offered as that file; kb `foundation/elster-datenarten-und-uebermittlungswege.md` leaves both layouts open (the CSV import of the online form of the Zusammenfassende Meldung, the XML upload of the Voranmeldung).

## Decision

- **Second Meldungsart on the shared part.** `decuma-meldung::zm` computes the Meldung on every read and uses `angaben` (ADR 0037) for Freigabe, Übermittlung by hand, a Meldung filed elsewhere and the version of a Berichtigung, with `meldungsart = 'zusammenfassende_meldung'`. No new table, no migration.
- **Rule data `formulardefinition` `zm`.** One entry per kind (L, S, D) with the Kennzahl of the Voranmeldung and the same `auswahl` as that Kennzahl (a test keeps them equal); D has no Steuerschlüssel yet. The USt-IdNr. of a line is the Kunde's as on the Rechnung of the Buchung, else the Geschäftspartner linked to it; a Storno takes its original's.
- **Meldezeiträume.** Quarterly; monthly when the Warenlieferungen and Dreiecksgeschäfte exceed the limit of rule data `frist.zusammenfassende_meldung` in the quarter (`fristen::zm_quartal`, the months up to the crossing reported together) or in one of the four quarters before; a monthly filer reports the services with the last month of the quarter. The switch follows the law (§ 18a Abs. 1 Satz 3 UStG: without notice, catalog fristen-zm-007) and the warning `schwelle_ueberschritten` says so. A Meldezeitraum without a line has no Meldung and no Frist (Abschnitt 18a.1 Abs. 1 Satz 6 UStAE).
- **The check against the Voranmeldung.** Lines and a Kennzahl computed now come from the same Buchungszeilen; they can differ only from a Voranmeldung transmitted before a Buchung changed its period. That difference (per kind, Voranmeldung and the Buchungen recorded after its Übermittlung) blocks the Freigabe.
- **Berichtigung.** The version after a transmitted one carries in `meldezeilen` only the lines whose amount changed, a line no longer computed as 0. The day the change showed is the first Buchung of the period recorded after the Übermittlung; the correction is due one month later (§ 18a Abs. 10 UStG).
- **Gated (D-262, neutral refusal with the next step "in Mein ELSTER abgeben und als extern abgegeben erfassen").** Months reported together after the crossing (how they are transmitted is open in the kb); a first Meldung whose every line is 0 (rule 170045001 of the data set against Abschnitt 18a.4 Abs. 2 UStAE, open in the kb).
- **Reservation list (not gated, rounding only).** `betrag_rundung` `kaufmaennisch`: a line's sum in full euros, half a euro away from zero, as the Voranmeldung rounds its Bemessungsgrundlagen (`zm::Definition::euro`; test `golden_zeilen_je_ustid_und_art`).
- **Upload files: one function, no writer yet.** The way "Datei für Mein ELSTER" is rule data per form year (`typ = "datei"` in the Formulardefinition: format, `bestaetigt`, `max_zeilen`). `zm::upload` is the one place a writer plugs in (D-266: one function, a golden file, the oracle); with `bestaetigt = false` for both forms every request is refused (`conflict`, "von Hand übertragen"), after the refusal for a Meldung that is not released ("erst freigeben"). No second implementation of the port `Uebermittlungsweg` exists until a layout is confirmed by a trial in the portal and recorded in the kb.
- **Fristen.** `fristen.liste` adds the Frist of every Zusammenfassende Meldung of the year (25 days, no Dauerfristverlängerung, moved past Saturdays, Sundays and nationwide holidays; `feiertagspruefung` `bundesfeiertage`) and, on each Frist with a payment, `schonfrist_bis` (§ 240 Abs. 3 AO, transfer; not a Frist of its own).

## Not built

The writers of both upload files and the way "Datei" (formats unconfirmed); the Rückfrage as a row (the missing USt-IdNr. is a refusal and a step); monthly reporting by choice (§ 18a Abs. 1 Satz 4 UStG); the yearly Meldung (§ 18a Abs. 9 UStG); a screen for recording a Zusammenfassende Meldung filed elsewhere (REST, CLI and MCP have it).
