#!/bin/sh
# SPDX-License-Identifier: Apache-2.0
# The SDKs (ADR 0033), part of the local gate (scripts/gate.sh):
#   check  regenerate all three from openapi/openapi.json and fail on any difference in sdk/
#   test   start a throwaway instance with the Muster GmbH seed (`decuma dev`, own database,
#          dropped on exit) and run the test and the example of each language against it. No
#          network beyond the local instance. Needs DECUMA_DEV_POSTGRES_URL; DECUMA_BIN defaults
#          to the debug build (`cargo test --workspace --no-run` builds it).
set -eu
cd "$(dirname "$0")/.."
case "${1:-}" in
  check)
    (cd sdk/typescript && npm ci --silent && npm run -s gen >/dev/null && npm run -s build)
    python3 sdk/generate.py
    # A field named like a keyword is found here, not only by the test against an instance.
    python3 -m compileall -q sdk/python/decuma >/dev/null || { echo "sdk/python does not compile"; exit 1; }
    git diff --exit-code --stat -- sdk || { echo "sdk/ is out of date: run scripts/sdk.sh check and commit"; exit 1; }
    if [ -n "$(git status --porcelain -- sdk)" ]; then git status --porcelain -- sdk; exit 1; fi
    echo "sdk: up to date with openapi/openapi.json"
    ;;
  test)
    # --workspace and the built examples below: the feature set of the gate's one build, so this
    # builds nothing there (a -p selection resolves other features and rebuilds the tree).
    cargo test -q --workspace --no-run
    bin=${DECUMA_BIN:-target/debug/decuma}
    log=$(mktemp)
    "$bin" dev --seed muster-gmbh >"$log" 2>&1 &
    pid=$!
    trap 'kill $pid 2>/dev/null; wait $pid 2>/dev/null; rm -f "$log"' EXIT
    i=0
    until url=$(sed -n 's/^address //p' "$log") && [ -n "$url" ]; do
      i=$((i + 1))
      if [ $i -gt 600 ] || ! kill -0 $pid 2>/dev/null; then cat "$log"; exit 1; fi
      sleep 0.2
    done
    export DECUMA_URL="$url" DECUMA_API_KEY=$(sed -n 's/^api-key //p' "$log")
    echo "instance at $url"
    (cd sdk/python && python3 -m unittest -v tests/test_instanz.py && python3 examples/muster.py)
    (cd sdk/typescript && npm test && node examples/muster.ts)
    cargo test -q --workspace --test instanz -- --include-ignored
    target/debug/examples/muster
    target/debug/examples/agent
    ;;
  *) echo "usage: scripts/sdk.sh check|test" >&2; exit 2 ;;
esac
