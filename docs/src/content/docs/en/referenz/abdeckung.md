---
title: Coverage
description: "What OpenDecuma computes, files and pays out, and which special cases of the Umsatzsteuer-Voranmeldung, payroll and the annual returns you handle outside it."
---

What OpenDecuma computes, files and runs payroll for, and which special cases you handle outside it. OpenDecuma computes no case silently: a special case from this page is refused with the next step, announced, or not offered at all, where it occurs. An agent handles it outside the product and does not work around the refusal.

## What OpenDecuma covers

| Area | Scope |
|---|---|
| Bookkeeping | Journal on SKR03 and SKR04, Belege, bank import (camt.053, MT940, CSV) and reconciliation, Kassenbuch, foreign currency, rules, invoices with E-Rechnung (XRechnung, ZUGFeRD), dunning, fixed costs |
| Umsatzsteuer | Umsatzsteuer-Voranmeldung, Zusammenfassende Meldung, Umsatzsteuererklärung |
| Payroll | Monthly payroll, Lohnsteuer-Anmeldung, prepared reports to social insurance |
| Year end | Jahresabschluss, E-Bilanz data, Körperschaftsteuer and Gewerbesteuer returns, Feststellungserklärung (core path), DATEV export, data for the tax audit |

Every Meldung is computed from the Buchungen and transmitted only after you released exactly the values shown.

The tables below are generated from the rule data and stay in German, the language of the forms.

## Umsatzsteuer-Voranmeldung 2026: lines you enter in the portal

Generated from `regelwerk/formulardefinition-ustva-2026-01-01.toml` by `crates/decuma-meldung/tests/ustva2026.rs` (`UPDATE_SNAPSHOTS=1` rewrites the section). OpenDecuma does not compute a Meldung with Buchungen on these lines; you enter the person's own statements in the portal.

<!-- generated:ustva -->
| Kennzahl | Zeile | Grund |
|---|---|---|
| 22 | 11 | Angabe der Person (Belege beigefügt), in diesem Block nicht angeboten |
| 87 | 15 | Umsatz zum Satz von 0 Prozent: kein Steuerschlüssel UST_0 im Regelwerk |
| 35 | 16 | Umsätze zu anderen Steuersätzen: kein Steuerschlüssel UST_ANDERER_SATZ im Regelwerk |
| 36 | 16 | Steuer zu Kennzahl 35: kein Steuerschlüssel im Regelwerk |
| 77 | 17 | Land- und Forstwirte: nicht unterstützt |
| 76 | 18 | Land- und Forstwirte: nicht unterstützt |
| 80 | 18 | Land- und Forstwirte: nicht unterstützt |
| 44 | 20 | Neue Fahrzeuge: nicht unterstützt |
| 49 | 21 | Neue Fahrzeuge: nicht unterstützt |
| 90 | 27 | Erwerb zum Satz von 0 Prozent: kein Steuerschlüssel im Regelwerk |
| 95 | 28 | nicht unterstützt |
| 98 | 28 | Steuer zu Kennzahl 95: nicht unterstützt |
| 94 | 29 | Neue Fahrzeuge: nicht unterstützt |
| 96 | 29 | Neue Fahrzeuge: nicht unterstützt |
| 42 | 33 | Innergemeinschaftliche Dreiecksgeschäfte: nicht unterstützt |
| 63 | 42 | Durchschnittssätze: nicht unterstützt |
| 59 | 43 | Neue Fahrzeuge: nicht unterstützt |
| 64 | 44 | Berichtigung des Vorsteuerabzugs (§ 15a UStG): nicht unterstützt |
| 29 | 53 | Angabe der Person (Verrechnung, Abtretung), in diesem Block nicht angeboten |
| 26 | 54 | Angabe der Person (SEPA-Lastschriftmandat), in diesem Block nicht angeboten |
| 500 | 55 | Angabe der Person (Ergänzende Angaben), in diesem Block nicht angeboten |
<!-- /generated:ustva -->

## Payroll: cases outside the payroll run

Generated from `crates/decuma-lohn/src/nicht_unterstuetzt.rs` and `regelwerk/formulardefinition-lsta-2026-01-01.toml` by `cargo test -p decuma-lohn` (`UPDATE_SNAPSHOTS=1` rewrites the section); the query `payroll.unsupported_cases` and the Lohn page show the same list. An agent never operates the SV-Meldeportal: it may only be filled in by hand (the portal's terms of use); a person types in the prepared reports.

<!-- generated:lohn -->
### Fälle

| Schlüssel | Fall |
|---|---|
| teilmonat | Eintritt oder Austritt im Lauf eines Monats |
| sonstige_bezuege | Einmalzahlungen und andere sonstige Bezüge |
| sachbezuege | Sachbezüge |
| stundenlohn | Stundenlohn und von Monat zu Monat schwankendes Entgelt |
| versorgungsbezuege | Versorgungsbezüge |
| mehrere_beschaeftigungen | Mehrere Beschäftigungen einer Person (auch im Übergangsbereich) |
| freiwillig_privat_versichert | Eine freiwillig oder privat versicherte Angestellte |
| auszubildende | Auszubildende, Werkstudenten, Praktikanten |
| rentner | Altersrentner und Altersteilzeit |
| kurzfristig | Kurzfristige Beschäftigung |
| privathaushalt | Minijob im Privathaushalt |
| minijob_ueberschreitung | Ein Minijob-Monat über der Geringfügigkeitsgrenze |
| minijob_besteuerung | Ein Minijob mit Besteuerung nach den Lohnsteuerabzugsmerkmalen oder mit 20 Prozent, oder eine auf den Arbeitnehmer abgewälzte Pauschsteuer |
| midijob_teilversichert | Ein Entgelt im Übergangsbereich ohne alle Versicherungszweige, in Sachsen oder mit Beitragsabschlägen für Kinder |
| geschaeftsfuehrer_beschaeftigt | Die Umlagen eines Geschäftsführers, der Beschäftigter ist |
| kirchensteuer_sonder | Eine andere Konfession als ev und rk, eine Kappung oder eine Mindestkirchensteuer |
| lohnzahlung_ausserhalb | Eine Lohnzahlung an einem Tag außerhalb des abgerechneten Monats |
| korrektur_vorjahr | Eine Korrektur in einem abgeschlossenen Kalenderjahr |
| aag_erstattung | Der Erstattungsantrag nach dem Aufwendungsausgleichsgesetz |
| uebermittlung_sv | Jede Übermittlung an die Sozialversicherung: die vorbereiteten Meldungen tippt die Person in das SV-Meldeportal |
| elstam_abruf | Der Abruf der ELStAM per Programm: die Person liest sie im amtlichen Portal und trägt sie ein |

### Lohnsteuer-Anmeldung 2026: Kennzahlen, die leer bleiben

| Kennzahl | Zeile und Grund |
|---|---|
| 90 | zu Zeile 22: Zahl der Arbeitnehmer mit BAV-Förderbetrag: BAV-Förderbetrag (§ 100 EStG) wird nicht abgerechnet |
| 92 | Negativer Gesamtbetrag aufgrund Lohnsteuerjahresausgleich: Lohnsteuer-Jahresausgleich durch den Arbeitgeber wird nicht abgerechnet |
| 41 | Summe der pauschalen Lohnsteuer - ohne § 37b EStG -: pauschale Lohnsteuer (§§ 37a, 40 bis 40b EStG) wird nicht abgerechnet |
| 44 | Summe der pauschalen Lohnsteuer nach § 37b EStG: pauschale Lohnsteuer nach § 37b EStG wird nicht abgerechnet |
| 33 | abzüglich Kürzungsbetrag für Besatzungsmitglieder von Handelsschiffen: Kürzungsbetrag für Besatzungsmitglieder von Handelsschiffen wird nicht abgerechnet |
| 45 | abzüglich Förderbetrag zur betrieblichen Altersversorgung nach § 100 EStG (BAV-Förderbetrag): BAV-Förderbetrag (§ 100 EStG) wird nicht abgerechnet |
| 47 | pauschale Kirchensteuer im vereinfachten Verfahren: pauschale Kirchensteuer im vereinfachten Verfahren wird nicht abgerechnet |
| laenderwerte | länderunterschiedliche Werte (Zeilen 28 bis 32): Kirchensteuer weiterer Religionsgemeinschaften und länderunterschiedliche Werte werden nicht abgerechnet |
| 29 | Verrechnung des Erstattungsbetrags erwünscht / Erstattungsbetrag ist abgetreten: Verrechnung oder Abtretung eines Erstattungsbetrags trägst du im Portal ein |
| 26 | Das SEPA-Lastschriftmandat wird ausnahmsweise für diesen Anmeldungszeitraum widerrufen: Widerruf eines SEPA-Lastschriftmandats trägst du im Portal ein |
| 23 | weitere oder abweichende Angaben oder Sachverhalte: Ergänzende Angaben zur Steueranmeldung trägst du im Portal ein |
<!-- /generated:lohn -->

## Annual returns: cases outside the core path

The cases the annual returns (ADR 0043) leave out, how OpenDecuma answers them, and the knowledge base document that would open them.

| Case | What OpenDecuma does | Knowledge base document |
|---|---|---|
| Feststellungserklärung of a partnership outside the core path: PartG, PartG mbB, GmbH & Co. KG; OHG or KG with Einnahmenüberschussrechnung; a change of partners within the year; interest on debt without that for fixed assets above 2,050 euros (§ 4 Abs. 4a EStG); a loss share of a Kommanditist (§ 15a EStG); a payment booked as expense that is to be classed as a Vorabvergütung or Entnahme; Ergänzungsbilanzen (only a result the person entered is taken over); Anlage FB, FE-K, foreign income, gains on disposal; form lines of a year other than 2025 | `feststellungserklaerung.get` computes the core path (GbR, OHG, KG; lines 103 to 106 of Anlage FE-G or 73 to 76 of Anlage FE-S, percentages under § 35 EStG); every case here is `nicht_unterstuetzt` with its next step or a Rückfrage; OHG and KG cannot be created yet (`mandant.create`) | `jahresabschluss/feststellung-gewinnverteilung-personengesellschaft.md` |
| Handelsbilanz differs from the Steuerbilanz | The E-Bilanz of the year is refused with the next step (reconciliation outside); no reconciliation values, no Steuerbilanz of its own | `jahresabschluss/anlagenverzeichnis-und-afa.md` (Handelsbilanz and Steuerbilanz), `jahresabschluss/e-bilanz-taxonomie.md` |
| Permanent establishments in more than one municipality | The Gewerbesteuer return is refused (no Zerlegung); filed by hand and recorded as filed elsewhere | `jahresabschluss/gewerbesteuer-erklaerung.md` |
| Organschaft, foreign income, holdings in partnerships, Zinsschranke above its exemption limit | Not offered: the Körperschaftsteuer schema has the lines of a GmbH without them | `jahresabschluss/koerperschaftsteuer-erklaerung.md` |
| Lines of the official forms other than those of the rule data `abschluss formularzeilen` (with their supplements) | The input sheet shows the value without a line after the form lines (`without_form_lines`); Anlage GK line 82 not in a year with credited Kapitalertragsteuer; GewSt 1 A lines 51 to 56 (full amount or share open); Anlage GK 81 and 84 while ancillary payments are in the booked taxes | `jahresabschluss/koerperschaftsteuer-erklaerung.md`, `jahresabschluss/gewerbesteuer-erklaerung.md` |
| A Konto with a balance without a line of the E-Bilanz mapping (an item without a catch-all position) | The E-Bilanz is refused with the next step "Konto zuordnen" | `jahresabschluss/e-bilanz-kontenzuordnung-und-ergebnisverwendung.md` (rule 6) |
| A balance on an item not allowed in the Steuerbilanz (Aktiva A. I. 1., D., E., Passiva E.) | The E-Bilanz is refused with the next step of a differing Steuerbilanz (another program, recorded as filed elsewhere) | `jahresabschluss/e-bilanz-kontenzuordnung-und-ergebnisverwendung.md` (rule 3) |
