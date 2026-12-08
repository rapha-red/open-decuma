---
title: Einkommensteuer
description: "Einer Person nur stellen, was für ihre Einkommensteuererklärung gilt: aus ihrer Lage nennt die Abfrage tax_return.questions die nächste Frage, die Anlagen, Unterlagen und Werbungskosten, jeweils mit Quelle."
---

Eine Einkommensteuererklärung hat viele Abschnitte, und die meisten gelten für eine bestimmte Person nicht. `tax_return.questions` beantwortet, was jeder Client (ein Interview-Bildschirm, ein Gespräch, ein Skript) zuerst klären muss: was diese Person gefragt wird, und in welcher Reihenfolge. Die Abfrage ist deterministisch: dieselbe Lage ergibt immer denselben Plan, aus Regeln der offenen Regeldaten und der Wissensbasis, ohne Modell.

## Die Lage

Die Lage ist ein typisierter Datensatz mit 15 Merkmalen: Haushalt, Einkunftsquellen je Person, Arbeitsort und Berufsgruppe je Dienstverhältnis, Ausbildung, Homeoffice, doppelte Haushaltsführung, Kinder, unterstützte Personen, Gesundheit, Wohnen, Kapital, Vermietung, Vorsorge, Ausland und Ereignisse des Jahres. Sie darf unvollständig sein:

- ein fehlendes Feld oder `null` ist noch nicht geklärt;
- eine leere Liste (`"children": []`) ist ein geklärtes Nein;
- eine Liste mit Einträgen ist ein geklärtes Ja.

Gespeichert wird sie mit `input.set` (kind `situation`, ohne `bezug`; eine je Jahr, eine neue ersetzt die gespeicherte), oder sie wird der Abfrage direkt mitgegeben, ohne sie zu speichern.

```sh
decuma tax_return.questions --payload '{"year": 2025, "situation": {
  "household": { "status": "single" },
  "persons": [{ "income": [{ "kind": "employee", "workplace": "none", "job_group": "construction_site" }] }]
}}'
```

## Der Plan

| Feld | Enthält |
|---|---|
| `next` | Das Merkmal, das als Nächstes zu klären ist, oder keins, wenn alle geklärt sind. Fragen, die Antwort in die Lage schreiben, erneut abfragen. |
| `merkmale` | Merkmal 1 bis 14 mit `applies`, `not_applicable` oder `open`. |
| `forms` | Anlagen und Zeilen, die gelten, je Person. |
| `questions`, `documents` | Was zu fragen ist und welche Unterlagen anzufordern sind. |
| `werbungskosten` | Die Werbungskosten der Berufsgruppe, bei wechselnden Einsatzorten die Reisekosten zuerst. |
| `facts` | Was die Regeln aus der Lage entscheiden (etwa `first_place`, `collection_point`, `mandatory_assessment`). |
| `open` | Punkte, die die Lage offen lässt: eine Rückfrage an die Person, oder ein Thema, das Decuma noch nicht rechnet, mit dem nächsten Schritt. |
| `sections_not_applicable` | Abschnitte des Interviews, die die Lage ausschließt. |

Jeder Eintrag hat `code`, ein `label` im Wortlaut des Formulars, `person` (Index in `persons`), `merkmal`, `source` (das Dokument der Wissensbasis) und `section` (seine Überschrift).

## Der Ablauf

1. `tax_return.questions` mit dem aufrufen, was bekannt ist.
2. `next` fragen. Die Antwort in die Lage schreiben.
3. Wiederholen, bis `next` leer ist; dann die `questions` stellen und die `documents` anfordern.

Wer auf wechselnden Baustellen arbeitet, wird nach Fahrten und Verpflegungsmehraufwand gefragt; wer im Büro mit fester Arbeitsstätte arbeitet, nach Homeoffice und Arbeitsmitteln.

## In der App

Das Interview „Angaben prüfen" speichert die Lage im Schritt Personen. Abschnitte, die die Lage ausschließt, verlassen die Schrittleiste, solange sie keine Angaben enthalten (`tax_return.get`, Feld `hidden_sections`); sie bleiben unter der Leiste aufgeführt und öffnen sich mit einem Klick.

Über REST ist die Abfrage `POST /v1/queries/tax_return.questions`, über MCP das gleichnamige Tool; die SDKs haben sie als generierte Methode. Payload und Ergebnis: [API-Referenz](/docs/referenz/api).
