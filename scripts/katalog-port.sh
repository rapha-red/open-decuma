#!/usr/bin/env bash
# Regenerates tests/cases/katalog*/ from the knowledge-base catalogs at a commit (see katalog-port.py).
exec python3 "$(dirname "$0")/katalog-port.py" "$@"
