---
title: Architektur
description: "Wie OpenDecuma gebaut ist: ein Command-Layer unter Web-App, REST API, CLI, MCP und SDKs, ein Rust-Binary auf PostgreSQL, und die gehashten Formate von Command-Log und Meldungsstand."
---

![Web-App, REST API, CLI, MCP und SDKs über einem Command-Layer](../../../../../assets/architecture-de-light.png)

Jede Fähigkeit ist ein Command (eine Änderung) oder eine Query (ein Lesen) in einer Registry. Web-App, REST API, CLI, MCP-Server und SDKs sind Oberflächen dieser Registry: Sie werden daraus erzeugt oder rufen sie auf, und keine kann etwas, das die anderen nicht können. Jeder Command durchläuft dieselben Prüfungen (Payload, Rechte, Freigabeklasse und Freigaberichtlinie, zweiter Faktor, wo nötig), läuft in einer Datenbanktransaktion und wird mit Akteur und Begründung ins Command-Log geschrieben; seine Events gehen über die Outbox hinaus (Webhooks, `event.poll`, Consumer eines Builds).

Eine Installation ist ein Binary, `decuma`, mit eingebetteter Web-App und den Regeldaten, eine PostgreSQL-Datenbank mit Row-Level-Security pro Mandant, und eine Belegablage (ein Verzeichnis oder ein S3-kompatibler Bucket).

| Pfad | Enthält |
|---|---|
| `crates/` | Den Rust-Workspace: `decuma-core` (Geld, IDs, Uhr), `decuma-commands` (der Command-Layer), `decuma-store` (PostgreSQL, Migrationen, Isolations-Suite), ein Crate pro Fachbereich, `decuma-api`, `decuma-cli` und `decuma-mcp` (die Oberflächen), `decuma-server` (das Binary `decuma`) |
| `app/` | Die Web-App (Svelte), im Binary eingebettet |
| `openapi/`, `sdk/` | Das OpenAPI-Dokument und die [SDKs](/docs/entwickler/sdks) (Python, TypeScript, Rust), Apache-2.0 |
| `regelwerk/` | Regeldaten (Kontenrahmen, Steuerschlüssel, Formulardefinitionen, Fristen), jeder Eintrag mit seiner Primärquelle |
| `docs/` | Diese Docs und die Entscheidungen (ADRs) |

Was die offene Schicht absichtlich weglässt und wie du es selbst ergänzt: [Ports und Hooks](/docs/entwickler/ports-hooks). Wie Ergebnisse geprüft werden: [Verifikation](/docs/entwickler/verifikation).

## Format des Command-Logs, Version 1

Jeder Mandant hat eine Kette von Command-Log-Einträgen; jedes Konto hat eine Kette desselben Formats für die Commands ohne Mandant (Registrierung, Anmeldung, einen Mandanten anlegen). Ein Dritter kann eine exportierte Kette mit `scripts/verify_chain.py` prüfen, das keinen Produktcode verwendet.

### Eintragsobjekt

Jeder Eintrag wird als dieses JSON-Objekt gehasht:

| Schlüssel | Wert |
|---|---|
| `v` | `1`, die Formatversion |
| `mandant_id` oder `account_id` | die UUID des Eigentümers der Kette, klein geschrieben mit Bindestrichen |
| `seq` | Folgenummer, Ganzzahl, ab 1 ohne Lücken |
| `at` | Instanzzeit des Commands, RFC 3339 in UTC mit genau sechs Nachkommastellen und `Z` (`2026-01-10T09:00:00.000000Z`) |
| `actor` | Objekt mit `kind` (`human`, `api_schluessel`, `regel`, `agent`, `system`) und der ID (`account_id` für einen Menschen, `name` für die Installation selbst, sonst `id`) |
| `command` | der stabile Name des Commands |
| `payload` | der Payload als JSON, jedes geheime Feld durch den String `[secret]` ersetzt |
| `result` | das Ergebnis als JSON, geheime Felder genauso ersetzt |
| `freigabeklasse` | `ledger_write`, `filing`, `money`, `external_communication`, `bulk_correction`, `submission`, `administration`, oder `null` (Exporte und Commands von Personen) |
| `begruendung` | String oder `null` |
| `prev` | der Hash des vorigen Eintrags in Hex, klein geschrieben; 64 Nullen für den ersten Eintrag |
| `origin` | nur, wenn der Aufrufer einen gesetzt hat: `{kind, id, display_name}` (Strings), wer oder was über seinen Akteur hinaus hinter dem Aufruf steht (eine Automatisierung, eine Integration); ein Eintrag ohne origin hat keinen Schlüssel `origin`, sein Hash ist also derselbe wie vor dem Schlüssel |
| `batch_id` | nur für ein Element eines Batches (`command.batch`, ADR 0056) und was darin lief: die UUID, die alle Elemente dieses Batches teilen; ohne gibt es keinen Schlüssel, wie bei `origin` |

Beträge sind Strings (`"100.00"`), nie JSON-Zahlen mit Nachkommastellen. Der Idempotenz-Schlüssel wird neben dem Eintrag gespeichert und nicht gehasht, mit `payload_hash`: SHA-256 über den Schlüssel, ein Null-Byte und das kanonische JSON des ungeschwärzten Payloads, mit dem eine Wiederholung des Schlüssels verglichen wird (ein anderes geheimes Feld unter demselben Schlüssel ist ein Konflikt).

### Hash

`hash = SHA-256(JCS(entry))`, wobei JCS das JSON Canonicalization Scheme von RFC 8785 ist (Schlüssel sortiert, kein Leerraum, UTF-8). Die gespeicherten `hash` und `prev_hash` sind die rohen 32 Bytes; Exporte geben sie in Hex.

### Prüfung

Geh die Einträge in der Reihenfolge von `seq` durch. Der erste Eintrag, dessen `seq` nicht der vorige plus eins ist, ist eine **Lücke**; dessen `prev` nicht der Hash des vorigen Eintrags ist, ein **Vorgänger**-Fehler; dessen neu berechneter Hash vom gespeicherten abweicht, ein **Inhalts**-Fehler. Die Query `history.check` (und `account.history.check` für ein Konto) meldet den ersten Fehler mit seiner Folgenummer.

## Format des Meldungsstands, Version 1

Eine Freigabe bindet eine Person an einen Meldungsstand: alles, was übermittelt würde, und nichts sonst. Sein Hash ist, was die Freigabe speichert und was jede Übermittlung vergleicht (ADR 0009, ADR 0025). Ein Dritter kann ihn mit `scripts/verify_meldungsstand.py` nachrechnen, das keinen Produktcode verwendet.

### Objekt

| Schlüssel | Wert |
|---|---|
| `v` | `1`, die Formatversion |
| `meldungsart` | `umsatzsteuer_voranmeldung` |
| `formular` | `{kennung, gueltig_ab}`: die Version der Formulardefinition, `gueltig_ab` als `YYYY-MM-DD` |
| `steuernummer` | die Steuernummer des Mandanten wie eingegeben, oder `null` |
| `zeitraum` | `2026-12` für einen Monat, `2026-Q4` für ein Quartal |
| `version` | Ganzzahl, 1 für die erste Meldung des Zeitraums, dann eins mehr pro übermittelter Version |
| `werte` | Objekt vom Feldschlüssel der Formulardefinition (`81`, `z13.steuer`, `83`) zum gemeldeten Wert als String: die Felder mit einem Wert und immer `83`; in einer Berichtigung auch eine Kennzahl der berichtigten Version, die jetzt null ist, mit `0` |
| `declarant` | nur, wo die Installation einen elektronischen Weg hat: `{name, street, postal_code, city, steuernummer (13 Ziffern), recipient: {number, name}}`, jedes ein String oder `null`; eine Änderung macht die Freigabe ungültig |

Werte: volle Euro ohne Nachkommastellen für eine Bemessungsgrundlage (`"20700"`), zwei Nachkommastellen für jeden anderen Betrag (`"3933.00"`, `"-76.00"`), `"1"` für Kennzahl 10 einer Berichtigung. Nur Felder mit einem Wert sind vorhanden, und die Pflichtfelder immer (Kennzahl 83, `"0.00"`, wenn nichts geschuldet wird). Eine Korrektur im Journal, die jeden Wert unverändert lässt, lässt das Objekt, und damit den Hash, unverändert.

### Hash

`hash = SHA-256(JCS(object))`, wobei JCS das JSON Canonicalization Scheme von RFC 8785 ist (Schlüssel sortiert, kein Leerraum, UTF-8), wie beim Command-Log (oben). Der gespeicherte Hash sind die rohen 32 Bytes; Queries und Exporte geben ihn in Hex, klein geschrieben (`stand_hash`, `hash`).

### Prüfung

`python3 scripts/verify_meldungsstand.py < stand.json` gibt den Hex-Hash des Objekts auf der Standardeingabe aus; mit `--hash <hex>` endet es mit 1, wenn sie abweichen. Der Export enthält jede Freigabe (`tabellen/meldung_freigabe.json`, Spalten `stand` und `hash`) und jede Übermittlung (`tabellen/uebermittlung.json`).

### Einkommensteuererklärung (ADR 0037)

Dasselbe Objekt und derselbe Hash mit `meldungsart` `einkommensteuer`, `formular` `{kennung: "est", gueltig_ab: "2025-01-01"}`, `zeitraum` das Veranlagungsjahr (`"2025"`), `version` `1`, und einem Schlüssel mehr: `personen`, `["a"]` für eine Person oder einen Ehegatten bei Einzelveranlagung (`["b"]` für den zweiten), `["a", "b"]` für eine Zusammenveranlagung. `werte` ordnet den Schlüssel eines Formularwerts (`<anlage>[.<a|b>][.<objekt>].<z<zeile> or name>`, zum Beispiel `n.a.z5`, `v.1.z85`, `g.a.z51.messbetrag`, `kind.kinderbetreuung`) dem Wert zu, wie er in Mein ELSTER eingegeben wird: eine Dezimalzahl mit Punkt ohne nachgestellte Nullen (`"60000"`, `"16.5"`), ein Datum `YYYY-MM-DD`, oder ein Text. Die berechnete Steuer ist nicht Teil des Objekts.

### Lohnsteuer-Anmeldung (ADR 0040)

Dasselbe Objekt und derselbe Hash mit `meldungsart` `lohnsteuer_anmeldung`, `formular` `{kennung: "lsta", gueltig_ab: "2026-01-01"}`, `zeitraum` der Anmeldungszeitraum (`"2026-01"`, `"2026-Q2"`, `"2026"`), und einem Schlüssel mehr: `betrieb`, die ID des Betriebs. `werte` ordnet jede Kennzahl, die das Produkt füllt (`86`, `42`, `48`, `49`, `61`, `62`, `83`), ihrem Wert zu, immer vorhanden: zwei Nachkommastellen für einen Betrag (`"2083.91"`, `"0.00"`), eine ganze Zahl für Kennzahl 86 (`"2"`); eine Berichtigung (`version` 2 oder mehr) ergänzt `"10": "1"`.
