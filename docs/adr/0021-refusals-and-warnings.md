# ADR 0021: Every refusal names the next step; results carry warnings

Status: accepted (2026-11-23). Extends ADR 0018 for agents operating the product.

- A refusal is a problem with a stable `code`, `detail` (what is wrong) and `next_step` (what to do next). Every code has a default next step (`Code::next_step`); a Command that knows better sets its own with `Error::next`. The CLI prints `next: ...` in text mode and keeps the field in JSON; MCP returns it in the structured content. `next_command` (2026-11-25) is the first word of the English next step that is the name of a registered Command: a German text stays plain words, an agent still gets the Command.
- A successful Command may carry `warnungen: [{code, text}]` (`Ctx::warn`). Warnings never block; what must block is a refusal. An object result gets the field; any other result is wrapped as `{"result": ..., "warnungen": [...]}`. The CLI prints `warnung: ...` on standard error in text mode. Which warnings exist is named by the ticket that adds them.
- A unique constraint violation is a `conflict` whose message names the kind of value, never whose it is.
