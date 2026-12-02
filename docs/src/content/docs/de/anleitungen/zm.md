---
title: Zusammenfassende Meldung
description: "Die Zusammenfassende Meldung mit OpenDecuma abgeben: eine Zeile pro USt-IdNr. des Kunden, aus den Buchungen der Voranmeldung berechnet, dagegen geprüft, freigegeben und übermittelt."
---

Die Zusammenfassende Meldung meldet deine Lieferungen und Leistungen an Unternehmer in anderen EU-Staaten, eine Zeile pro USt-IdNr. des Kunden und Art. OpenDecuma berechnet sie aus denselben Buchungen, die Kennzahl 41, 21 und 42 der Umsatzsteuer-Voranmeldung speisen, sodass beide nicht unbemerkt auseinanderlaufen. Sie wird nur angeboten, wo es einen meldepflichtigen Umsatz gibt, und nie einem Kleinunternehmer.

## Die Schritte

1. **Sehen.** `filing.list` listet die Zusammenfassenden Meldungen neben den Voranmeldungen; `frist.list` ergänzt ihre Fristen. Eine Meldung heißt `zm-2026-Q4` (ein Quartal) oder `zm-2026-05` (ein Monat).
2. **Prüfen.** `zusammenfassende_meldung.get {meldung: "zm-2026-Q4"}` gibt die Zeilen (USt-IdNr., Art L, S oder D, Betrag in vollen Euro, die Buchungen dahinter), den Abgleich mit den übermittelten Voranmeldungen des Quartals, die Frist und den Hash. Ein Kunde ohne USt-IdNr. steht unter `ohne_ustid`.
3. **Freigeben.** Eine Person des Mandanten gibt mit dem zweiten Faktor die Freigabe für genau diese Zeilen (`zusammenfassende_meldung.release`). Sie wird abgelehnt, solange ein Umsatz keine USt-IdNr. des Kunden hat, solange die Zeilen von einer übermittelten Voranmeldung des Quartals abweichen, oder ohne die eigene USt-IdNr. des Mandanten.
4. **Übermitteln.** `zusammenfassende_meldung.transmit` gibt das Eingabeblatt der gültigen Freigabe zurück; du trägst die Zeilen in Mein ELSTER ein und erfasst das Transferticket mit `zusammenfassende_meldung.mark_as_transmitted`. Der Zeitraum ist dann gesperrt.

Eine anderswo abgegebene Zusammenfassende Meldung wird mit `zusammenfassende_meldung.record_external` erfasst; Abweichungen zu den Buchungen kommen als Warnung `external_differs` zurück. Eine spätere Änderung einer gemeldeten Zeile erscheint als Berichtigung mit ihren Zeilen.

Die USt-IdNr. eines Kunden lässt sich beim Geschäftspartner über den amtlichen Dienst bestätigen; eine unbestätigte ist die Warnung `ust_idnr_not_confirmed`.
