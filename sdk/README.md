# SDKs

Client SDKs for the Decuma API, generated from the OpenAPI document (`../openapi/openapi.json`). Everything in this directory is licensed under the Apache License 2.0 (`LICENSE`), not under the AGPL-3.0 of the rest of the repository (ADR 0002). Design: ADR 0033.

| Directory | Package | Generated part | Core |
|---|---|---|---|
| `typescript/` | `decuma-sdk` on npm (Node 22.18+, browsers) | `src/api.gen.ts` (openapi-typescript) | `src/index.ts` |
| `python/` | `decuma` on PyPI (Python 3.11+, no dependency) | `decuma/types.py` (`generate.py`) | `decuma/__init__.py` |
| `rust/` | `decuma-sdk` on crates.io | `src/types.rs` (`generate.py`) | `src/lib.rs` |

How to build a harness with them (credentials, tools and dry run, errors, idempotency, paging, files, webhooks): `../https://decuma.de/en/docs/developers/sdks`.

Each SDK has the version of the OpenAPI document. A Command or query is called by name (`command("buchung.post", payload)`) or, in Python and Rust, through its generated method (`buchung_post(payload)`); a refusal arrives as `Problem` with the stable `code` of ADR 0018.

## Regenerate

After the OpenAPI document changed (`UPDATE_OPENAPI=1 cargo test -p decuma-server --test server surfaces::`):

```sh
(cd sdk/typescript && npm ci && npm run gen)
python3 sdk/generate.py
```

`scripts/sdk.sh check` does both and fails when the committed SDKs differ; it is a step of the local gate (`scripts/gate.sh`).

## Examples and tests

Each language has two examples (`examples/muster.*`: sign in and read; `examples/agent.*`: an agent loop with dry run, Begründung and a stop at `needs_human`) and its tests against a local instance with the Muster GmbH seed; the Python and TypeScript tests run the agent example, the Rust one is run by `scripts/sdk.sh test`. `scripts/sdk.sh test` starts a throwaway instance (`decuma dev --seed muster-gmbh`, needs `DECUMA_DEV_POSTGRES_URL`) and runs all of them:

```sh
cargo build -p decuma-server --bin decuma && (cd sdk/typescript && npm ci) && scripts/sdk.sh test
```

Against an instance that is already running, set `DECUMA_URL` (and `DECUMA_API_KEY`, the `api-key` line `decuma dev --seed muster-gmbh` prints, for the agent examples) and run one example, for example `python3 sdk/python/examples/agent.py`.
