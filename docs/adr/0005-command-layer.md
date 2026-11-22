# ADR 0005: Every state change is a typed command from one registry

Status: accepted (2026-11-22).

Humans, programs, rules and agents must act under the same rules and leave the same evidence. So every change of state is a typed command (name, payload schema, Mandant, actor, approval class, rationale) executed in one transaction, and one registry of commands generates the REST API with its OpenAPI document, the CLI and the MCP tools; the web app uses the same REST API. The command log is the audit trail, hash-chained per Mandant; events go to an outbox in the same transaction.

Consequence: there is no second write path. A feature that cannot be expressed as a command is not built. Agents get no database access and need no sandbox, because commands are their only tools.
