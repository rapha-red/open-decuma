# CONTEXT

This repository keeps code, rule data with its primary sources, ADRs and tests. The knowledge base (Open Knowledge Format v0.2) is kept in a separate repository and is not part of it.

## Where things live

| Path | Holds |
|---|---|
| `docs/adr/` | Decisions (architecture, license, product scope) |
| `docs/src/content/docs/` | The docs site (decuma.de/docs), one page per language in `de/` and `en/`; built with `docs/build.mjs` |
| `regelwerk/` | Rule data, each entry with URL and retrieval date |
| `scripts/` | `leakguard.py` (public-repo guard) |
| `tests/` | Tests; `tests/fixtures/` synthetic data only |
