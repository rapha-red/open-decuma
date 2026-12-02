---
title: Demo-Instanz
description: "Eine Wegwerf-Instanz von OpenDecuma mit der synthetischen Muster GmbH starten: eigene Datenbank, ein ausgegebener API-Schlüssel und ein erster REST-Aufruf."
---

`decuma dev` startet eine lokale Wegwerf-Instanz: eigene Datenbank, migriert, auf einem freien Port, beim Beenden gelöscht. Mit `--seed muster-gmbh` spielt sie die synthetische Muster GmbH als Commands zu einer festen Uhrzeit ein: Stammdaten, Belege und Buchungen, zwei Bankkonten mit Auszügen in camt.053, MT940 und CSV, Voranmeldungen in mehreren Zuständen, Rechnungen, Mahnungen und Fixkosten. Erkennbar synthetisch; nie echte Daten.

## Aus einem Checkout starten

Braucht Rust, Node.js (für die App) und Docker (für PostgreSQL). Der erste Build dauert 5 bis 15 Minuten; spätere Starts Sekunden.

```sh
git clone https://github.com/rapha-red/open-decuma decuma && cd decuma
docker run -d --name decuma-pg -p 127.0.0.1:55432:5432 -e POSTGRES_PASSWORD=postgres postgres:16
export DECUMA_DEV_POSTGRES_URL=postgres://postgres:postgres@127.0.0.1:55432/postgres
(cd app && npm ci && npm run build)
cargo run -- dev --seed muster-gmbh
```

Es gibt aus:

```
api-key <token>
seed muster-gmbh: sign in as erika.muster@example.com with password muster-passwort-2026
first call: curl -s -X POST http://127.0.0.1:<port>/v1/queries/journal.list ...
address http://127.0.0.1:<port>
database <name>
```

Öffne die Adresse im Browser und melde dich mit der ausgegebenen E-Mail und dem Passwort an, oder rufe die API mit dem Schlüssel auf (Freigabeklasse `ledger_write`):

```sh
export DECUMA_URL=http://127.0.0.1:<port> DECUMA_API_KEY=<token>
curl -s -X POST "$DECUMA_URL/v1/queries/journal.list" \
  -H "Authorization: Bearer $DECUMA_API_KEY" -H 'Content-Type: application/json' \
  -d '{"payload": {"pro_seite": 5}}'
decuma journal.list --per-page 5
```

## Optionen

| Option | Bewirkt |
|---|---|
| `--keep` | Die Datenbank beim Beenden behalten |
| `--clock <RFC 3339>` | Die Uhrzeit der Instanz; sie steht, bis `PUT /dev/clock` sie stellt |
| `--until-step <n>` | Den Seed nur bis Schritt n einspielen |
| `--flags <a,b>` | Feature-Flags, die an sind |

Unter `decuma dev` zeigt `GET /dev/post` die Mails, die die Instanz gesendet hätte, und `PUT /dev/clock` stellt ihre Uhr; keine der beiden Routen gibt es in einer echten Installation. Jede Option: [CLI-Befehle](/docs/referenz/cli#dev).
