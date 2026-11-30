#!/usr/bin/env bash
# ELSTER data sets against ERiC's plausibility check without sending (stage 3); see eric-pruefen.py next to it.
exec "${DECUMA_ORAKEL_PYTHON:-python3}" -I "$(dirname "$0")/eric-pruefen.py" "$@"
