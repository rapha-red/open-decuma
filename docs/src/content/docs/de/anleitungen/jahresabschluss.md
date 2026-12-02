---
title: Jahresabschluss
description: "Den Jahresabschluss einer GmbH oder UG mit OpenDecuma vorbereiten: Arbeitsmappe, Abschlussbuchungen, Bilanz und GuV, Feststellung, Offenlegung und E-Bilanz."
---

Der Abschluss läuft als Arbeitsmappe: `closing.workbook {year}` zeigt die Schritte eines Wirtschaftsjahrs mit ihrem Zustand und dem einen nächsten Schritt, die Prüfungen, die Abschlussbuchungen, die Größenklasse mit ihren Merkmalen, die Termine, und später den gespeicherten Jahresabschluss, Feststellung, Offenlegung und die Sperre. Was der Abschluss abdeckt und weglässt: [Abdeckung](/docs/referenz/abdeckung#jahreserklärungen-fälle-außerhalb-des-kernpfads).

## Die Schritte

1. **Abschlussbuchungen.** `closing.proposals` listet sie in ihrer Reihenfolge, jede `berechnet`, `gefragt` (braucht deine Angabe) oder `markiert`, mit Berechnung, Buchungssatz und Norm. Sie zählen in keiner Auswertung und keiner Meldung, bis sie gebucht sind. Beantworte eine Frage mit `closing.set_input` (ein Ermessensbetrag nur von einer Person oder einem API-Schlüssel, nie von einer Regel oder einem Agent), dann buche mit `abschlussbuchung.adopt`; die Steuerrückstellungen kommen zuletzt.
2. **Jahresabschluss.** `jahresabschluss.get` zeigt Bilanz, GuV, Vermerke und Anlagenspiegel in der Form der Größenklasse (als PDF mit `format: pdf`). `jahresabschluss.prepare` speichert ihn als Stand mit seinem Hash; abgelehnt, solange eine Abschlussbuchung weder gebucht noch abgelehnt ist.
3. **Feststellung.** `jahresabschluss.record_feststellung` erfasst die Feststellung des gespeicherten Jahresabschlusses durch die Gesellschafter und die Ergebnisverwendung; `closing.feststellungsbeschluss` entwirft den Beschluss aus der Vorlage.
4. **Offenlegung.** `jahresabschluss.record_disclosure` erfasst den Weg (Hinterlegung oder Veröffentlichung), den Tag und die Bestätigung des Registers.
5. **E-Bilanz und Jahreserklärungen.** `ebilanz.get` bildet den gespeicherten Jahresabschluss auf die amtliche Taxonomie ab, mit ihren Prüfungen; eine Person gibt mit dem zweiten Faktor die Freigabe (`ebilanz.release`), und `ebilanz.file` schreibt die XBRL-Datei für ein Programm mit der amtlichen Schnittstelle. Körperschaftsteuer-, Gewerbesteuer- und Umsatzsteuererklärung folgen demselben Muster aus Abrufen, Freigeben und Übermitteln; eine anderswo abgegebene wird als solche erfasst.

Ein `datev.export` übergibt die Bücher jederzeit im DATEV-Format an einen Steuerberater.
