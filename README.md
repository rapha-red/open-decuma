<p align="center">
  <a href="https://decuma.de">
    <picture>
      <source media="(prefers-color-scheme: dark)" srcset="docs/assets/opendecuma-white.svg">
      <img src="docs/assets/opendecuma.svg" alt="OpenDecuma" height="44">
    </picture>
  </a>
</p>

<h3 align="center">Buchhaltung und Steuern. Open Source, API-first, bereit für Agents.</h3>

<p align="center">
  <a href="https://decuma.de">Website</a> ·
  <a href="https://decuma.de/docs">Docs</a> ·
  <a href="https://decuma.de/docs/referenz/api">API Reference</a> ·
  <a href="README.en.md">English</a>
</p>

<img src="docs/assets/ustva.png" alt="Umsatzsteuer-Voranmeldung in OpenDecuma">

OpenDecuma ist die Open-Source-Buchhaltung für GmbH, UG, Selbstständige und Freiberufler: Journal mit SKR03 und SKR04, Belege, Bank, Rechnungen mit E-Rechnung, Umsatzsteuer-Voranmeldung, Jahresabschluss und DATEV-Export. Bedienbar im Browser, per REST API, CLI und MCP, von Menschen und von Agents, mit denselben Regeln.

## Gehostete Version

Lieber nicht selbst betreiben? Auf **[decuma.de](https://decuma.de)** läuft Decuma fertig eingerichtet, auf Servern in Deutschland, mit Decuma-KI für Belege und Buchungen. Kostenlos starten.

## Warum OpenDecuma?

- **API-first.** Jede Aktion ist ein Command: REST, CLI, MCP, SDKs und Web-App nutzen dieselbe Schicht. Nichts geht nur über die Oberfläche.
- **Bereit für Agents.** Tool-Katalog, Dry Run und Freigabe-Policy sind eingebaut. Dein Agent bucht, du gibst frei.
- **Nachprüfbar.** Jede Steuerregel trägt ihre Primärquelle (Gesetz, BMF, ELSTER) mit Abrufdatum. Das Journal ist unveränderlich, nach GoBD.
- **Ein Binary.** Rust und PostgreSQL, mit Docker Compose auf deinem Server.

## Funktionen

| Bereich | Was OpenDecuma macht |
|---|---|
| Buchhaltung | Journal mit SKR03/SKR04, Belege, Bankimport und Abgleich, Kassenbuch, Fremdwährung, Regeln |
| Rechnungen | Rechnungen schreiben, E-Rechnung mit XRechnung und ZUGFeRD |
| Steuern | Umsatzsteuer-Voranmeldung, Zusammenfassende Meldung, Lohnsteuer-Anmeldung, Jahreserklärungen |
| Abschluss | Jahresabschluss, E-Bilanz-Daten, Auswertungen, DATEV-Export, Daten für die Betriebsprüfung |
| Team | Rollen, Zugang für Steuerberater, Webhooks, Freigaben |
| Entwickler | REST API mit OpenAPI 3.1, CLI, MCP-Server, SDKs für Rust, TypeScript und Python |

<img src="docs/assets/uebersicht.png" alt="Startseite von OpenDecuma">

## Schnellstart

```sh
git clone https://github.com/rapha-red/open-decuma decuma && cd decuma
sh deploy/setup.sh
```

Das Setup prüft die Maschine, stellt vier Fragen, startet Decuma mit Docker Compose und gibt den Link für das erste Konto aus. Backups, TLS und Updates: [Self-Hosting](https://decuma.de/docs/self-hosting).

## Für Entwickler

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/architecture-de-dark.png">
  <img src="docs/assets/architecture-de-light.png" alt="Web-App, REST API, CLI, MCP und SDKs über einem Command-Layer">
</picture>

Eine Demo-Instanz mit der Muster GmbH:

```sh
cargo run -- dev --seed muster-gmbh   # gibt Adresse und API-Key aus
```

```sh
# REST
curl -X POST "$DECUMA_URL/v1/queries/journal.list" -H "Authorization: Bearer $DECUMA_API_KEY" -d '{"payload":{"pro_seite":5}}'
# CLI
decuma journal.list --per-page 5
# MCP (stdio oder Streamable HTTP unter /mcp)
decuma mcp
```

SDKs, Webhooks und der Agent-Loop: [Docs für Entwickler](https://decuma.de/docs/entwickler) · [API Reference](https://decuma.de/docs/referenz/api)

## Mitwirken

Issues und Pull Requests sind willkommen; beim ersten Pull Request bestätigst du einmal unser CLA. Wie wir arbeiten: [CONTRIBUTING.md](CONTRIBUTING.md). Sicherheitslücken bitte an [SECURITY.md](SECURITY.md).

## Lizenz

[AGPL-3.0](LICENSE). `openapi/` und `sdk/` stehen unter Apache-2.0, damit du sie in eigener Software frei nutzen kannst. Material Dritter: [NOTICE.md](NOTICE.md).
