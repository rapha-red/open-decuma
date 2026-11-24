# SDKs

Client SDKs for the Decuma API, generated from the OpenAPI document (`../openapi/openapi.json`). Everything in this directory is licensed under the Apache License 2.0 (`LICENSE`), not under the AGPL-3.0 of the rest of the repository (ADR 0002). Design: ADR 0033.

| Directory | Package | Generated part | Core |
|---|---|---|---|
| `typescript/` | `@decuma/sdk` (Node 22.18+, browsers) | `src/api.gen.ts` (openapi-typescript) | `src/index.ts` |
| `python/` | `decuma` (Python 3.11+, no dependency) | `decuma/types.py` (`generate.py`) | `decuma/__init__.py` |
| `rust/` | `decuma-sdk` | `src/types.rs` (`generate.py`) | `src/lib.rs` |

Each SDK has the version of the OpenAPI document. A Command or query is called by name (`command("buchung.buchen", payload)`) or, in Python and Rust, through its generated method (`buchung_buchen(payload)`); a refusal arrives as `Problem` with the stable `code` of ADR 0018.

## Regenerate

After the OpenAPI document changed (`UPDATE_OPENAPI=1 cargo test -p decuma-server --test surfaces`):

```sh
(cd sdk/typescript && npm ci && npm run gen)
python3 sdk/generate.py
```

`scripts/sdk.sh check` does both and fails when the committed SDKs differ; it is a step of the local gate (`scripts/gate.sh`).

## Examples and tests

Each language has one example (`examples/muster.*`) and one test against a local instance with the Muster GmbH seed. `scripts/sdk.sh test` starts a throwaway instance (`decuma dev --seed muster-gmbh`, needs `DECUMA_DEV_POSTGRES_URL`) and runs all of them:

```sh
cargo build -p decuma-server --bin decuma && (cd sdk/typescript && npm ci) && scripts/sdk.sh test
```

Against an instance that is already running, set `DECUMA_URL` and run one example, for example `python3 sdk/python/examples/muster.py`.
