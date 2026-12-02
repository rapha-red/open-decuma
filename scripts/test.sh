#!/usr/bin/env bash
# Local test levels (https://decuma.de/en/docs/developers/verification):
#   quick    pure unit tests, the case files and catalogs, coverage and invariants; no database.
#            The loop of whoever changes domain logic: seconds once built.
#   check [base]     L0, seconds: fmt, clippy of the changed crates, app check if the app changed.
#   affected [base]  L1, minutes: L0 plus the tests, case runners, oracles and Playwright specs that the
#            changes against base (default origin/main) can affect (scripts/affected.sh, affected.map).
#   full     the merge gate: scripts/gate.sh (leakguard, fmt, clippy, Regelwerk, all tests, S3, SDKs, app;
#            Playwright with GATE_PLAYWRIGHT=1).
#   sdk      the SDKs regenerated without a difference, their tests against a seeded `decuma dev`.
#   selfhost the image without ERiC and the compose smoke test (builds the image: minutes).
#   szenarien the scenario runs: synthetic businesses through a year and its change, invariants at
#            every month end (tests/fixtures/szenarien/, needs PostgreSQL; minutes).
#   timing   the wall-clock limits (search, preparing a capture); only on an idle machine, so in no gate.
#   oracles  the case suite with the slow format oracles (scripts/orakel/, cached pinned artefacts; the
#            Python tools such as Arelle from the venv of DECUMA_ORAKEL_PYTHON). An oracle that did not
#            run prints a SKIPPED line and the level exits 3: skipped is never green.
#   level3   the release gate of every Meldung (https://decuma.de/en/docs/developers/verification): every record the case suite yields,
#            validated by the official ELSTER library without sending, one seeded error per Datenart, the
#            record line. Needs DECUMA_ERIC_HOME and DECUMA_ELSTER_HERSTELLER_ID, else it says so and is skipped.
set -uo pipefail
cd "$(dirname "$0")/.."
export CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS:-3} CARGO_PROFILE_DEV_DEBUG=line-tables-only CARGO_PROFILE_TEST_DEBUG=line-tables-only
export DECUMA_DEV_POSTGRES_URL=${DECUMA_DEV_POSTGRES_URL:-postgres://postgres:postgres@127.0.0.1:55432/postgres}
# One result line per step (scripts/step.sh), the last line says ok or names the failed steps.
STEP_PREFIX=${1:-quick} STEP_LOGS=target/test-logs
case "${1:-quick}" in
  quick)
    . scripts/step.sh
    step buchhaltung cargo test -q -p decuma-buchhaltung --lib
    step fristen cargo test -q -p decuma-mandant --lib fristen
    step meldung cargo test -q -p decuma-meldung --lib --test ustva2026
    step lohn cargo test -q -p decuma-lohn
    step cases cargo test -q -p decuma-meldung --test cases
    step_end
    ;;
  check | affected) exec scripts/affected.sh "$@" ;;
  full) exec scripts/gate.sh ;;
  sdk) . scripts/step.sh; step sdk-check scripts/sdk.sh check; step sdk-test scripts/sdk.sh test; step_end ;;
  selfhost) exec scripts/selfhost-check.sh ;;
  # SEPA pain.001: the DK schema through scripts/orakel/sepa-pruefen.py, run by the Python in
  # DECUMA_ORAKEL_PYTHON (a virtual environment with xmlschema; default python3).
  # E-Bilanz: Arelle 2.47.5 (DECUMA_ARELLE or arelleCmdLine on the PATH) with the taxonomy 6.9 fetched
  # by scripts/ebilanz-taxonomie.py; without it the E-Bilanz cases print the reason and run the pre-check only.
  oracles) . scripts/step.sh; step oracles env DECUMA_ORAKEL=1 cargo test -q -p decuma-meldung --test cases; step_end ;;
  level3)
    . scripts/step.sh
    # The day the date rules compare with: after every period and date of the cases.
    export DECUMA_ORAKEL=1 DECUMA_HEUTE=2027-04-15
    s=$(pwd)/target/orakel/eric
    step records cargo test -q -p decuma-meldung --test cases
    step stages-ustva-bilanz bash -c 'scripts/orakel/elster-pruefen.sh "$@"' _ "$s"/UStVA-*/*.xml "$s"/Bilanz-*/*.xml
    step stages-elsterfse bash -c 'scripts/orakel/elsterfse-pruefen.sh "$@"' _ "$s"/KapG-*/*.xml "$s"/EUn-*/*.xml
    step level3 scripts/orakel/eric-pruefen.sh --gate
    # The Mandant's protocol never shows our Hersteller-ID (preview print of every Voranmeldung record).
    step protocol-preview bash -c 'python3 -I scripts/orakel/eric-protokoll-pruefen.py "$@"' _ "$s"/UStVA-*/*.xml
    # The test transmission (by hand only) refuses every change that could reach a real recipient.
    step testversand-refuses python3 -I scripts/orakel/eric-testversand.py --selftest tests/fixtures/elster/ustva-2026.xml
    cat target/test-logs/level3.log
    step_end
    ;;
  szenarien) . scripts/step.sh; step szenarien cargo test -q -p decuma-server --test server szenarien:: -- --ignored --nocapture; step_end ;;
  timing)
    . scripts/step.sh
    step search cargo test -q -p decuma-server --test server reports::search_latency -- --ignored --nocapture
    step capture cargo test -q -p decuma-belege --test capture twelve_megapixels -- --ignored --nocapture
    step_end
    ;;
  *) echo "usage: scripts/test.sh quick|check|affected [base]|full|oracles|level3|sdk|selfhost|szenarien|timing" >&2; exit 2 ;;
esac
