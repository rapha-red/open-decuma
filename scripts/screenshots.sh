#!/bin/sh
# The README screenshots (docs/assets/ustva.png, uebersicht.png) from the built app and binary:
# app/scripts/screenshots.ts. Needs DECUMA_DEV_POSTGRES_URL and a Playwright Chromium
# (cd app && npx playwright install chromium).
set -eu
cd "$(dirname "$0")/.."
(cd app && npm run -s build)
cargo build -q -p decuma-server --bin decuma
cd app && node scripts/screenshots.ts
