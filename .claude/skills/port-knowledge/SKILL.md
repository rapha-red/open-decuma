---
name: port-knowledge
description: Move knowledge from the private repos (decuma-personal, decuma) into this public repo without leaking anything. Use for "übernehmen nach open-decuma", "publish this kb doc", "make this public", or copying any file or text from a private repo.
---

# Port knowledge into open-decuma

Done when the ported text reads as if written for strangers, and `scripts/leakguard.py --all`, `--history` and the staged commit identity all report 0 findings with the private denylist loaded ("with denylist" in the summary line).

## Steps

1. **Read the source, write new text.** Never copy a file unchanged. Drop every section about the concrete case ("Anwendung auf ...", Referenzfall, open points about the case); keep the rules and the primary sources.
2. **Generalize.** Replace company, person, customer, supplier, adviser, product and place names with categories ("a US AI-API provider", "the former adviser" becomes nothing). Remove identifiers, addresses, e-mails, file paths into private data and references to private scripts or todo files.
3. **Re-synthesize examples.** A synthetic example must not mirror the real one: change amounts, dates and the sequence of events, not just the names (lesson from 2026-11-21: a "Muster GmbH" example still carried the real amounts and months).
4. **Gate.** `git add` the files, then `python3 scripts/leakguard.py --all`; fix every finding by removing or generalizing, use `leakguard: allow` only on obviously fake identifiers. Grep for amounts and dates of the source case as a second check; the denylist does not know them.
5. **Commit identity.** This repo commits as `Decuma <...@users.noreply.github.com>` (repo-local git config); the staged check fails on a private name or e-mail. Run `--history` before every push.

The denylist lives only in `decuma-personal/config/leak-denylist.txt` and the CI secret; never copy it, print it or quote its terms here.
