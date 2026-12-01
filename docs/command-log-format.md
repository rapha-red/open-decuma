# Command-Log format, version 1

Every Mandant has one chain of Command-Log entries; every Account has one chain of the same format for the Commands without a Mandant (registration, sign-in, creating a Mandant). A third party can verify an exported chain with `scripts/verify_chain.py`, which does not use the product code.

## Entry object

Each entry is hashed as this JSON object:

| Key | Value |
|---|---|
| `v` | `1`, the format version |
| `mandant_id` or `account_id` | the UUID of the chain's owner, lower-case with hyphens |
| `seq` | sequence number, integer, starting at 1 without gaps |
| `at` | instance time of the Command, RFC 3339 in UTC with exactly six fractional digits and `Z` (`2026-01-10T09:00:00.000000Z`) |
| `actor` | object with `kind` (`human`, `api_schluessel`, `regel`, `agent`, `system`) and the id (`account_id` for a human, `name` for the installation itself, `id` otherwise) |
| `command` | the stable name of the Command |
| `payload` | the payload as JSON, every secret field replaced by the string `[secret]` |
| `result` | the result as JSON, secret fields replaced the same way |
| `freigabeklasse` | `ledger_write`, `filing`, `money`, `external_communication`, `bulk_correction`, `submission`, `administration`, or `null` (exports and Commands of persons) |
| `begruendung` | string or `null` |
| `prev` | the hash of the previous entry in lower-case hex; 64 zeros for the first entry |
| `origin` | only when the caller set one: `{kind, id, display_name}` (strings), who or what the call came from beyond its Actor (an automation, an integration); an entry without an origin has no `origin` key, so its hash is the same as before the key existed |
| `batch_id` | only for an item of a batch (`command.batch`, ADR 0056) and what it ran inside: the UUID all items of that batch share; without one there is no key, as for `origin` |

Amounts are strings (`"100.00"`), never JSON numbers with a fraction. The idempotency key is stored next to the entry and is not hashed, with `payload_hash`: SHA-256 over the key, a zero byte and the canonical JSON of the unredacted payload, which a repeat of the key is compared with (another secret field under the same key is a conflict).

## Hash

`hash = SHA-256(JCS(entry))`, where JCS is the JSON Canonicalization Scheme of RFC 8785 (keys sorted, no whitespace, UTF-8). The stored `hash` and `prev_hash` are the raw 32 bytes; exports give them in hex.

## Verification

Walk the entries in order of `seq`. The first entry whose `seq` is not the previous plus one is a **gap**; whose `prev` is not the hash of the previous entry is a **previous** fault; whose recomputed hash differs from the stored one is a **content** fault. The query `history.check` (and `account.history.check` for an Account) reports the first fault with its sequence number.
