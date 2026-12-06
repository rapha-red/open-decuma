---
title: MCP
description: "Connect an AI app or agent to OpenDecuma over MCP: decuma mcp on stdio, or Streamable HTTP at /mcp with an API-Schlüssel or OAuth, with the same rules as every other surface."
---

The MCP server offers every Command and query an agent may call as a tool, generated from the same registry as the REST API and the CLI. Each call goes through the same executor, so the Freigaberichtlinie, the rights of the key and the refusals are the same as over REST.

## Connect

**Local, over stdio.** An MCP client starts `decuma mcp` with `DECUMA_URL` and `DECUMA_API_KEY` in its environment:

```json
{ "mcpServers": { "decuma": { "command": "decuma", "args": ["mcp"],
  "env": { "DECUMA_URL": "https://decuma.example.com", "DECUMA_API_KEY": "<API-Schlüssel>" } } } }
```

**Remote, over Streamable HTTP.** With `DECUMA_MCP=an` (or `oauth`) the server answers at `<DECUMA_PUBLIC_URL>/mcp`. A client sends `Authorization: Bearer <API-Schlüssel>`; with `DECUMA_MCP=oauth` an AI app only needs the address, and the person signs in, picks one Mandant and confirms what the app may do. Details: [Self-hosting: remote MCP](/en/docs/self-hosting#remote-mcp-over-https-ai-apps-with-custom-connectors).

The key is created by a person with the second factor, for one Mandant, with the Freigabeklassen the agent needs; every write of the agent is logged with the key as actor.

## Tools

- A tool's name is the Command with `_` for `.` (`buchung_record`); its title is the Command (`buchung.record`).
- Arguments: `payload`; a Command also requires `rationale` (stored in the Command-Log), and takes `dry_run`, `origin` and `idempotency_key` (a retry with the same key and payload returns the first result and runs nothing again; [Idempotency](/en/docs/developers/sdks#idempotency)).
- `readOnlyHint` marks queries; `_meta.approval_class` names the Freigabeklasse a Command needs.
- Commands only a person may do (the Freigabe of a Meldung) are not offered, and a call that needs the second factor answers `needs_human`.
- `/mcp?areas=belege,bank` lists a smaller set (areas: core, belege, bank, books, reports, assets, sales, filings, year_end, payroll, company, administration); it changes the list, not the rights.

## The Mandant's context

`mandant.get` (tool `mandant_get`) returns `context`: what the Mandant does in the owner's words (industry, typical suppliers and customers; for a household the person's profession and situation), or null. Read it before judging a Beleg. It is set with `master_data.set` (`context`, up to 1000 characters, an empty string clears it) or in the app under Konto > Unternehmen; it is not tax-relevant and never needs a Begründung.

Every tool with its payload fields: [MCP tools](/en/docs/reference/mcp).
