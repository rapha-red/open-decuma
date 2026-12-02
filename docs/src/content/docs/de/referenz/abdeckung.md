---
title: Abdeckung
description: "Was OpenDecuma rechnet, meldet und abrechnet, und welche Sonderfälle der Umsatzsteuer-Voranmeldung, des Lohns und der Jahreserklärungen du außerhalb erledigst."
---

Was OpenDecuma rechnet, meldet und abrechnet, und welche Sonderfälle du außerhalb erledigst. OpenDecuma rechnet keinen Fall stillschweigend: ein Sonderfall von dieser Seite wird dort, wo er auftritt, mit dem nächsten Schritt abgelehnt, angekündigt oder gar nicht erst angeboten. Ein Agent erledigt ihn außerhalb des Produkts und umgeht die Ablehnung nicht.

## Was OpenDecuma abdeckt

| Bereich | Umfang |
|---|---|
| Buchhaltung | Journal mit SKR03 und SKR04, Belege, Bankimport (camt.053, MT940, CSV) und Abgleich, Kassenbuch, Fremdwährung, Regeln, Rechnungen mit E-Rechnung (XRechnung, ZUGFeRD), Mahnungen, Fixkosten |
| Umsatzsteuer | Umsatzsteuer-Voranmeldung, Zusammenfassende Meldung, Umsatzsteuererklärung |
| Lohn | Monatliche Lohnabrechnung, Lohnsteuer-Anmeldung, vorbereitete Meldungen zur Sozialversicherung |
| Jahresabschluss | Jahresabschluss, E-Bilanz-Daten, Körperschaftsteuer- und Gewerbesteuererklärung, Feststellungserklärung (Kernpfad), DATEV-Export, Daten für die Betriebsprüfung |

Jede Meldung wird aus den Buchungen berechnet und erst nach deiner Freigabe genau der gezeigten Werte übermittelt.

## Umsatzsteuer-Voranmeldung 2026: Zeilen, die du im Portal einträgst

Erzeugt aus `regelwerk/formulardefinition-ustva-2026-01-01.toml` von `crates/decuma-meldung/tests/ustva2026.rs` (`UPDATE_SNAPSHOTS=1` schreibt den Abschnitt neu). Eine Meldung mit Buchungen auf diesen Zeilen berechnet OpenDecuma nicht; die Angaben der Person trägst du im Portal ein.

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

## Lohn: Fälle außerhalb der Abrechnung

Erzeugt aus `crates/decuma-lohn/src/nicht_unterstuetzt.rs` und `regelwerk/formulardefinition-lsta-2026-01-01.toml` von `cargo test -p decuma-lohn` (`UPDATE_SNAPSHOTS=1` schreibt den Abschnitt neu); die Abfrage `payroll.unsupported_cases` und die Seite Lohn zeigen dieselbe Liste. Ein Agent bedient das SV-Meldeportal nie: es darf nur von Hand ausgefüllt werden (Nutzungsbedingungen des Portals); die vorbereiteten Meldungen tippt eine Person ein.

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

## Jahreserklärungen: Fälle außerhalb des Kernpfads

Die Fälle, die die Jahreserklärungen (ADR 0043) auslassen, wie OpenDecuma darauf antwortet, und das Dokument der Wissensbasis, das sie öffnen würde.

| Fall | Was OpenDecuma tut | Dokument der Wissensbasis |
|---|---|---|
| Feststellungserklärung einer Personengesellschaft außerhalb des Kernpfads: PartG, PartG mbB, GmbH & Co. KG; OHG oder KG mit Einnahmenüberschussrechnung; ein Wechsel der Gesellschafter im Jahr; Schuldzinsen ohne die für Anlagevermögen über 2.050 Euro (§ 4 Abs. 4a EStG); ein Verlustanteil eines Kommanditisten (§ 15a EStG); eine als Aufwand gebuchte Zahlung, die als Vorabvergütung oder Entnahme einzuordnen ist; Ergänzungsbilanzen (nur ein von der Person eingetragenes Ergebnis wird übernommen); Anlage FB, FE-K, ausländische Einkünfte, Veräußerungsgewinne; Formularzeilen eines anderen Jahres als 2025 | `feststellungserklaerung.get` berechnet den Kernpfad (GbR, OHG, KG; Zeilen 103 bis 106 der Anlage FE-G oder 73 bis 76 der Anlage FE-S, Prozentsätze nach § 35 EStG); jeder Fall hier ist `nicht_unterstuetzt` mit seinem nächsten Schritt oder einer Rückfrage; OHG und KG lassen sich noch nicht anlegen (`mandant.create`) | `jahresabschluss/feststellung-gewinnverteilung-personengesellschaft.md` |
| Handelsbilanz weicht von der Steuerbilanz ab | Die E-Bilanz des Jahres wird mit dem nächsten Schritt abgelehnt (Überleitung außerhalb); keine Überleitungswerte, keine eigene Steuerbilanz | `jahresabschluss/anlagenverzeichnis-und-afa.md` (Handelsbilanz und Steuerbilanz), `jahresabschluss/e-bilanz-taxonomie.md` |
| Betriebsstätten in mehr als einer Gemeinde | Die Gewerbesteuererklärung wird abgelehnt (keine Zerlegung); von Hand abgegeben und als anderswo abgegeben erfasst | `jahresabschluss/gewerbesteuer-erklaerung.md` |
| Organschaft, ausländische Einkünfte, Beteiligungen an Personengesellschaften, Zinsschranke über ihrer Freigrenze | Nicht angeboten: das Schema der Körperschaftsteuer hat die Zeilen einer GmbH ohne sie | `jahresabschluss/koerperschaftsteuer-erklaerung.md` |
| Zeilen der amtlichen Vordrucke außer denen der Regeldaten `abschluss formularzeilen` (mit ihren Nachträgen) | Der Eingabebogen zeigt den Wert ohne Zeile nach den Formularzeilen (`without_form_lines`); Anlage GK Zeile 82 nicht in einem Jahr mit angerechneter Kapitalertragsteuer; GewSt 1 A Zeilen 51 bis 56 (voller Betrag oder Anteil offen); Anlage GK 81 und 84, solange Nebenleistungen in den gebuchten Steuern stehen | `jahresabschluss/koerperschaftsteuer-erklaerung.md`, `jahresabschluss/gewerbesteuer-erklaerung.md` |
| Ein Konto mit Saldo ohne Zeile der E-Bilanz-Zuordnung (ein Posten ohne Auffangposition) | Die E-Bilanz wird mit dem nächsten Schritt „Konto zuordnen" abgelehnt | `jahresabschluss/e-bilanz-kontenzuordnung-und-ergebnisverwendung.md` (Regel 6) |
| Ein Saldo auf einem Posten, der in der Steuerbilanz nicht zulässig ist (Aktiva A. I. 1., D., E., Passiva E.) | Die E-Bilanz wird mit dem nächsten Schritt einer abweichenden Steuerbilanz abgelehnt (anderes Programm, als anderswo abgegeben erfasst) | `jahresabschluss/e-bilanz-kontenzuordnung-und-ergebnisverwendung.md` (Regel 3) |
