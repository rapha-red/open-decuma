# ADR 0061: Delegated decisions and the standing approval of the Voranmeldung

Status: accepted (2026-12-05), built. Narrows the blanket "a person only" mark of decisions on the facts of the books. Builds on ADR 0047 (least privilege), 0052 (Freigabeklassen) and 0056 (batch).

## Context

An agent that runs a Mandant's books over MCP or REST meets a refusal `needs_human` at every decision a person would take on the facts: the answer to a question, whether a line is an asset, the reconciliation of a tax payment for a Voranmeldung filed elsewhere, the facts of a payment provider. The handlers check the Actor's kind ("a person"), so the person can hand none of these to her agent, and the agent learns that a decision is hers only by being refused.

## Decision

- **Three kinds of access.** *Personal*, fixed in code and a closed list: the Account, its password and second factor, the ELSTER certificate, ownership, the team and its rights, deleting the Mandant, the legal texts, creating API-Schlüssel and granting classes, the Freigaberichtlinie and the settings below; marked `HUMAN_INHABER_ONLY`, `NUR_INHABER`, `RunBy::Person` or Account scope. *Delegable decision*: every decision on the facts of the books that is not personal. *Program*: everything else, by Freigabeklasse as before.
- **One switch.** A check that keeps a decision with a person asks `Ctx::decides_as_person`, never the Actor's kind: a person of the Mandant, or an API-Schlüssel the policy names a delegate (`Policy::delegate`, none by default). A Command whose only purpose is such a decision is `RunBy::Decision` (a person or a key); the executor refuses one whose handler never asked, so a forgotten check fails closed.
- **The class `decision`.** Granted to an API-Schlüssel only by the Inhaber (`api_key.create`; a team member and an app connected over OAuth never), revoked with the key, void once its creator is no longer the Inhaber. Its row of the Freigaberichtlinie is set in the column API-Schlüssel only (runs, or asks: then the person decides); a Regel never decides for the person, the Agent proposes.
- **Audit.** A delegated decision needs a rationale (its basis); after the handler the Event `decision.delegated` records the Command, the key, who granted the class and when, the basis, the origin as evidence, the item and its amount. It is reversed with the Commands that exist for it (Storno, unmark).
- **Major decisions** stay the person's: above the Mandant's amount limit (gross amount of the item, which bounds any Vorsteuer or Umsatzsteuer effect; default 1,000.00 EUR, none possible) the switch answers "person", and the refusal names the item, its amount and the limit. Set by the Inhaber only (`delegation.set_major_decisions`).
- **Standing approval of the Voranmeldung.** The Inhaber gives or takes it back in person (`delegation.set_standing_approval`, logged with person and time). With it an API-Schlüssel with the class filing gives the Freigabe of a Voranmeldung (`filing.release`, marked `STANDING_APPROVAL`; `Policy::standing_approval`) as the Inhaber's own act with his tool; the values go with the Event `filing.released_under_standing_approval`, and the transmission protocol follows as before. A Berichtigung of a transmitted Meldung keeps the person's Freigabe unless the Inhaber set otherwise. Through MCP a person's session still never gives a Freigabe. The handling of the ERiC mode is unchanged.
- **Open decisions as a typed list.** `question.groups` lists every open question (`open`) with who decides it (personal, delegable, program), the proposal, reason codes, the answering Command, its line, amount and the document it rests on; `question.precedents` gives the Mandant's earlier answers for the same counterparty and kind; `case.get` names the case's Bankumsätze. Balances, the draft Voranmeldung with its Buchungen and the Beleg pages are the existing reads.

## Considered

- A new Freigabeklasse on each delegable Command: a key with ledger_write would lose what it runs today, and every Command would need two classes.
- Recording a person's stated answer through a program as the person's: it hides who decided.
