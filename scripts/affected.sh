#!/usr/bin/env bash
# Test levels L0 and L1 (https://decuma.de/en/docs/developers/verification, "What runs when"), selected from what changed against
# base (committed, uncommitted and untracked files) by scripts/affected.py, which prints the plan and why.
#   scripts/affected.sh check    [base]   L0: fmt, clippy of the changed crates, app check if the app changed
#   scripts/affected.sh affected [base]   L1: L0, then the tests of the changed crates and every crate that
#        depends on them (a changed test file alone: that test binary), the case runners, the Regelwerk
#        check and the oracles where their inputs changed, and the Playwright specs the change reaches
#        (desktop project; PW_PHONE=1 adds the phone project, which L2 always runs)
# base defaults to origin/main. AFFECTED_PLAN=1 prints the selection and runs nothing.
# Every step prints one result line (scripts/step.sh); the last line says ok or names the failed steps.
set -uo pipefail
cd "$(dirname "$0")/.."
level=$1 base=${2:-origin/main}
sel=$(python3 scripts/affected.py "$level" "$base") || { echo "$level: the selection FAILED (scripts/affected.py)"; exit 2; }
eval "$sel"
[ -n "${AFFECTED_PLAN:-}" ] && exit 0

export CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS:-3} CARGO_PROFILE_DEV_DEBUG=line-tables-only CARGO_PROFILE_TEST_DEBUG=line-tables-only
export DECUMA_DEV_POSTGRES_URL=${DECUMA_DEV_POSTGRES_URL:-postgres://postgres:postgres@127.0.0.1:55432/postgres}
STEP_PREFIX=$level STEP_LOGS=target/affected
. scripts/step.sh
step fmt cargo fmt --all --check
[ -n "$clippy" ] && step clippy cargo clippy $(printf -- '-p %s ' $clippy) --all-targets -- -D warnings
if [ "$app" = 1 ] || { [ "$level" = affected ] && [ -n "$specs" ]; }; then
  [ -d app/node_modules ] || step npm-ci bash -c 'cd app && npm ci --silent'
fi
[ "$app" = 1 ] && step app-check bash -c 'cd app && npm run check'
# The docs: every page in German and English (no build; the drift of the generated references is a server test).
git diff --name-only "$(git merge-base "$base" HEAD)" -- docs/src | grep -q . && step docs-twins python3 scripts/docs-twins.py
git diff --name-only "$(git merge-base "$base" HEAD)" -- scripts/affected.py scripts/affected.map | grep -q . && step affected-selftest python3 scripts/affected.py selftest "$base"
# A Regelwerk version never changes in place (ADR 0016): against base and the merge base.
if [ "$regel" = 1 ] || git diff --name-only "$(git merge-base "$base" HEAD)" -- scripts/regelwerk-versionen.py | grep -q .; then
  step regelwerk-versionen bash -c "python3 scripts/regelwerk-versionen.py selftest && python3 scripts/regelwerk-versionen.py $base \$(git merge-base $base HEAD)"
fi
[ "$level" = check ] && { step_end; exit 0; }

# The app first when browser specs run: the server embeds app/dist (build.rs watches it and
# DECUMA_REQUIRE_APP), so nextest and the Playwright binary share one build of decuma-server.
if [ -n "$specs" ]; then
  export DECUMA_REQUIRE_APP=1
  step app-build bash -c 'cd app && npm run build'
fi
# Every cargo build below selects --workspace, as the gate does: one feature set, so the steps share
# one build (a -p selection resolves other dependency features and built the tree again per step and
# per selection). The first run in a clone builds every test target; later runs build what changed.
[ -n "$nextest$specs" ] || [ "$regel" = 1 ] && step build cargo test --workspace --no-run
[ -n "$nextest" ] && step nextest cargo nextest run --workspace --no-fail-fast --ignore-default-filter -E "$nextest"
[ "$katalog" = 1 ] && step katalog cargo test -q --workspace --test katalog
[ "$regel" = 1 ] && step regelwerk target/debug/decuma check-rule-data regelwerk
# --test cases also runs decuma-auswertung's cases (seconds).
if [ "$oracles" = 1 ]; then step oracles env DECUMA_ORAKEL=1 cargo test -q --workspace --test cases
elif [ "$cases" = 1 ]; then step cases cargo test -q --workspace --test cases; fi
if [ -n "$specs" ]; then
  # The desktop project only; the phone project (390 px) runs in L2, or here with PW_PHONE=1.
  # shellcheck disable=SC2046
  step playwright bash -c "cd app && npx playwright test $(printf 'tests/%s.spec.ts ' $specs) $([ "${PW_PHONE:-0}" = 1 ] || echo --project=desktop) --workers=${PW_WORKERS:-2} --reporter=line"
fi
step_end
