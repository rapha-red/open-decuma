#!/usr/bin/env bash
# Local test levels (docs/verification.md):
#   quick    pure unit tests, the case files and catalogs, coverage and invariants; no database.
#            The loop of whoever changes domain logic: seconds once built.
#   changed  fmt, clippy and the tests of the crates changed against origin/main and of every crate
#            depending on them (cargo nextest rdeps); minutes. The loop before reporting.
#   full     the merge gate: scripts/gate.sh (leakguard, fmt, clippy, Regelwerk, all tests, app, Playwright).
#   sdk      the SDKs regenerated without a difference, their tests against a seeded `decuma dev`.
#   selfhost the image without ERiC and the compose smoke test (builds the image: minutes).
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
  changed)
    base=$(git merge-base HEAD "${BASE:-origin/main}")
    pkgs=$(git diff --name-only "$base" -- crates sdk/rust regelwerk | sed -nE 's#^crates/([^/]+)/.*#\1#p; s#^sdk/rust/.*#decuma-sdk#p; s#^regelwerk/.*#decuma-regelwerk#p' | sort -u)
    [ -n "$pkgs" ] || { echo "changed: no crate changed"; exit 0; }
    echo "changed: $(echo $pkgs)"
    cargo fmt --all --check
    cargo clippy $(printf -- '-p %s ' $pkgs) --all-targets -- -D warnings
    expr=$(printf 'rdeps(%s) | ' $pkgs); expr=${expr% | }
    cargo nextest run --workspace --no-fail-fast -E "$expr"
    cargo test -q -p decuma-meldung --test cases
    ;;
  full) exec scripts/gate.sh ;;
  sdk) scripts/sdk.sh check && scripts/sdk.sh test ;;
  selfhost) exec scripts/selfhost-check.sh ;;
  # E-Bilanz: Arelle 2.47.5 (DECUMA_ARELLE or arelleCmdLine on the PATH) with the taxonomy 6.9 fetched
  # by scripts/ebilanz-taxonomie.py; without it the E-Bilanz cases print the reason and run the pre-check only.
  oracles) DECUMA_ORAKEL=1 cargo test -q -p decuma-meldung --test cases ;;
  *) echo "usage: scripts/test.sh quick|changed|full|oracles|sdk|selfhost" >&2; exit 2 ;;
esac
