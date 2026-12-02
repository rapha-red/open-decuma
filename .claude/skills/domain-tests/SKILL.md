---
name: domain-tests
description: Prove that bookkeeping, tax calculation, filings and Fristen are correct with the domain test kit (case files, invariants, coverage matrix). Use before and while changing any domain logic or rule data, when an audit finds a bug, when porting a case catalog, and to write the proof of testing into a report or PR.
---

# Domain tests

Done when the case suite prints `domain cases: N passed, 0 failed`, `invariants: ... 0 failed`, a coverage line without failures, and your report carries the proof block below. Design: `docs/adr/0038-domain-test-kit.md`; what is verified and how, for users and auditors: `https://decuma.de/en/docs/developers/verification`.

## When

- Any change to the engine (Meldung, Journal derivation, payments, Fristen, Kleinunternehmer limits) or to rule data (`regelwerk/`).
- Every bug an audit finds becomes a case first.
- No tests for trivia; DB integration tests stay one per acceptance criterion.

## Run it locally

Testing runs on your own machine; hosted CI minutes are not relied on. Which level to run when (L0 check, L1 affected, L2 full gate before a merge, L3 scenarios and oracles): skill `testing`. Report the summary lines.

```
scripts/test.sh quick      # in the loop: pure unit tests, cases, catalogs, coverage, invariants (seconds, no database)
scripts/test.sh affected   # before reporting: everything your diff can affect (skill testing)
scripts/test.sh oracles    # when a format writer changed: the slow format oracles
UPDATE_SNAPSHOTS=1 cargo test -p decuma-meldung --test cases   # rewrite coverage.md and golden files
DECUMA_KATALOG_REPO=<checkout> scripts/katalog-port.sh <commit> # re-port the kb catalogs; the diff shows changed cases
```

`DECUMA_SEED=<n>` reproduces a failed invariant. Wrong summary text, stale `docs/testing/coverage.md` or an uncovered item fail the run.

## TDD loop

1. Find the rule in the kb (skill `tax-domain-knowledge`): document, section, norm with URL. Nothing from memory.
2. Write the failing case in `tests/cases/<domain>/<topic>.toml` (template below). One case per equivalence class; synthetic values written fresh; round and non-round amounts, period boundaries, Storno where they change the outcome.
3. Run the suite: the new case fails with its diff.
4. Implement in the engine (pure function, the async layer only reads the database).
5. Green; then `UPDATE_SNAPSHOTS=1` to regenerate the coverage matrix and check that the item you touched now lists your case.

If the kb gives no number, compute it from the norm the kb quotes and write the step into `herleitung`; if the norm does not settle it either, the case expects a refusal (`erwartet_ablehnung`) or a blocked Meldung (`erwartet_status = "nicht_berechenbar"`).

A case that disagrees with the engine is settled at the source, never by changing the expected value to what the code does: keep the expectation, mark it `bekannt_abweichend = "<reason>"` (own cases) or add it to the catalog's `abweichungen.toml` with `urteil` (`fix_engine`, `rueckfrage`, `produktentscheidung`, `nicht_gebaut`, `nicht_vergleichbar`) and `herleitung` (our derivation), and report it.

## Case template

```toml
[[fall]]
id = "ustva.<topic>.<class>"          # stable, never reused
titel = "Short German title of the business event"
klasse = "the equivalence class in one line"
quelle_kb = "umsatzsteuer/<doc>.md#<section>"
norm = "§ 13 Abs. 1 Nr. 1 Buchst. a UStG"
norm_url = "https://www.gesetze-im-internet.de/ustg_1980/__13.html"
herleitung = "only when the kb gives the rule but not the number"
[fall.gegeben]
zeitraum = "2026-03"                   # or "2026-Q1"
besteuerungsart = "soll"               # or "ist"; ist_ab, kleinunternehmer, regelbesteuerung_ab, wechsel,
                                       # berichtigt, sondervorauszahlung
[[fall.gegeben.buchung]]
schluessel = "UST_19"
netto = "1000.40"                      # or brutto; steuer = typed tax
tag = "2026-03-02"                     # or leistung, rechnung, erhalten, eingang; beleg groups lines
# bezahlt = "sofort", zahlung = [{ datum = "...", betrag = "..." }], storniert = "2026-04-15"
[fall.erwartet]
werte = { "81" = "1000", "z13.steuer" = "190.08", "z37" = "190.08", "z45" = "190.08", "z48" = "190.08", "83" = "190.08" }
exakt = { "81" = "1000.40" }           # optional
# pruefungen = ["zeitraum_offen:60"] with erwartet_status = "nicht_berechenbar"
# or instead of erwartet: [fall.erwartet_ablehnung] code = "validation", enthaelt = "..."
```

A format case: `art = "format"`, `[fall.gegeben] format = "ustva-werte"` with `werte = [["81", "1000"], ...]`, or `format = "xrechnung"` with `datei = "tests/fixtures/..."`; `[fall.erwartet] gueltig = true`, or for a mutation `regel = "<rule>"`.

`werte` is the whole Meldungsstand: every field with a value plus Kennzahl 83. Domains `fristen` (zeitraum or fristende, land or `alle`, dauerfristverlaengerung, heute) and `kleinunternehmer` (gesamtumsatz, gesamtumsatz_vorjahr, gruendungsjahr) follow the same pattern; see their files. Ported catalogs live in `tests/cases/katalog/` in the catalog's own format; keep their ids, rewrite prose, map treatments to keys only in `crates/decuma-meldung/tests/cases/katalog.rs`. Format cases (`art = "format"`) state a validator's verdict; without a configured validator they are counted and skipped.

## Definition of done: every available oracle

A format writer or a calculation is done only when every oracle that exists for it has run locally (nothing of it is committed or sent):

- [ ] Case files for every equivalence class, from the kb and the norm; the ported case catalog of the kb for that domain, disagreements recorded.
- [ ] Official schemas and rule lists (fetched at test time in a private or local run, never committed); in this repository the level-1 structure check written from the documented field formats (`ustva-werte`).
- [ ] ELSTER: the official library on a local machine, validation without sending (never in the repository or an image, no credentials logged).
- [ ] BMF calculators: through recorded case catalogs or a run started by hand, never a live dependency.
- [ ] E-Rechnung: KoSIT validator (XRechnung), Mustang and veraPDF (ZUGFeRD) through `scripts/orakel/e-rechnung-pruefen.sh` (format cases `xrechnung`, `zugferd` with `datei`; `DECUMA_ORAKEL=1`, set by `scripts/gate.sh` when java or docker exists); no JDK installed on shared hosts.
- [ ] E-Bilanz: Arelle with the taxonomy fetched at test time, plus own checks (Mussfelder, Aktiva = Passiva).
- [ ] BZSt or VIES: only with synthetic or own numbers.
- [ ] A golden file per writer (`golden()` in the runner).

Name every oracle that could not run and why in the proof.

## Reading the output

- `domain cases: N passed, M failed, K known deviations (ustva: a, ...)`; each failure prints `FAILED <id> [<source>]` and the diff.
- `oracle cases: N ported, P pass, F disagree (ids)`.
- `format cases: N checked (validators: ...), M skipped (validator not configured)`; the level-1 record check also runs on the Meldungsstand of every computed case.
- `invariants: N passed, M failed`.
- `coverage: X/Y items, allowlist Z, no rule yet W`; the table is `docs/testing/coverage.md`.

## Proof format

Put this block into every report or PR that touches domain logic or rule data:

```
domain cases: N passed, 0 failed, K known deviations
oracle cases: N ported, P pass, F disagree
format cases: N checked, M skipped
invariants: N passed, 0 failed
coverage: X/Y items, allowlist Z, no rule yet W
oracles: <name> accepted N / rejected-as-expected M; not available: <name> (reason)
new cases: <ids>
audit findings turned into cases: <ids or none>
known deviations added: <ids with one-line reason, or none>
```

Copy the lines from the run's own output; a wrapper's exit code is not evidence.
