# 0043 Year-end 2: yearly returns from the Journal

Status: accepted in part (2026-11-25), issue #132. Built: the pure cores of all five returns, the Umsatzsteuererklärung as a Meldung, the read of the income-tax schemes and the Angaben. Not built yet: listed at the end.

## Context

The yearly returns are computed from the same Journal as the Voranmeldung. The rules come from kb `jahresabschluss/` (umsatzsteuererklaerung-jahr, koerperschaftsteuer-erklaerung, gewerbesteuer-erklaerung, euer-und-anlage-aveuer, e-bilanz-taxonomie, e-bilanz-xbrl-instanz) and the catalog `testfaelle/jahresabschluss/` (ported at decuma-plugin a7389b9; the Year-end 2 files are unchanged up to 06a810f).

## Decision

- **One crate.** `decuma-erklaerung` holds the pure modules (`ertragsteuer`, `ust`, `euer`, `ebilanz`, `fristen`) and the Commands (`befehle` for the Umsatzsteuererklärung, `ertrag_befehle` for the income taxes and the Angaben). The catalog runner `decuma-meldung/tests/cases/katalog_jahreserklaerung.rs` calls the same functions.
- **The yearly form is a Formulardefinition.** `formulardefinition-ust2a-2026-01-01.toml` is read by the interpreter of the Voranmeldung over the lines of the whole year with the same deciding days and the same rounding parameters. Three additions to the interpreter: `quelle_wert = "eingabe"` (a value from outside the lines: Kennzahl 133, line 125), `voranmeldung` on a field (the field of the Voranmeldung it is reconciled with), and the check code `rueckfrage` (lines of keys whose split the key does not carry, such as exempt revenue by norm, block the year instead of being left out).
- **Abstimmung, never balancing.** Per month and field the transmitted Voranmeldung against the books, per pair the year against the sum transmitted, Kennzahl 721 against the transmitted Zusammenfassenden Meldungen per quarter, line 124 against the movement of the tax Konten. The Freigabe is refused while a month is open or the Zusammenfassenden Meldungen differ; a differing Voranmeldung needs `abweichungen_bestaetigt` and warns `voranmeldung_weicht_ab`.
- **Vorauszahlungssoll** is the sum of Kennzahl 83 of the transmitted Voranmeldungen plus the recorded Sondervorauszahlung. A Berichtigung is the next version with Kennzahl 110 and the tax of the last version in line 125; no due date is shown for its additional amount.
- **Income-tax schemes** run in the order of R 7.1 KStR 2022 and the kb's Rechenweg of the Gewerbesteuer, each line with norm and origin (`berechnet`, `angabe`, `markierung`, `rechenschritt`). Flags never compute an amount; the vGA flag takes a person's amount (`needs_human` for a Regel or the Agent). Rule data `abschluss erklaerung` (2025 and 2026) and `abschluss ertragsteuern` 2025. Angaben are rows of `meldung_angabe` (insert-only, newest counts).
- **First year.** A yearly return of a year before the first year of the rule data `abschluss jahresabschluss` is refused like that Jahresabschluss; it is recorded as filed elsewhere with its values.
- **Fristen** of the yearly returns: rule data `frist jahreserklaerung` (§ 149 Abs. 2 and 3, § 108 Abs. 3 AO).
- **E-Bilanz.** The taxonomy is fetched by `scripts/ebilanz-taxonomie.py` with its checksum into an ignored folder and never committed; the mapping rows in `abschluss ebilanz` carry the identifiers of the official taxonomy 6.9. The run (sums by the calculation weights, NIL beside used positions, Aktiva = Passiva, result of GuV and Bilanz, Kontennachweis, share of catch-all positions) needs the fetched tree; without it the cases that need it are skipped with that reason.

## Not built yet

The Freigabe and Übermittlung of the Körperschaftsteuer-, Gewerbesteuererklärung, Einnahmenüberschussrechnung and E-Bilanz as Meldungen (their computations exist); the EÜR over the payments of the Journal (the core takes payments); the writer of the E-Bilanz instance and its validation; the setting "adviser engaged" on Steuern > Einstellungen (the Frist reads `berater_fuer_erklaerungen` from the master data); the seed of the freelancer; the screens; the Feststellungserklärung announcement.
