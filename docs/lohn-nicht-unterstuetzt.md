# Lohn: Fälle, die das Produkt nicht abrechnet

Generated from `crates/decuma-lohn/src/nicht_unterstuetzt.rs` and `regelwerk/formulardefinition-lsta-2026-01-01.toml` by `cargo test -p decuma-lohn` (UPDATE_SNAPSHOTS=1 rewrites it); the query `payroll.unsupported_cases` and the Lohn screen show the same list. Each case is refused where it occurs, with a next step; an agent settles it outside the product and does not work around the refusal. An agent never operates the SV-Meldeportal: it may be filled by hand only (Nutzungsbedingungen des Portals); the prepared reports are for a person to type in.

## Fälle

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

## Lohnsteuer-Anmeldung 2026: Kennzahlen, die leer bleiben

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
