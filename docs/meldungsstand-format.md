# Meldungsstand format, version 1

A Freigabe binds a person to one Meldungsstand: everything that would be transmitted, and nothing else. Its hash is what the Freigabe stores and what every Übermittlung compares (ADR 0009, ADR 0025). A third party can recompute it with `scripts/verify_meldungsstand.py`, which does not use the product code.

## Object

| Key | Value |
|---|---|
| `v` | `1`, the format version |
| `meldungsart` | `umsatzsteuer_voranmeldung` |
| `formular` | `{kennung, gueltig_ab}`: the Formulardefinition version, `gueltig_ab` as `YYYY-MM-DD` |
| `steuernummer` | the Steuernummer of the Mandant as entered, or `null` |
| `zeitraum` | `2026-12` for a month, `2026-Q4` for a quarter |
| `version` | integer, 1 for the first Meldung of the period, then one more per transmitted version |
| `werte` | object from the field key of the Formulardefinition (`81`, `z13.steuer`, `83`) to the reported value as a string: the fields with a value and `83` always; in a Berichtigung also a Kennzahl of the corrected version that is now zero, with `0` |
| `declarant` | only where the installation has an electronic way: `{name, street, postal_code, city, steuernummer (13 digits), recipient: {number, name}}`, each a string or `null`; a change voids the Freigabe |

Values: full euros without decimals for a Bemessungsgrundlage (`"20700"`), two decimals for every other amount (`"3933.00"`, `"-76.00"`), `"1"` for Kennzahl 10 of a Berichtigung. Only fields with a value are present, and the required ones always (Kennzahl 83, `"0.00"` when nothing is owed). A Korrektur in the Journal that leaves every value unchanged leaves the object, and so the hash, unchanged.

## Hash

`hash = SHA-256(JCS(object))`, where JCS is the JSON Canonicalization Scheme of RFC 8785 (keys sorted, no whitespace, UTF-8), as for the Command-Log (`command-log-format.md`). The stored hash is the raw 32 bytes; queries and exports give it in lower-case hex (`stand_hash`, `hash`).

## Verification

`python3 scripts/verify_meldungsstand.py < stand.json` prints the hex hash of the object on standard input; with `--hash <hex>` it exits 1 when they differ. The export contains every Freigabe (`tabellen/meldung_freigabe.json`, columns `stand` and `hash`) and every Übermittlung (`tabellen/uebermittlung.json`).

## Einkommensteuererklärung (ADR 0037)

The same object and hash with `meldungsart` `einkommensteuer`, `formular` `{kennung: "est", gueltig_ab: "2025-01-01"}`, `zeitraum` the Veranlagungsjahr (`"2025"`), `version` `1`, and one key more: `personen`, `["a"]` for one Person or one spouse under Einzelveranlagung (`["b"]` for the second), `["a", "b"]` for a Zusammenveranlagung. `werte` maps the key of a form value (`<anlage>[.<a|b>][.<objekt>].<z<zeile> or name>`, for example `n.a.z5`, `v.1.z85`, `g.a.z51.messbetrag`, `kind.kinderbetreuung`) to the value as entered in Mein ELSTER: a decimal with a point and no trailing zeros (`"60000"`, `"16.5"`), a date `YYYY-MM-DD`, or a text. The computed tax is not part of the object.

## Lohnsteuer-Anmeldung (ADR 0040)

The same object and hash with `meldungsart` `lohnsteuer_anmeldung`, `formular` `{kennung: "lsta", gueltig_ab: "2026-01-01"}`, `zeitraum` the Anmeldungszeitraum (`"2026-01"`, `"2026-Q2"`, `"2026"`), and one key more: `betrieb`, the id of the Betrieb. `werte` maps every Kennzahl the product fills (`86`, `42`, `48`, `49`, `61`, `62`, `83`) to its value, always present: two decimals for an amount (`"2083.91"`, `"0.00"`), a whole number for Kennzahl 86 (`"2"`); a Berichtigung (`version` 2 or more) adds `"10": "1"`.
