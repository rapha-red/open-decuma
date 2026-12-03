---
title: Updates
description: Eine OpenDecuma-Installation aktualisieren, sichern, pullen, neu bauen; Migrationen gehen nur vorwärts.
---

Zuerst [sichern](/docs/self-hosting/backup). Dann `git pull && docker compose up -d --build`: Der Dienst `migrate` wendet neue Migrationen an, bevor der Server startet. Ohne Docker: bauen, `decuma migrate`, `decuma serve` neu starten. Migrationen gehen nur vorwärts; ein Downgrade ist eine Wiederherstellung des Backups. Nach dem Schema berechnet `migrate` die Identität gespeicherter Bankumsätze neu (eine Transaktion je Mandant; ein Fehler nennt den Mandanten und ändert an ihm nichts) und meldet auf stderr, wie viele womöglich doppelt gelesen wurden; jeder davon hat eine Rückfrage im Eingang.

Eine Installation von vor dem ersten Release kann beim Start mit „the Regelwerk version ... is already loaded with other content“ anhalten: Regeldaten von 2026 wurden vor dem Release an Ort und Stelle korrigiert. Wenn seit dem Laden dieser Version keine Meldung freigegeben wurde (Freigabe), ersetze sie einmal: sichern, `DECUMA_RULE_DATA_REPLACE=1` für den Migrate-Schritt setzen (Docker: `DECUMA_RULE_DATA_REPLACE=1 docker compose up -d`; ohne Docker: `DECUMA_RULE_DATA_REPLACE=1 decuma migrate`), und seine Warnungen lesen, eine Zeile pro ersetzter Version. Dann die Einstellung entfernen. Wurde seither eine Freigabe erteilt, lehnt `migrate` ab und ändert nichts: Stelle das Backup wieder her und bleib auf dem Release, das die Version geladen hat, bis eine Korrektur als neue Version kommt (ADR 0016).

Was vor einem Release getestet wird, welche offiziellen Prüfungen gelaufen sind und welche nicht: [Verifikation](/docs/entwickler/verifikation).
