#!/usr/bin/env bash
# ELSTER data sets (UStVA, ZMDO, E-Bilanz envelope; documentation of the pinned ERiC release): schema and the rules of the
# Jahresdokumentation; see elster-pruefen.py next to it. Runs it with the oracle Python (DECUMA_ORAKEL_PYTHON: lxml), isolated.
exec "${DECUMA_ORAKEL_PYTHON:-python3}" -I "$(dirname "$0")/elster-pruefen.py" "$@"
