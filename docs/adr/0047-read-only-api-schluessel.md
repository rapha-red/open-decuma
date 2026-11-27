# ADR 0047: An API-Schlüssel without Freigabeklassen only reads

Status: accepted (2026-11-26); amended by ADR 0052 (administration is a class). Amends ADR 0020 (policy: administration Commands for an API-Schlüssel) and ADR 0046 (read-only apps).

## Context

An API-Schlüssel carries the Freigabeklassen it was created with. Until now a key without any class could still run every Command that has no Freigabeklasse (administration and master data: Kategorien, Regeln, webhooks, settings), while an app connected over OAuth with only `lesen` ran no Command at all. The same empty choice meant two different things, and "no class ticked" read as "read only" in the app while it was not.

## Decision

- **Least privilege, one rule for every credential.** A key whose Freigabeklassen are empty is read-only: it runs no Command, whatever its class, and every query as before. Exports are reading: a Command marked `NUR_LESEND` (it only hands out existing data as a download, and has no Freigabeklasse) runs for it too: `mandant.exportieren`, `belege.zip_exportieren`, `datev.exportieren`, `pruefung.exportieren`, `verfahrensdokumentation.exportieren`. This holds for a key a person created, a key a team member created and the grant of a connected app alike.
- **Enforced in one place.** `Richtlinie::decide` (step 4 of execution) refuses it before anything else for the key, reading the key's row once, so REST, the CLI, MCP over standard input and `/mcp`, the dry run `befehl.pruefen` and a Command run inside another Command answer alike. Refusal: `not_allowed`, `next_step` "create an API-Schlüssel with the Freigabeklasse it needs" (for a connected app: "connect the app again with the rights it needs").
- **Tool lists show what runs.** `Policy::visible` hides every Command but the exports from a read-only key, so `zugang.befehle`, `zugang.werkzeuge` and MCP `tools/list` list its queries and exports. A key with classes lists its queries, the Commands of its classes and the Commands without a class; human-only Commands stay hidden from every key. A key a team member created lists only what the member's rights allow now, as `decide` applies them. `visible` takes the whole list in one call, so the key's row and the rights are read once per list; the hosted policy hides there what its own `decide` refuses.
- **The dry run answers like executing.** `befehl.pruefen` checks a Command the caller cannot use like executing it and answers its refusal (`not_allowed` with the same next step), not `unknown_command`; only a Command that does not exist is unknown.
- **A key with classes is unchanged**, including the Commands without a Freigabeklasse. Existing keys keep their classes; nothing is migrated.

## Consequences

A harness that used a class-less key for administration needs a new key with a class. The guard test `no_command_runs_for_an_api_schluessel_without_freigabeklassen` walks the whole registry, so a new Command cannot open a hole.

Considered: an explicit `nur_lesen` flag on the key (a second way to say what the empty list already says); a class `verwaltung` for the Commands without a class (a larger change of the Freigaberichtlinie, left open until a harness needs administration without any other class).
