---
title: Schnellstart
description: "OpenDecuma mit Docker Compose auf deiner eigenen Maschine installieren: ein Setup-Skript, vier Fragen und ein Einmal-Link für das erste Konto."
---

Du brauchst eine Linux-Maschine (oder macOS, oder Windows mit WSL 2) mit Docker und Compose 2.23 oder neuer, `curl`, 3 GB Arbeitsspeicher und 6 GB freiem Speicher für den ersten Build.

```sh
git clone https://github.com/rapha-red/open-decuma decuma && cd decuma
sh deploy/setup.sh
```

1. Das Setup prüft die Maschine und ändert nichts, bis jede Prüfung besteht; jedes Problem ist eine Zeile, die sagt, was zu beheben ist.
2. Es stellt vier Fragen (Zugang, Zeitzone, Belegablage, SMTP; Enter nimmt den Standard) und schreibt `.env`.
3. Es baut das Image (der erste Build kompiliert aus dem Quellcode und dauert 10 bis 30 Minuten), startet PostgreSQL und den Server und gibt einen Einmal-Link aus.
4. Öffne den Link: Er legt das erste Konto an und führt weiter zu deinem ersten Mandanten.

Ein neuer Link, wenn der erste abgelaufen ist (er gilt 10 Minuten und einmal):

```sh
docker compose exec decuma decuma setup-link
```

Bewahre `.env` mit deinen Backups auf: Ohne ihre Passwörter lässt sich die Datenbank nicht öffnen.

## Weiter

- Zugang über diese Maschine hinaus, SMTP, Belege per E-Mail, Konfiguration und TLS: [Self-Hosting](/docs/self-hosting).
- Backups, bevor du echte Daten eingibst: [Backup](/docs/self-hosting/backup).
- Deine ersten Belege und Buchungen: [Belege](/docs/anleitungen/belege).
- Ein API-Schlüssel für ein Skript oder einen Agent: [REST API](/docs/entwickler/rest).
