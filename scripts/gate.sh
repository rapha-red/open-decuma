#!/usr/bin/env bash
# The merge gate (L2): every check on the developer's machine; there is no hosted CI.
# Usage: scripts/gate.sh [clone dir]. One summary line per step (scripts/step.sh); stops at the first
# failure. Needs PostgreSQL in DECUMA_DEV_POSTGRES_URL and Node for the app.
#   GATE_PLAYWRIGHT=1  adds the browser tests (desktop and phone: it sets PW_PHONE=1; PW_WORKERS, default 2). Off by default:
#                      browser tests run on demand.
#   GATE_JOBS          cargo build jobs (default CARGO_BUILD_JOBS or 3).
#   GATE_LOCK=<file>   one gate at a time on a shared host (flock on that file).
# The oracles (scripts/orakel/) run when java or docker is there; Arelle from DECUMA_ORAKEL_PYTHON.
set -uo pipefail
cd "${1:-$(dirname "$0")/..}" || exit 2
export DECUMA_DEV_POSTGRES_URL=${DECUMA_DEV_POSTGRES_URL:-postgres://postgres:postgres@127.0.0.1:55432/postgres}
export CARGO_BUILD_JOBS=${GATE_JOBS:-${CARGO_BUILD_JOBS:-3}} CARGO_PROFILE_DEV_DEBUG=line-tables-only CARGO_PROFILE_TEST_DEBUG=line-tables-only
command -v sccache >/dev/null && export RUSTC_WRAPPER=${RUSTC_WRAPPER:-sccache}
if [ -n "${GATE_LOCK:-}" ]; then exec 9>"$GATE_LOCK"; echo "gate: waiting for the gate lock"; flock 9; echo "gate: lock taken"; fi
while [ "$(free -g | awk '/Mem:/{print $7}')" -lt "${GATE_MIN_FREE_GB:-5}" ]; do echo "gate: waiting for memory"; sleep 60; done
STEP_PREFIX=gate STEP_STOP=1 STEP_LOGS=target/gate-logs
. scripts/step.sh
# The app build (Node only) in the background next to leakguard, fmt and clippy. The server embeds
# app/dist (its build.rs watches it and DECUMA_REQUIRE_APP), so every cargo build after app-build sees
# the same dist and env and builds decuma-server once, not again for Playwright.
export DECUMA_REQUIRE_APP=1
(cd app && npm ci --silent && npm run build) >"$STEP_LOGS/app-build.log" 2>&1 &
appb=$!
step leakguard python3 scripts/leakguard.py --all
step docs-twins python3 scripts/docs-twins.py
# The scripts' own tests (leakguard, BMF rates); --history scans every commit (minutes): run it before a push.
step script-tests python3 -m pytest -q tests
step fmt cargo fmt --all --check
step clippy cargo clippy --workspace --all-targets -- -D warnings
app_build_wait() { wait $appb; local rc=$?; cat "$STEP_LOGS/app-build.log"; return $rc; }
step app-build app_build_wait
(cd app && npm run check) >"$STEP_LOGS/app-check.log" 2>&1 &
app=$!
app_wait() { wait $app; local rc=$?; cat "$STEP_LOGS/app-check.log"; return $rc; }
# One build of every test, binary and example. Every cargo call after it selects --workspace: a -p
# selection resolves other dependency features and rebuilt the tree (about 85 s each, five times).
step build cargo test --workspace --no-run
step regelwerk target/debug/decuma check-rule-data regelwerk
step regelwerk-versionen python3 scripts/regelwerk-versionen.py
if command -v java >/dev/null 2>&1 || command -v docker >/dev/null 2>&1; then
  export DECUMA_ORAKEL=1
else
  echo "gate: oracles skipped (no docker/java)"
fi
# --test cases also runs decuma-auswertung's cases (a few seconds; nextest runs it again).
step domain-cases cargo test -q --workspace --test cases
# nextest runs every test in its own process; its default filter leaves out the two harness = false
# targets (.config/nextest.toml): `cases` above, `katalog` here. The workspace has no doctests.
if cargo nextest --version >/dev/null 2>&1; then
  step cargo-test bash -c 'cargo nextest run --workspace --profile full --no-fail-fast && cargo test -q --workspace --test katalog'
else
  step cargo-test cargo test --workspace --no-fail-fast --lib --bins --tests
fi
# The S3 back end of the Belegablage against a throwaway local S3 server (nextest above skips it).
if command -v docker >/dev/null 2>&1; then step s3 scripts/s3-conformance.sh; else echo "gate: s3 conformance skipped (no docker)"; fi
step sdk-drift scripts/sdk.sh check
step app app_wait
if [ "${GATE_PLAYWRIGHT:-0}" = 1 ]; then
  step playwright bash -c "cd app && PW_PHONE=1 npm test -- --workers=${PW_WORKERS:-2} --reporter=line"
else
  echo "gate: playwright skipped (browser tests on demand: GATE_PLAYWRIGHT=1)"
fi
step sdk scripts/sdk.sh test
# A build or generator that rewrites a tracked file (Cargo.lock, a generated reference) leaves the release unreproducible.
step clean-tree bash -c 'd=$(git status --porcelain --untracked-files=no); [ -z "$d" ] || { printf "%s\n" "$d"; echo "tracked files changed by the gate: commit them"; exit 1; }'
step_end "(all green at $(git rev-parse --short HEAD))"
