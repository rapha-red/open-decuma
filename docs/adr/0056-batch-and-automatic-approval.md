# ADR 0056: A batch is many Commands, not one; automatic approval as data

Status: part 1 accepted (2026-11-30, built); part 2 proposed, not built: it waits for its security review and the owner. Builds on ADR 0044 (dry run), 0052 (classes), 0054 (limits).

## Context

A person who took over a year of Belege faced two hundred entries to confirm one by one, most of them the same decision. Answering them together must not make anything possible that one by one was not, and must leave the same evidence.

## Part 1: the batch

- **Generic, over existing Commands.** `command.batch {command, items: [{payload, rationale?, idempotency_key?}]}` runs one Command for 1 to 100 items, at most 256 KiB. Not typed ones (`question.answer_many`, ...): each would carry its own loop, its own error list and its own copy of the rules of the single Command, and could drift from it.
- **An item is a Command of its own.** `Executor::batch` runs each through the same execution as a single call: its own transaction and lock of the Mandant, Actor, class and rights, second factor, Freigaberichtlinie, validation, limit (ADR 0054), log entry with its rationale, Events. The batch itself approves nothing, writes nothing and holds no lock: other work of the Mandant runs between two items. What the policy asks stays asked: `needs_human` for that item, with the pending confirmation the single Command would leave; the rest runs. An Agent owes a rationale per item; a person's or a key's rationale of the call stands in where an item has none.
- **Only what opts in.** `Command::BATCH` with `Command::batch_check`, run per item after the policy and before the handler (also before a confirmation is queued and in the dry run). `batch_check(payload, ctx) -> Checked {group, seen}`: the group all items of one batch share, and what the caller has to have seen of the item. Closed list, guarded by a test:

| Command | In a batch only |
|---|---|
| `question.answer` | `kategorie_waehlen` without the question who owes the tax, and the reading question about the Kategorie; one kind, one issuer (its name, its key and the USt-IdNr. read), the same question and answers, one answer without inputs; the only open question of a case nothing else holds and whose reading flagged nothing that decides a booking. It books nothing |
| `buchung.record` | the proposal of a case, unchanged, in state `vorgeschlagen`, with no hold, no flag of its reading and no open question |
| `bank_transaction.assign` | the unambiguous candidate, as it is when the item runs |
| `confirmation.accept` | the capture equal to the proposal of such a case, or the unambiguous match; of one Regel as it is now (its last change is part of the group) |
| `confirmation.reject` | any: nothing runs |

  Everything else is refused as a whole: the Freigabe, Übermittlung and Einreichung of anything, payments, sending, the approval policy, administration, payroll Commands, a batch in a batch, a Beleg from an unauthenticated mail, the question who the recipient of an invoice is (the owner decides later). A confirmation is first checked against the rights its inner Command needs. A payroll row named by an item is `not_found` without "Sieht Lohn", as outside. Questions that need a look at the page (duplicates, a handwritten amount, the kind of document, a missing day of supply, no Beleg) and judgement questions with facts of their own are answered one by one.
- **Bound to what was seen.** `inbox.list` and `question.groups` give a fingerprint `seen` per item (the proposal, or the question with its facts, and the Belegdaten record it rests on). A person sends it back with each item of `buchung.record` and `question.answer`; another one now is `conflict`, none is `validation`. A program may send it.
- **One at a time.** Whoever has no access to the Mandant is refused first, then whom the policy refuses the batch itself (a key without `ledger_write`, a member who may only read, also for `confirmation.reject`): as a whole, with one refused attempt that names the Command and the number of items. One batch runs per Mandant, and one dry run beside it (of the server process); a second is `conflict`.
- **Nothing half silent.** The answer names per item its position, `done`, `needs_human`, `refused` or `not_run` (after a fault of the installation, when the rest is not tried), with code, one line and next step, and of a result only its ids and state; a warning several items share is given once with their positions.
- **Retry.** An item's key, else the key of the call with the position. The same call again answers what ran from the log and runs only what did not. Keys are checked before anything runs (form, length with the position, each once). A repeated item is marked `replayed` and names the batch it ran in. The app keeps a part without an answer and sends it again under the same key on request.
- **The same for everyone.** One Command over REST, MCP, CLI and SDK. A person and a program send it; a Regel and the installation do not, and no Regel can have it as its action. `dry_run` gives each item's verdict against the state as it is; `command.check` refuses a batch, as no one verdict holds for its items. It carries `BOOKS_BELEGE`, as its items book.
- **Evidence and undo.** Entries of an item carry `batch_id` (hashed when set, as `origin`; the format document and the verifier know it). `history.list` filters by it: the batch as one list with its items. Undo is per item, the Storno of today; a Sammelkorrektur stays its own class and never runs in a batch.
- **`question.groups`** lists the open questions one answer fits, with count and total, from the same facts the check compares; the Eingang shows them and "select all" over the filtered list.

**Release note:** an installation that ran one batch does not go back to a version before this ADR: that version reports the entries with a `batch_id` as a fault of the chain, as it does not hash the field.

Known ceilings: the rate limit of an installation counts requests, so a batch is one call for up to 100 items, one at a time per Mandant (each still meets its own limits); the items of one batch are not summed against an amount limit of the Freigaberichtlinie, as single calls are not; a refused item is in the attempts, not in the history list.

## Part 2: automatic approval (proposed, not built)

- **A setting of its own, not a mode of the Freigaberichtlinie.** The Freigaberichtlinie says what programs may do; here no program acts. The engine confirms its own deterministic proposal under a standing instruction of the Inhaber. As a cell it could be reached by the paths that change cells and be read as widening a program's right.
- **Data:** table `automatic_approval` (insert-only versions, newest counts): kinds, limit per item, limit per day, end date, who, when, proof of the fresh one-time code (B5), the hash of the settings shown; off without a row. Command `automatic_approval.set` / `.stop`.
- **Who:** `.set` is `HUMAN_INHABER_ONLY`, `NUR_INHABER`, `ZWEITER_FAKTOR` and takes a fresh one-time code (B5), without a class (no key, Regel, Agent, team member or Berater; not inside another Command; not in a confirmation or a batch). `.stop` (kill switch) is an `ANHALTEN` Command any team member with Verwalten, a key and an Agent may run as well: it only narrows; nothing but `.set` starts it again.
- **Kinds, closed in code:** (a) proposals of the engine in state `vorgeschlagen`, class `ledger_write`, invoice check ok, no hold, no open question, Kategorie from a Regel that meets B1 or an identical earlier case that meets B3 only, of a Beleg that meets B2, within the positive list of B7; (b) the unambiguous bank match. No question is answered for the person (B6). Each passes the check of the batch above and then the requirements below.
- **Limits:** amount per item, amount and count per day (Europe/Berlin day), all required, with upper bounds by the installation (proposal: 1 000 € and 5 000 €); an item without an EUR amount never; end date required, at most 90 days, no silent renewal, a reminder 7 days before.
- **Never:** the Freigabe, submissions, payments, anything sent, the approval policy and this setting, judgement topics, reading holds (the check of the read data is a person's), payroll and private runs, locked or filed periods, Korrekturen and Storni.
- **How it acts:** an outbox consumer issues the same Commands as an Actor of its own (requirement B4) with the rationale "automatisch bestätigt (Einstellung vom <day>, Nr. <n>)"; the setting, what the day used and the cell of the Freigaberichtlinie for Regeln are read in the item's transaction under the Mandant's lock (B4, B7), so a stop holds from the next item. Its idempotency key is of the case and the setting (case, setting version), so a case runs at most once under a setting, also when an Event is delivered again. Listed for a later look (`history.list`, filter), in the Tagesbericht, reversible by Storno.
- **Why nothing widens it:** agents and keys reach `.set` in no way and can only stop (no class, human only, guard over the registry); a Regel cannot name it (no class); an import or a restored export carries the row as history but never as active (the consumer requires a row written by `.set` in this Command-Log, by the present Inhaber; a transfer of the Mandant ends it); text of documents is never read by it; a new kind is a code change with its own ADR. A Regel is a basis only within B1 (created, last changed and activated by a person), so a key or an Agent cannot widen (a) by writing, changing or activating one.

### Requirements from the security review (each a guard test; nothing of part 2 is built before them)

- **B1 Regel as a basis:** only one a person of the Mandant created, changed last and activated, unchanged since; a change by a key, an Agent or a Regel ends it as a basis.
- **B2 Origin of the Beleg:** never one from an unauthenticated mail; excluded: the first invoice of an issuer, a changed IBAN or USt-IdNr., a possible duplicate. A Beleg matched to a bank debit is preferred.
- **B3 Untouched provenance:** no fact the approval rests on was written by a key, an Agent or a Regel, except by a Regel that meets B1; an identical earlier case counts only when a person confirmed it on its own (not in a batch, not by this setting).
- **B4 Actor:** not `Actor::System`: a Command of its own (`RUN_BY` the installation) or an Actor kind of its own, which re-reads the setting under the Mandant's lock, respects the cell of the Freigaberichtlinie for Regeln, and filters payroll rows unconditionally (`lohn_zeilen`).
- **B5 Switching on:** a fresh one-time code with the call (not only a second factor set up), bound to the hash of the settings shown; a mail to the Inhaber on every set; a widening takes effect only after a delay, a narrowing at once.
- **B6 No answering for the person:** kind (c) is left out, or limited to `kategorie_waehlen`; the design above leaves it out.
- **B7 Limits and end:** amount and count per day, counted under the lock; a Storno frees nothing of either; a cap per issuer; a kill switch of the operator for the installation. Positive list: a plain domestic Eingangsrechnung in EUR. Excluded by it: credit notes, own invoices, § 13b and EU cases, assets and GWG, Bewirtung, mixed use, prepayments, Eigenbelege, split Kategorien, filed, locked and earlier periods. The setting ends with: the end date, a transfer of the Mandant, the loss of the second factor, a password reset, a read-only Mandant, open legal texts, a Storno of an automatically approved entry.
- **B8 Evidence:** per entry the setting and its version, the version of the engine and of the rule data, the hash of the proposal, the basis (the Regel and its version, or the seq of the earlier case) and the checks it passed; a section for the Verfahrensdokumentation. The research on GoBD Rz. 100 is in the knowledge base first.

## Open for the owner (recommendation)

1. Issuer as a condition of a question group: one issuer (built, recommended) or any issuer for Kategorie questions.
2. Recipient questions in a group: not built; with the address, the tax numbers read and the proposed answer among the facts, and what it books shown, it could be added (recommended later, the owner decides).
3. Whether an entry a person made in a batch counts as an identical earlier case for what a program books alone: no (recommended); today it does, and `history.list` shows it by `batch_id`.
4. Upper bounds and the 90 days: as above.
5. `.stop` by every team member with Verwalten, every key and Agent: yes (recommended); it only narrows.
6. Retroactive effect on what is open when it is switched on: only what comes in afterwards (recommended); the backlog goes through the batch.
7. Kategorie from the decision port (a model): not a basis (recommended), in line with the rule that a model never books alone without a Regel or an identical earlier case.

Considered for part 1: one transaction for all items (one refusal would undo every decision, and the Mandant's lock would be held for a minute); a list of excluded Commands (a new Command would be open by default); a batch entry of its own in the log (a second record of the same acts).
