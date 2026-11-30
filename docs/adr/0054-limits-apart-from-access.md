# ADR 0054: A limit is asked apart from access, and a replay passes it

Status: accepted (2026-11-30). Amends ADR 0017 (order of execution).

A Command repeated with the same idempotency key and payload returns the first result and runs nothing. An installation's policy can refuse Commands by a count (Belege in a month, bytes stored). It did so in `Policy::decide`, which runs before the replay, so the retry of the Command that used the last place was refused: the caller could not learn that its first call had gone through.

- **`Policy::limit`**, next to `decide`, refuses by a count. Default: no limit. The executor asks it after `admit`, the marks, the second factor, `decide` and validation, and only when the call is no replay. A replay of a stored Command is returned before it is asked, so it neither hears the limit nor uses any of it.
- **Access stays before the replay.** `admit` and `decide` (rights, classes of an API-Schlüssel, payroll rows named in the payload, a person's confirmation) run for every call, replay or not. A refusal of `decide` stands for a replay, whatever its reason.
- **What is a replay** is unchanged: same target, Command, Actor and key, and the same payload hash, of an entry in the Command-Log. A refused or failed call and a dry run leave no entry. A key with another payload hears the limit when it is reached, as before, and else `idempotency_conflict`.
- **Everywhere the same.** `Executor::execute`, the dry run and `command.check` share one check; `Ctx::ausfuehren` and `Ctx::darf` ask the limit after `decide`. The limit comes before a person's confirmation is asked for, so none is asked for what could not run. It runs under the chain lock: concurrent first calls of one Mandant are counted one after the other.

Considered: a replay flag passed to `decide`, or refusals typed access or limit with limits ignored for a replay. Both let a policy that wraps another one refuse a limit before its inner policy checked access; ignoring that refusal would skip the access check. With a method of its own a policy that knows nothing of replays keeps today's answer, and no refusal is ever ignored.

Consequence: a policy moves its counted limits from `decide` to `limit`, and one that wraps another hands `limit` on (the default would drop the inner limits).
