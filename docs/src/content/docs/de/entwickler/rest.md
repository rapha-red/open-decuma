---
title: REST API
description: "Die REST API von OpenDecuma: eine POST-Route pro Command und Query, API-Schlüssel oder Sitzung, Header, Ablehnungen als problem+json, Warnungen, Idempotenz, Dry Run und Listen-Queries."
---

Jeder Command und jede Query der Registry ist eine Route: `POST /v1/commands/{name}` ändert etwas, `POST /v1/queries/{name}` liest. Der Body ist `{"payload": {...}}`; ein Command nimmt außerdem `rationale` (im Command-Log gespeichert) und, wo angeboten, `dry_run: true` (die Prüfungen und der Handler laufen, dann wird alles zurückgerollt: nichts wird behalten, protokolliert oder gesendet). Die Instanz liefert ihr OpenAPI-3.1-Dokument unter `/v1/openapi.json`; jede Operation steht in der [API-Referenz](/docs/referenz/api).

## Erster Aufruf

`decuma dev --seed muster-gmbh` (siehe [Demo-Instanz](/docs/start/demo)) gibt `address` und `api-key` aus:

```sh
export DECUMA_URL=http://127.0.0.1:<port> DECUMA_API_KEY=<api-key>
curl -s -X POST "$DECUMA_URL/v1/queries/journal.list" \
  -H "Authorization: Bearer $DECUMA_API_KEY" -H 'Content-Type: application/json' \
  -d '{"payload": {"pro_seite": 5}}'
```

Ein API-Schlüssel ist an seinen Mandanten gebunden und trägt eine Freigabeklasse; was er ohne Person darf, legt die Freigaberichtlinie fest. Die Freigabe einer Meldung, einer Jahreserklärung oder einer Zahlung gibt eine Person in der Web-App, nie ein Schlüssel. Die SDKs kapseln diese Routen: [SDKs](/docs/entwickler/sdks).

Die Abschnitte unten sind, worauf die Web-App sich verlässt; sie ist ein Client dieser API und sonst nichts. Jeder Command und jede Query nach Fachbereich, mit Payload und Ergebnis: [App-Vertrag](/docs/entwickler/app-vertrag).

## Transport

- `POST /v1/commands/{name}` und `POST /v1/queries/{name}`, Body `{"payload": {...}}` (`rationale` optional).
- Jede Anfrage der App trägt `X-Decuma-Client: web`. Das Sitzungs-Cookie wird nur zusammen mit diesem Header angenommen, sodass eine fremde Seite keinen Command auslösen kann (eine Anfrage ohne ihn ist `not_authenticated`).
- `Accept-Language: de` oder `en`: die Sprache, die die App zeigt. Sie wählt die Sprache von `detail`, `next_step`, dem `text` von Warnungen, den Texten der Bereitschaft und ausgehender Mail. Ohne sie gilt die gespeicherte `sprache` des Kontos, dann Englisch.
- `Decuma-Mandant: <uuid>` bei jedem Aufruf mit Geltungsbereich Mandant (Geltungsbereich "Mandant" im [App-Vertrag](/docs/entwickler/app-vertrag)).
- Sitzung: Ein erfolgreiches `session.sign_in` mit `X-Decuma-Client: web` setzt das Cookie `decuma_sitzung` (HttpOnly, SameSite=Lax, Path=/, Secure außer unter `decuma dev`, Max-Age bis `ends_at_latest`, dem spätesten Ende der Sitzung; der Server beendet sie früher nach 30 Tagen ohne Nutzung) und lässt `token` im Body weg. `session.sign_out`, `session.end_all`, `account.delete` und `account.reset_password` löschen es.
- Ein wiederholter `Idempotency-Key` mit demselben Payload gibt das erste Ergebnis unverändert zurück und führt nichts aus, dazu die Warnung `dublette` ("diese Anfrage kam schon einmal"), außer das erste Ergebnis trägt eine. Der Zugriff wird zuerst geprüft; ein gezähltes Limit der Installation (`Policy::limit`, ADR 0054) lehnt die Wiederholung nicht ab.
- Eine Ablehnung ist `application/problem+json`: `{type, title, status, code, detail, next_step, next_command}`; `next_command` ist der Command, den der englische nächste Schritt nennt (null, wenn er keinen nennt), in jeder Sprache gleich, für einen Agent. Codes und Status: `validation` 422, `not_authenticated` 401, `not_allowed` und `needs_human` 403, `unknown_command` und `not_found` 404, `idempotency_conflict` und `conflict` 409, `internal` 500. Die App zeigt `detail` und `next_step`, wie sie ankommen.
- Ein erfolgreicher Command oder eine Query kann `warnings: [{code, text, next_command?}]` im Ergebnisobjekt tragen (ein Ergebnis, das kein Objekt ist, kommt als `{result, warnings}`); `next_command` ist der Command oder die Query, die der englische Text nennt, in jeder Sprache gleich, für einen Agent; der deutsche Text wird von Menschen gelesen und nennt keinen Command und kein Feld. Ein Mechanismus des Executors ergänzt sie für jeden Command und jede Query auf REST, MCP und CLI (eine Warnung, die ein Ergebnis schon als Feld trägt, wird nicht wiederholt). Die App zeigt sie mit einer Komponente (`Warnungen`); der Screen Fristen zeigt `annual_return_question` als Hinweis mit einem Link zu Steuern > Einstellungen.

## Routen neben der Registry

| Route | Zweck |
|---|---|
| `GET /` und statische Dateien | die eingebettete App (`app/dist`); `Content-Security-Policy: default-src 'self'; img-src 'self' data: blob:; frame-src 'self' blob:; style-src 'self' 'unsafe-inline'; frame-ancestors 'none'; base-uri 'none'`; Dateien unter `assets/` werden als unveränderlich gecacht, alles andere `no-cache`; ohne Build der App ist `/` ein einzeiliger Platzhalter |
| `GET /bank/callback` | die App (`index.html`), wohin eine Bank den Kontoinhaber mit `state` und `code` oder `error` zurückschickt (ADR 0058). Die App liest die Query einmal, entfernt sie aus der Adresse (`history.replaceState`), zeigt oder protokolliert sie nie und ruft `bank_connection.complete` auf |
| `GET /health` | `{status, time}` |
| `GET /v1/openapi.json` | das OpenAPI-Dokument dieser Instanz |
| `GET /v1/files/{ref}` | Download einer Dateireferenz (`download_url` von `mandant.export`). Dieselben Zugangsdaten und Header wie eine Query des Mandanten (`X-Decuma-Client: web`, das Cookie, `Decuma-Mandant`); die App holt sie und speichert den Blob. An die Sitzung oder den Schlüssel gebunden, der sie angefragt hat; läuft zu `gueltig_bis` ab. |
| `POST /v1/files` und `GET /v1/files/{hash}` | Upload und Download der Datei eines Belegs ([Books 1](/docs/entwickler/app-vertrag#books-1)); beide stehen im OpenAPI-Dokument. CLI: ein Base64-Feld (`contentEncoding: base64`) nimmt `@PFAD`, `decuma download <hash oder ref> --to <pfad>` lädt herunter |
| `GET /dev/post` | nur `decuma dev`: der Mail-Sammler, `[{an, betreff, text, link}]`, älteste zuerst |
| `PUT /dev/clock` | nur `decuma dev`: `{time}` stellt die Uhr der Instanz |

## Listen-Queries

`mandant.list`, `api_key.list` und `session.list` nehmen ein Parameterschema (`Listenabfrage`) und antworten in einer Form (`Liste`):

- Payload, jedes Feld optional: `text` (Teilstring, ohne Groß- und Kleinschreibung, über die Textspalten der Liste), `von` und `bis` (Daten `YYYY-MM-DD`, einschließlich, über die Datumsspalte der Liste), `filter` (`{spalte: [werte]}`, die kategorialen Spalten der Liste), `sortierung` (`spalte` aufsteigend oder `-spalte` absteigend), `seite` (ab 1, Standard 1), `pro_seite` (Standard 50, höchstens 500), `format` (`json` Standard, oder `csv`).
- Ergebnis: `{zeilen: [...], gesamt, alle, seite, pro_seite, csv}`: `zeilen` ist die Seite, `gesamt` die Zahl der Zeilen nach den Filtern, `alle` davor ("n von m"), `csv` mit `format: "csv"` jede gefilterte Zeile in sortierter Reihenfolge als CSV-Text (sonst null). Eine technische Liste lehnt `csv` mit `validation` ab.

| Liste | Text | Datum | kategorial | sortierbar | CSV |
|---|---|---|---|---|---|
| `mandant.list` | `anzeigename` | `erstellt_am` | `mandantenart` | `anzeigename`, `mandantenart`, `erstellt_am` | ja |
| `api_key.list` | `bezeichnung` | `erstellt_am` | `status` (`aktiv`, `widerrufen`, `abgelaufen`) | `bezeichnung`, `erstellt_am`, `gueltig_bis` | nein |
| `session.list` | `adresse` | `erstellt_am` | | `erstellt_am`, `laeuft_ab_am` | nein |
