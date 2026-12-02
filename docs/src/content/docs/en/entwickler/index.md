---
title: Developers
description: "Build on OpenDecuma: one command layer behind the REST API, the CLI, the MCP server and the SDKs, with dry run, approval policy, events and ports for your own providers."
---

Every capability of OpenDecuma is a Command (a change) or a query (a read) in one registry. The web app uses it through the REST API; so can your scripts, integrations and agents. Nothing works only in the user interface, and nothing works only through the API.

| Surface | For | Page |
|---|---|---|
| REST API | Any language over HTTP; OpenAPI 3.1 at `/v1/openapi.json` | [REST](/en/docs/developers/rest), [API reference](/en/docs/reference/api) |
| CLI | Shell scripts and people at a terminal; one subcommand per Command and query | [CLI](/en/docs/developers/cli), [CLI commands](/en/docs/reference/cli) |
| MCP | AI apps and agents, over stdio or Streamable HTTP | [MCP](/en/docs/developers/mcp), [MCP tools](/en/docs/reference/mcp) |
| SDKs | Python, TypeScript, Rust: typed Commands, errors, lists, events, the agent loop | [SDKs](/en/docs/developers/sdks) |

The same checks run on every surface: payload, rights, Freigabeklasse and Freigaberichtlinie, second factor. A Command can run as a dry run (checks and handler, then rolled back), carries a `rationale` that is stored in the Command-Log, and answers with warnings and a next step an agent can act on. Events leave through webhooks, `event.poll` or consumers of your own build.

OpenDecuma ships no model provider, prompts or agent. It ships the ports to plug in your own (reading Belege, decisions, a bank connection, an agent runtime) with typed requests and results and test fakes: [Ports and hooks](/en/docs/developers/ports-hooks).

To try it: a [demo instance](/en/docs/start/demo) with the synthetic Muster GmbH prints an API-Schlüssel and a first call. How it is built: [Architecture](/en/docs/developers/architecture). How results are checked: [Verification](/en/docs/developers/verification). Source: [github.com/rapha-red/open-decuma](https://github.com/rapha-red/open-decuma).
