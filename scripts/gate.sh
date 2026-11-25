#!/usr/bin/env bash
# Local merge gate: everything CI would run, on the developer's machine (hosted CI minutes are not
# relied on). Usage: scripts/gate.sh [clone dir]. One summary line per step; stops at the first
# failure. Needs PostgreSQL in DECUMA_DEV_POSTGRES_URL and Node for the app.
set -uo pipefail
cd "${1:-$(dirname "$0")/..}" || exit 2
export DECUMA_DEV_POSTGRES_URL=${DECUMA_DEV_POSTGRES_URL:-postgres://postgres:postgres@127.0.0.1:55432/postgres}
export CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS:-3} CARGO_PROFILE_DEV_DEBUG=line-tables-only CARGO_PROFILE_TEST_DEBUG=line-tables-only
# Wait while the machine is busy (load per core, free memory in GB).
max_load=${GATE_MAX_LOAD:-$(nproc)}
while [ "$(awk '{print int($1)}' /proc/loadavg)" -ge "$max_load" ] || [ "$(free -g | awk '/Mem:/{print $7}')" -lt "${GATE_MIN_FREE_GB:-5}" ]; do
  echo "gate: waiting for load/memory"; sleep 60
done
log=$(mktemp)
trap 'rm -f "$log"' EXIT
step() { local n=$1; shift; if "$@" >"$log" 2>&1; then echo "gate: $n ok"; else echo "gate: $n FAILED"; tail -40 "$log"; exit 1; fi; }
step leakguard python3 scripts/leakguard.py --all
step fmt cargo fmt --all --check
step clippy cargo clippy --workspace --all-targets -- -D warnings
step regelwerk cargo run -q -p decuma-server --bin decuma -- regelwerk-pruefen regelwerk
# The local oracles (scripts/orakel/) need java or docker; without them the format cases that use
# them are listed as skipped.
if command -v java >/dev/null 2>&1 || command -v docker >/dev/null 2>&1; then
  export DECUMA_ORAKEL=1
else
  echo "gate: oracles skipped (no docker/java)"
fi
step domain-cases cargo test -q -p decuma-meldung --test cases
grep -E "^(domain cases|oracle cases|format cases|invariants|coverage)" "$log" | sed 's/^/gate: /'
# cargo nextest runs the test binaries in parallel, each test in its own process (.config/nextest.toml);
# the two harness = false targets it cannot list run with cargo test: `cases` above, `katalog` here.
if cargo nextest --version >/dev/null 2>&1; then
  step cargo-test bash -c 'cargo nextest run --workspace --no-fail-fast && cargo test -q -p decuma-einkommensteuer --test katalog && cargo test -q --workspace --doc'
  grep -E "^ *Summary" "$log" | sed 's/^ */gate: cargo nextest /'
else
  step cargo-test cargo test --workspace --no-fail-fast
  grep -hE "^test result" "$log" | awk '{p+=$4; f+=$6} END {print "gate: cargo " p " passed, " f " failed"}'
fi
step sdk-drift scripts/sdk.sh check
step app bash -c 'cd app && npm ci --silent && npm run check && npm run build'
step playwright bash -c 'DECUMA_REQUIRE_APP=1 cargo build -q -p decuma-server --bin decuma && cd app && npm test -- --workers=2 --reporter=line'
tail -3 "$log" | grep -E "passed|failed" | sed 's/^/gate: playwright /'
step sdk scripts/sdk.sh test
echo "gate: all green at $(git rev-parse --short HEAD)"
