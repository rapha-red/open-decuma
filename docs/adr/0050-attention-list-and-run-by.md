# ADR 0050: What needs attention in one query; Commands no program runs

Status: accepted (2026-11-26). Builds on ADR 0042 (year lock), ADR 0044 (agent harness surface) and ADR 0047 (tool lists).

## Context

An agent runs all administration and bookkeeping over the API. To decide its next step it had to join Fristen with Meldungen, read every open Meldung for its Hinweise and count the queues itself, as the web app did on the client. Several Commands answer `needs_human` or `not_allowed` to every program whatever the Freigaberichtlinie says (the year lock, the installation's own consumers), yet were listed as tools.

## Decision

- **`attention.list`** (query, `decuma-arbeit`) lists what needs attention on the Mandant, most urgent first: dated items by their day (overdue first), then the queues, then the Hinweise. Kinds: `release` (a Meldung ready for the Freigabe, `needs_person` with the reason), `filing` (a Meldung of an ended period with another step), `frist` (a Frist within the horizon that cannot be acted on yet, or without a Meldung here), `year_end`, `question`, `beleg`, `bank_transaction`, `notice`. Each item names its due day, amount, the Command or query to call next with its payload where known, the app link, and for Meldungen the Frist, state and step code.
- **Horizon.** `horizon_days` (0 to 400, default 30): how far ahead a Frist is listed before it can be acted on. A Meldung of an ended period is listed whatever the horizon. The Startseite asks for 400 days to show the next three Fristen.
- **A read never bypasses a right.** Each source runs only when the Actor may run that query directly (`Policy::abfrage_erlaubt`); otherwise its kinds are left out (a team member without "Sieht Lohn" gets no Lohnsteuer-Anmeldung item). The sources are called in the same transaction; their state is computed once: the Hinweise of a Voranmeldung come with the row of `meldung.liste` (open Meldungen of ended periods only).
- **`Command::RUN_BY`** (`Anyone`, `Person`, `Installation`): who executes a Command apart from the policy, fixed in code. `Person`: `jahr.festschreiben`, `jahr.berichtigung_beginnen`, `jahr.berichtigung_abschliessen`. `Installation`: the consumers run as Actor System (`vorgang.kategorie_vorschlagen`, `serie.ausfuehren`, `fixkosten.ausfuehren`, `bestaetigung.vormerken`, `regel.ruecknahme_vormerken`). Anything but `Anyone` is left out of `zugang.befehle`, `zugang.werkzeuge` and MCP `tools/list` for programs (an `Installation` Command also for persons); `befehl.pruefen` answers `braucht_menschen` for a `Person` Command. The handlers keep their own checks. The parity guard takes a `Person` mark as human by design.

## Consequences

An agent loop is: read `attention.list`, call `next_command`, stop when only `needs_person` items and notices remain (`scripts/agent-month.py`). A new source of attention adds its kind and names the query whose right gates it. Totals the app summed are server fields of their queries (`totals`, `total_claim`, `afa_by_year`, `fiscal_year`), so a program reads the same figures as the screen.
