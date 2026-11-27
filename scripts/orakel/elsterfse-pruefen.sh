#!/usr/bin/env bash
# ElsterFSE data sets (KapG, EUn 202401): schema and the rules of the Jahresdokumentation; see
# elsterfse-pruefen.py next to it. Runs it with the oracle Python (DECUMA_ORAKEL_PYTHON: lxml), isolated.
exec "${DECUMA_ORAKEL_PYTHON:-python3}" -I "$(dirname "$0")/elsterfse-pruefen.py" "$@"
