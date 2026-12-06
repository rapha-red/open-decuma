---
title: MCP
description: "Eine KI-App oder einen Agent über MCP mit OpenDecuma verbinden: decuma mcp über stdio, oder Streamable HTTP unter /mcp mit API-Schlüssel oder OAuth, mit denselben Regeln wie jede andere Oberfläche."
---

Der MCP-Server bietet jeden Command und jede Query, die ein Agent aufrufen darf, als Tool an, aus derselben Registry erzeugt wie REST API und CLI. Jeder Aufruf geht durch denselben Executor, sodass Freigaberichtlinie, Rechte des Schlüssels und Ablehnungen dieselben sind wie über REST.

## Verbinden

**Lokal, über stdio.** Ein MCP-Client startet `decuma mcp` mit `DECUMA_URL` und `DECUMA_API_KEY` in seiner Umgebung:

```json
{ "mcpServers": { "decuma": { "command": "decuma", "args": ["mcp"],
  "env": { "DECUMA_URL": "https://decuma.example.com", "DECUMA_API_KEY": "<API-Schlüssel>" } } } }
```

**Entfernt, über Streamable HTTP.** Mit `DECUMA_MCP=an` (oder `oauth`) antwortet der Server unter `<DECUMA_PUBLIC_URL>/mcp`. Ein Client sendet `Authorization: Bearer <API-Schlüssel>`; mit `DECUMA_MCP=oauth` braucht eine KI-App nur die Adresse, und die Person meldet sich an, wählt einen Mandanten und bestätigt, was die App darf. Details: [Self-Hosting: entferntes MCP](/docs/self-hosting#remote-mcp-über-https-ki-apps-mit-eigenen-connectors).

Den Schlüssel legt eine Person mit dem zweiten Faktor an, für einen Mandanten, mit den Freigabeklassen, die der Agent braucht; jedes Schreiben des Agents wird mit dem Schlüssel als Akteur protokolliert.

## Tools

- Der Name eines Tools ist der Command mit `_` statt `.` (`buchung_record`); sein Titel ist der Command (`buchung.record`).
- Argumente: `payload`; ein Command verlangt außerdem `rationale` (im Command-Log gespeichert) und nimmt `dry_run`, `origin` und `idempotency_key` (eine Wiederholung mit demselben Schlüssel und derselben Payload gibt das erste Ergebnis zurück und führt nichts erneut aus; [Idempotenz](/docs/entwickler/sdks#idempotenz)).
- `readOnlyHint` markiert Queries; `_meta.approval_class` nennt die Freigabeklasse, die ein Command braucht.
- Commands, die nur eine Person ausführen darf (die Freigabe einer Meldung), werden nicht angeboten, und ein Aufruf, der den zweiten Faktor braucht, antwortet `needs_human`.
- `/mcp?areas=belege,bank` listet eine kleinere Auswahl (Bereiche: core, belege, bank, books, reports, assets, sales, filings, year_end, payroll, company, administration); sie ändert die Liste, nicht die Rechte.

## Kontext des Mandanten

`mandant.get` (Tool `mandant_get`) liefert `context`: was der Mandant tut, in den Worten des Inhabers (Branche, typische Lieferanten und Kunden; bei einem Haushalt Beruf und Situation der Person), oder null. Lies ihn, bevor du einen Beleg beurteilst. Gesetzt wird er mit `master_data.set` (`context`, bis 1000 Zeichen, ein leerer Text löscht ihn) oder in der App unter Konto > Unternehmen; er ist steuerlich ohne Bedeutung und braucht nie eine Begründung.

Jedes Tool mit seinen Payload-Feldern: [MCP-Tools](/docs/referenz/mcp).
