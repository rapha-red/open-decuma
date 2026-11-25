#!/usr/bin/env bash
# Test levels L0 and L1 (docs/verification.md, "What runs when"), selected from what changed:
# `git diff <base>...HEAD` plus uncommitted and untracked files.
#   scripts/affected.sh check    [base]   L0: fmt, clippy of the changed crates, app check if the app changed
#   scripts/affected.sh affected [base]   L1: L0, then the tests of the changed crates and every crate that
#        depends on them, the case runners, the Regelwerk check and the oracles where their inputs
#        changed, and the Playwright specs of scripts/affected.map
# base defaults to origin/main. AFFECTED_PLAN=1 prints the selection and runs nothing.
set -euo pipefail
cd "$(dirname "$0")/.."
level=$1 base=${2:-origin/main}
files=$({ git diff --name-only "$base"...HEAD; git diff --name-only HEAD; git ls-files --others --exclude-standard; } | sort -u)
has() { grep -qE "$1" <<<"$files"; }

# Crates: the changed ones, and (L1) every workspace member depending on them, dev-dependencies included.
changed=$(sed -nE 's#^crates/([^/]+)/.*#\1#p; s#^sdk/rust/.*#decuma-sdk#p; s#^regelwerk/.*#decuma-regelwerk#p' <<<"$files" | sort -u)
affected=$(cargo metadata --no-deps --format-version 1 | python3 -c '
import json, sys
members = {p["name"]: {d["name"] for d in p["dependencies"]} for p in json.load(sys.stdin)["packages"]}
hit = set(sys.argv[1:]) & members.keys()
while True:
    more = {n for n, deps in members.items() if deps & hit} - hit
    if not more: break
    hit |= more
print(" ".join(sorted(hit)))' $changed)

# Playwright specs.
specs="" all=""
for f in $files; do
  case $f in
    app/tests/*.spec.ts) specs+=" $(basename "$f" .spec.ts)"; continue ;;
    app/src/screens/*.svelte)
      n=$(basename "$f" .svelte); hit=$({ grep -lis "/$n\b" app/tests/*.spec.ts || true; } | xargs -rn1 basename | sed 's/\.spec\.ts$//' | tr '\n' ' ')
      if [ -n "$hit" ] && ! grep -q "^app/src/screens/$n.svelte " scripts/affected.map; then specs+=" $hit"; continue; fi ;;
  esac
  m=$(awk -v f="$f" '!/^#/ && NF && index(f, $1) == 1 { $1 = ""; print; exit }' scripts/affected.map)
  case "$m" in "" | " *") all=1 ;; " -") ;; *) specs+="$m" ;; esac
done
[ -n "$all" ] && specs=$(ls app/tests/*.spec.ts | xargs -n1 basename | sed 's/\.spec\.ts$//')
specs=$(tr ' ' '\n' <<<"$specs" | grep . | sort -u | tr '\n' ' ' || true)
app=$(has '^(app|openapi)/' && echo 1 || true)
cases=$(has '^(crates|regelwerk|tests/cases)/' && echo 1 || true)
oracles=$(has '^(regelwerk|tests/cases/golden)/' && echo 1 || true)
regel=$(has '^regelwerk/' && echo 1 || true)

echo "$level: base $(git rev-parse --short "$base"), $(wc -w <<<"$files") changed files"
echo "  clippy:     ${changed:-none}" | tr '\n' ' '; echo
[ "$level" = affected ] && {
  echo "  tests of:   ${affected:-none}"
  echo "  cases: ${cases:-no}  regelwerk: ${regel:-no}  oracles: ${oracles:-no}  app check: ${app:-no}"
  echo "  playwright: ${specs:-none}"
}
[ -n "${AFFECTED_PLAN:-}" ] && exit 0

export CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS:-3} CARGO_PROFILE_DEV_DEBUG=line-tables-only CARGO_PROFILE_TEST_DEBUG=line-tables-only
export DECUMA_DEV_POSTGRES_URL=${DECUMA_DEV_POSTGRES_URL:-postgres://postgres:postgres@127.0.0.1:55432/postgres}
cargo fmt --all --check
[ -n "$changed" ] && cargo clippy $(printf -- '-p %s ' $changed) --all-targets -- -D warnings
if [ -n "$app" ] || { [ "$level" = affected ] && [ -n "$specs" ]; }; then (cd app && { [ -d node_modules ] || npm ci --silent; }); fi
[ -n "$app" ] && (cd app && npm run check)
[ "$level" = check ] && { echo "check: ok"; exit 0; }

if [ -n "$affected" ]; then
  # The two harness = false targets cannot be listed by nextest; they run with cargo test below.
  expr=$(printf 'package(%s) | ' $affected); expr="(${expr% | }) & not (binary_id(decuma-meldung::cases) | binary_id(decuma-einkommensteuer::katalog))"
  cargo nextest run --workspace --no-fail-fast --ignore-default-filter -E "$expr"
  grep -qw decuma-einkommensteuer <<<"$affected" && cargo test -q -p decuma-einkommensteuer --test katalog
fi
[ -n "$regel" ] && cargo run -q -p decuma-server --bin decuma -- regelwerk-pruefen regelwerk
if [ -n "$oracles" ]; then DECUMA_ORAKEL=1 cargo test -q -p decuma-meldung --test cases
elif [ -n "$cases" ]; then cargo test -q -p decuma-meldung --test cases; fi
if [ -n "$specs" ]; then
  (cd app && npm run build)
  DECUMA_REQUIRE_APP=1 cargo build -q -p decuma-server --bin decuma
  (cd app && npx playwright test $(printf 'tests/%s.spec.ts ' $specs) --workers="${PW_WORKERS:-2}" --reporter=line)
fi
echo "affected: ok"
