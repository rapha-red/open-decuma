# ADR 0060: Dedup hardening for fetched and imported Bankumsätze

Status: accepted (2026-12-02), built. Amends ADR 0027 ("Known lines"). Test first: the cases are written before the code.

## Context

ADR 0027 identifies a line by Bankkonto, booking day, amount, reference text and rank, and by the bank reference where the source gives one. Live reads add two risks. The same payment arrives as a file line and as a fetched line, and banks wrap the reference text differently in each (one source joins wrapped lines with "; ", the other does not), so the two lines get different identities and the payment appears twice. And a daily read with overlap meets the same lines every day.

## Decision

- **Normalised reference text** in the identity: whitespace runs and line-wrap separators (`"; "`, newlines) collapsed to one space, case folded, trimmed. Generic, for every bank and format. A migration recomputes the identity of every stored line with the same rule, in one transaction per Mandant, and fails loudly on a collision it cannot resolve.
- **Order of keys**: the bank reference (`entry_reference` of a live read, stable across consents of the same account per the provider's reference) first; the normalised identity second.
- **Fetched lines are resolved silently**: a fetched line without a bank reference that matches held lines on booking day, amount and counterparty (IBAN, else name) is paired with them by rank (first with first; two equal payments on one day stay two). The pairing is counted in the sync result; there is no notification and no hold for a person. The hold of ADR 0027 for possible duplicates stays for file imports only.
- **Overlap**: every delta read starts 7 days before the last delivered day; known lines are counted, not delivered again.
- **Before the bookkeeping start**: lines dated before it are stored and deduplicated like any other but open no Vorgang.
- **Cases**, one per rule: wrapped vs unwrapped text of the same payment; two equal payments on one day from a fetch and a file; a renewal re-reading the overlap; a line without bank reference; a changed amount for a known bank reference (stays a Konflikt, ADR 0027); the migration on held lines.

## Considered

- A hold for every possible duplicate, also for fetched lines: the reads are automatic and the provider's reference is stable; a person confirming duplicates every day is the cost the live read is meant to remove.
- Matching on the transaction id: the provider states it may change between reads.
