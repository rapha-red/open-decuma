#!/usr/bin/env bash
# Local test levels (docs/verification.md):
#   quick    pure unit tests, the case files and catalogs, coverage and invariants; no database.
#            The loop of whoever changes domain logic: seconds once built.
#   check [base]     L0, seconds: fmt, clippy of the changed crates, app check if the app changed.
#   affected [base]  L1, minutes: L0 plus the tests, case runners, oracles and Playwright specs that the
#            changes against base (default origin/main) can affect (scripts/affected.sh, affected.map).
#   full     the merge gate: scripts/gate.sh (leakguard, fmt, clippy, Regelwerk, all tests, app, Playwright).
#   sdk      the SDKs regenerated without a difference, their tests against a seeded `decuma dev`.
#   selfhost the image without ERiC and the compose smoke test (builds the image: minutes).
#   szenarien the scenario runs: synthetic businesses through a year and its change, invariants at
#            every month end (tests/fixtures/szenarien/, needs PostgreSQL; minutes).
#   oracles  the case suite with the slow format oracles (scripts/orakel/, cached pinned artefacts).
set -euo pipefail
cd "$(dirname "$0")/.."
export CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS:-3} CARGO_PROFILE_DEV_DEBUG=line-tables-only CARGO_PROFILE_TEST_DEBUG=line-tables-only
case "${1:-quick}" in
  quick)
    cargo test -q -p decuma-buchhaltung --lib
    cargo test -q -p decuma-mandant --lib fristen
    cargo test -q -p decuma-meldung --lib --test ustva2026
    cargo test -q -p decuma-lohn
    cargo test -q -p decuma-meldung --test cases
    ;;
  check | affected) exec scripts/affected.sh "$@" ;;
  full) exec scripts/gate.sh ;;
  sdk) scripts/sdk.sh check && scripts/sdk.sh test ;;
  selfhost) exec scripts/selfhost-check.sh ;;
  # SEPA pain.001: the DK schema through scripts/orakel/sepa-pruefen.py, run by the Python in
  # DECUMA_ORAKEL_PYTHON (a virtual environment with xmlschema; default python3).
  # E-Bilanz: Arelle 2.47.5 (DECUMA_ARELLE or arelleCmdLine on the PATH) with the taxonomy 6.9 fetched
  # by scripts/ebilanz-taxonomie.py; without it the E-Bilanz cases print the reason and run the pre-check only.
  oracles) DECUMA_ORAKEL=1 cargo test -q -p decuma-meldung --test cases ;;
  szenarien) cargo test -q -p decuma-server --test szenarien -- --ignored --nocapture ;;
  *) echo "usage: scripts/test.sh quick|check|affected [base]|full|oracles|sdk|selfhost|szenarien" >&2; exit 2 ;;
esac
