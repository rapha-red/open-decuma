---
title: Belege
description: "Belege in OpenDecuma bringen, einlesen lassen und als Buchungen erfassen: Upload, E-Mail, eingehender Webhook, E-Rechnung, Korrekturen und Eigenbelege."
---

Ein Beleg ist der Nachweis hinter einer Buchung: eine Rechnung, eine Quittung, eine E-Rechnung. In OpenDecuma kommt jeder Beleg als Vorgang in den Eingang, wird eingelesen und zu einer ausgeglichenen Buchung erfasst. Die Originaldatei bleibt unverändert in der Belegablage.

## Wege hinein

| Weg | Wie |
|---|---|
| Web-App | Hochladen oder fotografieren; ein Foto wird vor dem Einlesen begradigt, zugeschnitten und gegen die Qualitätsgrenzen geprüft |
| E-Mail | Eine Mail-Adresse des Mandanten empfängt Belege als Anhänge ([Self-Hosting: Belege per E-Mail](/docs/self-hosting#belege-per-e-mail)) |
| Eingehender Webhook | `inbox_webhook.create` gibt eine URL und ein Secret (einmal gezeigt), über die ein anderes System Dateien liefert |
| API, CLI, MCP | `file.store` speichert die Datei und gibt ihren SHA-256 zurück; `beleg.deliver` legt eine oder mehrere gespeicherte Dateien als einen Beleg in den Eingang |

```sh
decuma file.store --media-type application/pdf --content @rechnung.pdf   # gibt den Hash aus
decuma beleg.deliver --payload '{"pages": ["<hash>"]}'
```

`beleg.deliver` prüft Dubletten nach Datei und Inhalt, eröffnet einen Vorgang und liest ihn ein: eine E-Rechnung (XRechnung, oder ein PDF mit eingebettetem ZUGFeRD-XML) aus ihrer Struktur, alles andere über den Lese-Port, wenn die Installation einen hat ([Ports und Hooks](/docs/entwickler/ports-hooks)). Ohne Lese-Port tippt eine Person die Belegdaten.

## Erfassen

`inbox.list` zeigt die Vorgänge, was auf eine Person wartet zuerst. Das Erfassen eines Vorgangs (`buchung.record`) macht aus seinen Belegdaten, einer Zeile pro Steuersatz mit einer Kategorie, und "Wie bezahlt?" eine ausgeglichene Buchung mit den abgeleiteten Steuerzeilen. Ein Wert, der vom Eingelesenen abweicht, wird mit der Warnung `read_value_overridden` behalten. Ohne Dokument schreibt `buchung.record` einen Eigenbeleg mit Begründung.

Wo das Produkt nicht allein entscheiden kann (eine fehlende Rechnungsangabe, ein Lieferant im Ausland, eine Wahl, die deine ist), trägt der Vorgang eine Rückfrage mit dem nächsten Schritt, statt zu raten.

## Korrekturen

| Lage | Command |
|---|---|
| Falsch eingelesen (Betrag, Datum, Aussteller, Nummer) | `beleg_data.correct`: nur die zu ändernden Felder senden; bei einem gebuchten Vorgang bucht es mit `korrektur_buchen: true` auch Storno und neue Buchung |
| Die Buchung ist falsch | `buchung.correct` (Storno und Ersatz in einer Transaktion) oder `buchung.storno` |
| Zwei Dateien sind ein Beleg | `beleg.merge` |
| Ein weiteres Dokument zu einer bestehenden Buchung | `beleg.assign` |
| Das Einlesen ist fehlgeschlagen | `beleg.read_again` |

Nichts wird gelöscht: Das Journal ist unveränderlich, eine Korrektur ist ein Storno und eine neue Buchung, und beide bleiben lesbar. `beleg.list` mit dem Filter `status: ohne_buchung` listet die noch nicht gebuchten Belege, mit Grund und nächstem Schritt.
