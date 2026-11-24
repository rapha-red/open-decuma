#!/bin/sh
# SPDX-License-Identifier: Apache-2.0
# Starts a throwaway instance with the Muster GmbH seed (`decuma dev`, own database, dropped on
# exit) and runs the SDK test of each language and the three examples against it. No network
# beyond the local instance. Needs DECUMA_DEV_POSTGRES_URL; DECUMA_BIN defaults to the debug build.
set -eu
cd "$(dirname "$0")/.."
bin=${DECUMA_BIN:-target/debug/decuma}
log=$(mktemp)
"$bin" dev --seed muster-gmbh >"$log" 2>&1 &
pid=$!
trap 'kill $pid 2>/dev/null; wait $pid 2>/dev/null; rm -f "$log"' EXIT
i=0
until url=$(sed -n 's/^address //p' "$log") && [ -n "$url" ]; do
  i=$((i + 1))
  if [ $i -gt 300 ] || ! kill -0 $pid 2>/dev/null; then cat "$log"; exit 1; fi
  sleep 0.2
done
export DECUMA_URL="$url"
echo "instance at $url"
(cd sdk/python && python3 -m unittest -v tests/test_instanz.py && python3 examples/muster.py)
(cd sdk/typescript && npm test && node examples/muster.ts)
cargo test -p decuma-sdk -- --ignored
cargo run -q -p decuma-sdk --example muster
