#!/usr/bin/env bash
# Regenerates openapi/openapi.json and the CLI and MCP references of the docs (docs/src/generated/)
# from the command registry. Without changes, the same tests are the drift check of the gate.
set -euo pipefail
cd "$(dirname "$0")/.."
UPDATE_OPENAPI=1 cargo test -q -p decuma-server --test server -- surfaces::committed_
