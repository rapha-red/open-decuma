---
title: Bank
description: "Kontoauszüge in OpenDecuma bringen (camt.053, MT940, CSV, Lieferung per API oder ein Bank-Port), jeden Bankumsatz seiner Rechnung oder seinem Beleg zuordnen und klären, was keinen hat."
---

Jede Zeile eines Kontoauszugs wird ein Bankumsatz. OpenDecuma ordnet ihn dem zu, was er bezahlt (eine Rechnung, ein Beleg, eine Umbuchung zwischen eigenen Konten), oder fragt dich, was er ist. Nichts wird allein aus der Bank gebucht, ohne Beleg oder Eigenbeleg.

## Ein Bankkonto anlegen

`bank_account.create` legt ein Bankkonto eines Betriebs an: Name, IBAN, das Konto, auf das es bucht (Standard: das Bankkonto des Kontenplans), und den Saldo des Auszugs zu Beginn von `opened_on`, dem ersten Tag, dessen Bankumsätze OpenDecuma führt. Der Anfangssaldo wird nicht gebucht; eine Warnung nennt eine Differenz zum Konto.

## Die Zeilen hineinbringen

| Weg | Command |
|---|---|
| Auszugsdatei: camt.053.001.08, MT940, oder CSV mit einem Zuordnungsprofil (`bank_profile.create`) | `bank_file.import` |
| Zeilen aus deinem eigenen Programm, mit Anfangs- und Endsaldo des Zeitraums | `bank_transaction.deliver` |
| Ein Bank-Port der Installation | `bank_connection.accounts`, dann `bank_transaction.fetch` ([Ports und Hooks](/docs/entwickler/ports-hooks#der-bank-port)) |

Jeder Weg wird gleich geprüft: Die Datei oder Lieferung wird unverändert als Beleg aufbewahrt, bekannte Zeilen werden übersprungen, und der ganze Import wird abgelehnt, wenn sein Anfangssaldo die schon geführten Zeilen nicht fortsetzt. Wo einem Format etwas fehlt (ein MT940 ohne Buchungstag, eine Datei ohne Salden), stellt der Import eine Frage mit dem nächsten Schritt.

## Zuordnen

`bank_transaction.list` zeigt jeden Bankumsatz mit seinem Zustand (offen, zugeordnet, rueckfrage) und ob ein Kandidat passt.

- `bank_transaction.assign_matching` verknüpft jede als `passt` markierte Zeile in einem Schritt: ein eindeutiger Kandidat, sein Betrag auf den Cent und ein zweiter Grund (der Name an einem plausiblen Datum, oder die Rechnungsnummer, die er nennt), nie der Betrag allein.
- `bank_transaction.assign` verknüpft eine Zeile von Hand: mit Offenen Posten (bucht die Zahlung), mit einer vorher erfassten Zahlung, mit einer Umbuchung zwischen eigenen Bankkonten, oder mit einem noch nicht gebuchten Beleg.
- `bank_transaction.clarify` beantwortet eine Zeile ohne Kandidat: eine Bankgebühr ohne Beleg (das Produkt schreibt den Eigenbeleg), eine Erstattung, ein Beleg, der folgt, oder eine private Zahlung.
- `bank_transaction.unassign` nimmt eine Verknüpfung als Korrektur zurück: Die Zahlungsbuchung wird durch einen Storno aufgehoben.

Regeln können wiederkehrende Zeilen automatisch verknüpfen ([App-Vertrag: Regeln](/docs/entwickler/app-vertrag#regeln)); eine Auszahlung eines Zahlungsdienstleisters wird mit `bank_transaction.mark_payout` markiert.
