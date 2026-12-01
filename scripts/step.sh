# Sourced by the test scripts: `step <name> <command...>` runs one step with its output in a log and
# prints exactly one result line, so a wrapper, a pipe or `| tail` cannot hide a failure:
#   <prefix>: <name> ok 12s, <its summary: tests run/passed, cases, browser tests>
#   <prefix>: <name> FAILED 12s, log <path>   after the failing tests or errors (or the log tail), so
#                                             even `| tail -1` of a stopped run shows the failed step
# `step_end` prints the closing line and returns non-zero when any step failed. STEP_STOP=1 stops at
# the first failure (the gate); otherwise every step runs, so one loop shows every problem.
# An oracle that did not run (not configured, SETUP missing) is printed as its own SKIPPED line; in a
# step named oracles* it makes the run end with exit 3: skipped is a finding, never green.
# One named reason is shown as SKIPPED but does not fail the run: ERiC plausibility (stage 3 of the
# ELSTER oracle) needs the library and the installation's own Hersteller-ID, which a development host does
# not have. A data set without a plugin and a library other than the pinned release are findings.
STEP_PREFIX=${STEP_PREFIX:-test} STEP_FAILED="" STEP_SKIPPED="" STEP_RAN=0
STEP_LOGS=${STEP_LOGS:-$(mktemp -d)}
mkdir -p "$STEP_LOGS"

STEP_SKIP='[1-9][0-9]* skipped \((oracle|validator) not configured\)|oracle: SETUP|skipped: oracle not configured|(^|[^0-9])[1-9][0-9]* skipped \(no plugin\)|ERiC not the pinned'
STEP_SKIP_NOTED='skipped \(needs Hersteller-ID\)'

step_summary() {
  # nextest, cargo test (summed), the case runners, Playwright.
  { grep -hE '^ *Summary \[' "$1" | sed -E 's/^ *Summary \[[^]]*\] *//'
    grep -hE '^test result:' "$1" | awk '{p+=$4; f+=$6} END {if (NR) print "cargo test " p " passed, " f " failed"}'
    grep -hE '^(domain cases|oracle cases|oracle cache|format cases|elster fixtures|invariants|coverage|level 3):' "$1"
    grep -hE '^ +[0-9]+ (passed|failed|flaky|skipped)( |$)' "$1" | sed -E 's/^ +//; s/ \(.*//'
  } | paste -sd ';' | sed 's/;/; /g'
}

step_failures() {
  # The failing tests or the first errors, each once; without one of them the end of the log.
  local hits
  hits=$(grep -hE '^ +(FAIL|TIMEOUT|SIGSEGV|SIGABRT|SIGKILL|LEAK-FAIL) \[|^test .* \.\.\. FAILED$|^FAILED |^ +[0-9]+\) \[|^error(\[E[0-9]+\])?:|^Diff in |svelte-check found|^Error:|Error: ' "$1" |
    sed -E 's/^( +(FAIL|TIMEOUT|SIGSEGV|SIGABRT|SIGKILL|LEAK-FAIL)) \[[^]]*\]/\1/; s/ ─+$//' | awk '!seen[$0]++' | head -40)
  if [ -n "$hits" ]; then echo "$hits"; else tail -25 "$1"; fi
}

step() {
  local n=$1 s=$SECONDS log=$STEP_LOGS/$1.log sum
  shift
  STEP_RAN=$((STEP_RAN + 1))
  if "$@" >"$log" 2>&1; then
    sum=$(step_summary "$log")
    echo "$STEP_PREFIX: $n ok $((SECONDS - s))s${sum:+, $sum}"
    if grep -qE "$STEP_SKIP" "$log"; then
      grep -hE "$STEP_SKIP" "$log" | awk '!seen[$0]++' | head -10 | sed "s/^/$STEP_PREFIX: $n SKIPPED oracle: /"
      case $n in oracles*) STEP_SKIPPED+=" $n" ;; esac
    fi
    grep -hE "$STEP_SKIP_NOTED" "$log" | awk '!seen[$0]++' | head -10 | sed "s/^/$STEP_PREFIX: $n SKIPPED (not failing): /"
  else
    step_failures "$log" | sed 's/^/    /'
    echo "$STEP_PREFIX: $n FAILED $((SECONDS - s))s, log $log"
    STEP_FAILED+=" $n"
    [ "${STEP_STOP:-0}" = 1 ] && step_end
    return 0
  fi
}

step_end() {
  if [ -n "$STEP_FAILED" ]; then
    echo "$STEP_PREFIX: FAILED:$STEP_FAILED ($STEP_RAN steps, $SECONDS s; logs in $STEP_LOGS)"
    exit 1
  fi
  if [ -n "$STEP_SKIPPED" ]; then
    echo "$STEP_PREFIX: SKIPPED oracles in:$STEP_SKIPPED, the other steps ok ($STEP_RAN steps, $SECONDS s; logs in $STEP_LOGS)"
    exit 3
  fi
  echo "$STEP_PREFIX: all $STEP_RAN steps ok in $SECONDS s${1:+ $1}"
}
