---
title: CLI
description: "Die decuma-CLI: ein Unterbefehl pro Command und Query, Flags aus dem Payload-Schema, JSON- oder Textausgabe, Dry Run und stabile Exit-Codes für Skripte."
---

Das Binary `decuma` ist Server und Kommandozeilen-Client in einem. Der Client wird aus der Registry erzeugt: ein Unterbefehl pro Command und Query, seine Flags aus dem Payload-Schema. Er spricht nur mit der REST API und funktioniert deshalb gegen jede Instanz, die du erreichst.

## Verbinden

```sh
export DECUMA_URL=https://decuma.example.com   # Standard http://127.0.0.1:8080
export DECUMA_API_KEY=<API-Schlüssel>
decuma mandant.get
```

Das Token kommt aus `DECUMA_API_KEY`, sonst aus einer gespeicherten Datei mit dem API-Schlüssel, sonst aus der Sitzung von `decuma login` (für Commands des Kontos, etwa einen Mandanten anlegen). Gegen eine Installation mit Docker Compose: [Self-Hosting: CLI und MCP](/docs/self-hosting#cli-und-mcp-gegen-eine-compose-installation).

## Aufrufe

```sh
decuma journal.list --per-page 5 --text miete
decuma buchung.storno --payload '{"buchung_id": "..."}' --rationale "Doppelt gebucht"
decuma buchung.post --payload-file buchung.json --dry-run
decuma file.store --media-type application/pdf --content @rechnung.pdf
decuma download <hash> --to kopie.pdf
```

- Jedes Payload-Feld ist ein Flag; `--payload` oder `--payload-file` nehmen den ganzen Payload als JSON. Ein Base64-Feld nimmt `@PFAD`.
- `--rationale` wird im Command-Log gespeichert; `--dry-run` führt Prüfungen und Handler aus und rollt dann zurück; `--idempotency-key` führt einen Command einmal aus.
- `--output json` für Skripte, `text` für Menschen (Standard am Terminal). Eine Query mit `--format csv`, `xlsx` oder `pdf` schreibt die Datei nach `--out`.
- `decuma <command> --help` listet jedes Feld mit seinen erlaubten Werten, verschachtelten Feldern und welche Pflicht sind.

## Exit-Codes

0 ok, 1 Fehler, 2 Aufruf, 3 Validierung, 4 nicht angemeldet, 5 nicht erlaubt, 6 braucht einen Menschen, 7 unbekannter Command, 8 Idempotenz-Konflikt, 9 nicht gefunden, 10 Konflikt, 11 zweiter Faktor nötig, 12 beschäftigt (erneut versuchen). Eine Ablehnung gibt ihr `detail` und den nächsten Schritt aus.

Jeder Unterbefehl mit seiner vollständigen Hilfe: [CLI-Befehle](/docs/referenz/cli).
