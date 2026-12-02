<p align="center">
  <a href="https://decuma.de/en">
    <picture>
      <source media="(prefers-color-scheme: dark)" srcset="docs/assets/opendecuma-white.svg">
      <img src="docs/assets/opendecuma.svg" alt="OpenDecuma" height="44">
    </picture>
  </a>
</p>

<h3 align="center">Bookkeeping and tax. Open source, API-first, ready for agents.</h3>

<p align="center">
  <a href="https://decuma.de/en">Website</a> ·
  <a href="https://decuma.de/en/docs">Docs</a> ·
  <a href="https://decuma.de/en/docs/reference/api">API Reference</a> ·
  <a href="README.md">Deutsch</a>
</p>

<img src="docs/assets/ustva.png" alt="Umsatzsteuer-Voranmeldung (VAT return) in OpenDecuma">

OpenDecuma is open-source bookkeeping for German GmbH, UG, the self-employed and Freiberufler: a journal on SKR03 and SKR04, Belege, bank, invoices with E-Rechnung, Umsatzsteuer-Voranmeldung, Jahresabschluss and DATEV export. Use it in the browser, over the REST API, CLI and MCP, by people and by agents, with the same rules.

## Hosted version

Rather not run it yourself? **[decuma.de](https://decuma.de/en)** runs Decuma ready to use, on servers in Germany, with AI for Belege and bookings. Start for free.

## Why OpenDecuma?

- **API-first.** Every action is a command: REST, CLI, MCP, SDKs and the web app share one layer. Nothing works only through the UI.
- **Ready for agents.** Tool catalogue, dry run and approval policy are built in. Your agent books, you approve.
- **Verifiable.** Every tax rule carries its primary source (statute, BMF, ELSTER) with the date it was retrieved. The journal is immutable, following GoBD.
- **One binary.** Rust and PostgreSQL, with Docker Compose on your server.

## Features

| Area | What OpenDecuma does |
|---|---|
| Bookkeeping | Journal on SKR03/SKR04, Belege, bank import and reconciliation, Kassenbuch, foreign currency, rules |
| Invoices | Write invoices, E-Rechnung with XRechnung and ZUGFeRD |
| Tax | Umsatzsteuer-Voranmeldung, Zusammenfassende Meldung, Lohnsteuer-Anmeldung, annual returns |
| Year end | Jahresabschluss, E-Bilanz data, reports, DATEV export, data for the tax audit |
| Team | Roles, access for Steuerberater, webhooks, approvals |
| Developers | REST API with OpenAPI 3.1, CLI, MCP server, SDKs for Rust, TypeScript and Python |

<img src="docs/assets/uebersicht.png" alt="OpenDecuma home screen">

## Quick start

```sh
git clone https://github.com/rapha-red/open-decuma decuma && cd decuma
sh deploy/setup.sh
```

The setup checks the machine, asks four questions, starts Decuma with Docker Compose and prints the link for the first account. Backups, TLS and updates: [Self-hosting](https://decuma.de/en/docs/self-hosting).

## For developers

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/architecture-en-dark.png">
  <img src="docs/assets/architecture-en-light.png" alt="Web app, REST API, CLI, MCP and SDKs over one command layer">
</picture>

A demo instance with the Muster GmbH:

```sh
cargo run -- dev --seed muster-gmbh   # prints address and API key
```

```sh
# REST
curl -X POST "$DECUMA_URL/v1/queries/journal.list" -H "Authorization: Bearer $DECUMA_API_KEY" -d '{"payload":{"pro_seite":5}}'
# CLI
decuma journal.list --per-page 5
# MCP (stdio, or Streamable HTTP at /mcp)
decuma mcp
```

SDKs, webhooks and the agent loop: [Developer docs](https://decuma.de/en/docs/developers) · [API Reference](https://decuma.de/en/docs/reference/api)

## Contributing

Issues and pull requests are welcome; with your first pull request you confirm our CLA once. How we work: [CONTRIBUTING.md](CONTRIBUTING.md). Security issues: [SECURITY.md](SECURITY.md).

## License

[AGPL-3.0](LICENSE). `openapi/` and `sdk/` are Apache-2.0, so you can use them freely in your own software. Third-party material: [NOTICE.md](NOTICE.md).
