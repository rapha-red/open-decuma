# CONTEXT

The knowledge base moved to the private repository `decuma-plugin` (2026-11-22); the rules below apply there. This repository keeps code, rule data with its primary sources, ADRs and tests.

## Knowledge rules (Open Knowledge Format v0.2)

- Knowledge lives in `kb/`; data (CSV, documents, exports) never does.
- Frontmatter is exactly `type` (table below), `title`, `description`, `tags`, `status` (`draft | stable | deprecated`).
- Every legal statement cites its source in a `## Quellen` section with URL and retrieval date.
- Every directory has an `index.md` (headings and `* [Title](/path.md) - description` entries only); `kb/log.md` records each change.
- Validate there: `python3 scripts/check_okf.py kb` (0 errors) and `python3 scripts/leakguard.py --all` (0 findings).

## Where things live

| Path | Holds |
|---|---|
| `docs/adr/` | Decisions (architecture, license, product scope) |
| `scripts/` | `leakguard.py` (public-repo guard) |
| `tests/` | Tests; `tests/fixtures/` synthetic data only |

## Types in use here

| `type` | For |
|---|---|
| Recherche | Legal analysis of one question: norms, administrative guidance, sources |
| Legal Rule | One norm and its consequences |
| Guide | Explanation of a topic (Kontenrahmen, GoBD, E-Rechnung) |
| Decision Table | Rule table, e.g. Umsatzsteuer cases by supplier and service |
| Playbook | Executable procedure, step by step |
| Calendar | Deadline calendar |
