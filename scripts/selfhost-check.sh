#!/bin/sh
# Self-hosting checks (issue #43, https://decuma.de/en/docs/self-hosting), local (hosted CI is not used):
#   1. the image holds no ERiC file (scripts/image-ohne-eric.sh), and the check finds a planted one;
#   2. compose.yaml starts an instance that passes the REST smoke test (scripts/compose-smoke.py).
# Builds the image (the first build compiles for 10 to 30 minutes). The compose project is a
# throwaway one (own name, port and volumes, removed at the end); a .env in the checkout is
# ignored. Reaches nothing beyond the local instance once the base images are pulled.
#   scripts/selfhost-check.sh [port, default 18080]
set -eu
cd "$(dirname "$0")/.."
export COMPOSE_PROJECT_NAME=decuma-selbsttest DECUMA_PORT="${1:-18080}" DECUMA_BUILD_JOBS="${CARGO_BUILD_JOBS:-3}"
export POSTGRES_PASSWORD="$(openssl rand -hex 16)" DECUMA_OWNER_PASSWORD="$(openssl rand -hex 16)" DECUMA_APP_PASSWORD="$(openssl rand -hex 16)"
dc() { docker compose --env-file /dev/null "$@"; }

docker build -q --build-arg JOBS="$DECUMA_BUILD_JOBS" -t decuma:local . >/dev/null
scripts/image-ohne-eric.sh decuma:local
printf 'FROM decuma:local\nUSER root\nRUN mkdir -p /opt/eric/lib && touch /opt/eric/lib/libericapi.so\n' \
  | docker build -q -t decuma:planted - >/dev/null
if scripts/image-ohne-eric.sh decuma:planted >/dev/null; then echo "the ERiC check missed a planted file"; exit 1; fi
docker rmi -f decuma:planted >/dev/null
echo "the ERiC check finds a planted file"

trap 'dc down -v >/dev/null 2>&1' EXIT
dc up -d
python3 scripts/compose-smoke.py "http://127.0.0.1:$DECUMA_PORT" || { dc logs --tail 50 decuma; exit 1; }
echo "selfhost: all checks passed"
