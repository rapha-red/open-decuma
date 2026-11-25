# ADR 0044: Agent harness surface: tool catalogue, dry run, Begründung on agent writes

Status: accepted (2026-11-25).

The application is a harness for external agents (MCP, REST with an API-Schlüssel) and for the hosted product's own agents (an always-on Agent, a chat). Both need the same three deterministic pieces from the command layer; they live here because every caller benefits and none needs a model.

- **Tool catalogue** (`zugang.werkzeuge`): the Commands and queries the caller can use on the Mandant, generated from the registry and filtered exactly like `zugang.befehle` (the policy's `visible`): name, kind, description, payload and output schema (JSON Schema 2020-12, inlined), Freigabeklasse, the mark "human only", idempotency, and whether a Begründung is required.
- **Dry run** (`befehl.pruefen`): for one Command and payload, the checks of execution steps 3 and 4 (payload, "human Inhaber only", second factor, Freigaberichtlinie, Begründung) in one shared function with the executor, without the handler: `ausfuehrbar`, `braucht_menschen` or `abgelehnt` with code, detail and next step. Nothing changes, nothing is logged, no confirmation is queued. The handler is not run in a rolled-back transaction, because a handler may reach outside through a port (mail, transmission); a handler's own refusals therefore show only on execution.
- **Begründung on agent writes**: a Command executed by Actor Agent without a non-empty Begründung is refused with `validation`, after the policy decision, so a Command that only needs a human still answers `needs_human`. The MCP server marks `begruendung` required on every Command tool and refuses a call without it, since every MCP caller is an agent. A plain REST call with an API-Schlüssel stays as it was.

Consequence: the hosted agent runtime takes its tool list from `zugang.werkzeuge` and validates a model's proposals with `befehl.pruefen` before executing any; an external agent can do the same.
