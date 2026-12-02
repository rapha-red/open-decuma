---
title: Umsatzsteuer-Voranmeldung
description: "Die Umsatzsteuer-Voranmeldung mit OpenDecuma abgeben: aus dem Journal berechnet, geprüft, von einer Person genau für die gezeigten Werte freigegeben, von Hand in Mein ELSTER oder mit dem eigenen Zertifikat übermittelt."
---

OpenDecuma berechnet jede Umsatzsteuer-Voranmeldung aus dem Journal; niemand tippt eine Kennzahl. Eine Person gibt genau die gezeigten Werte frei (die Freigabe bindet den Hash des Meldungsstands), und erst dann wird übermittelt.

## Die Schritte

1. **Sehen, was fällig ist.** `frist.list` gibt die Fristen des Jahres aus Stammdaten und Regeldaten; `filing.list` listet jede Voranmeldung mit Zustand, Betrag, Frist und einer nächsten Aktion.
2. **Die Meldung prüfen.** `filing.get {meldung: "ustva-2026-05"}` berechnet sie jetzt: jede Kennzahl mit exaktem und gemeldetem Wert und den Buchungen dahinter, die Prüfungen, den Hash des Meldungsstands und den nächsten Schritt. Offene Vorgänge im Zeitraum werden genannt; eine Kennzahl, die das Produkt nicht berechnet, wird abgelehnt, nicht weggelassen ([Abdeckung](/docs/referenz/abdeckung)).
3. **Freigeben.** In der Web-App gibt der Inhaber die Freigabe für die Werte auf dem Bildschirm (`filing.release`, nur eine Person, nie ein API-Schlüssel oder ein Agent). Sie wird abgelehnt, wenn sich die Werte geändert haben, solange offene Vorgänge nicht bestätigt sind, ohne Steuernummer oder bei einer fehlgeschlagenen Prüfung.
4. **Übermitteln.** `filing.transmit` startet die Übermittlung auf dem gewählten Weg:
   - **Von Hand** (jede Installation): Das Eingabeblatt listet die Werte in der Zeilenfolge des amtlichen Formulars; du trägst sie in Mein ELSTER ein und erfasst das Transferticket mit `filing.mark_as_transmitted`. Der Zeitraum ist dann festgeschrieben.
   - **Mit dem eigenen ELSTER-Zertifikat** (eine Installation mit dem ERiC-Worker, [Self-Hosting](/docs/self-hosting#meldungen-mit-eric-und-eigenem-zertifikat)): Der Server übermittelt und erfasst das Ergebnis; `filing.attempts` listet jeden Versuch.
5. **Später berichtigen.** Eine Buchung, die einen übermittelten Zeitraum ändert, macht ihn berichtigungsbedürftig: Die Meldung zeigt es, und die nächste Version wird genauso freigegeben und übermittelt.

Eine außerhalb des Produkts abgegebene Voranmeldung wird mit `filing.record_external` erfasst (Datum, Transferticket, Werte), sodass die nächste von dem ausgeht, was das Finanzamt hat.

## Warum Automatisierung drumherum sicher ist

Ein Agent oder eine Regel darf alles bis zur Freigabe vorbereiten; die Freigabe selbst und ihr zweiter Faktor bleiben bei einer Person. Eine Korrektur, die jeden Wert unverändert lässt, lässt den Hash unverändert, sodass eine Freigabe nicht durch Rauschen ungültig wird. Wie der Meldungsstand gehasht wird: [Architektur](/docs/entwickler/architektur#format-des-meldungsstands-version-1). Wie die Werte verifiziert werden: [Verifikation](/docs/entwickler/verifikation).
