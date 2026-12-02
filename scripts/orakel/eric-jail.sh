#!/usr/bin/env bash
# eric-jail.sh <dir> <worker>: the product's ERiC worker as `--listen <dir>/worker.sock`, switch `live`,
# inside a user, network and mount namespace of its own from which nothing can leave: no interface but
# loopback, the ELSTER server's name points at a listener on 127.0.0.1:443 of this namespace that takes
# the connection and never answers (a send hangs as on a cut line), or closes it at once while
# <dir>/close exists. Each connection it takes is one line of <dir>/connections: a transmission that
# reached the network. Used by the drills of https://decuma.de/en/docs/developers/verification (crates/decuma-server/tests/filing.rs,
# `drill_`); never by the product. Needs DECUMA_ERIC_HOME. Ending this process ends everything in it.
set -euo pipefail
dir=${1:?usage: eric-jail.sh <dir> <worker>}
worker=${2:?usage: eric-jail.sh <dir> <worker>}
: "${DECUMA_ERIC_HOME:?}"
mkdir -p "$dir/tmp"
chmod 0700 "$dir/tmp"
: > "$dir/connections"
rm -f "$dir/listening"
exec unshare --user --map-root-user --net --mount --propagation private --pid --fork --kill-child -- env DIR="$dir" WORKER="$worker" bash -c '
set -euo pipefail
ip link set lo up
printf "127.0.0.1 localhost\n127.0.0.1 datenannahme.elster.de\n" > "$DIR/hosts"
printf "nameserver 127.0.0.1\n" > "$DIR/resolv.conf"
mount --bind "$DIR/hosts" /etc/hosts
mount --bind "$DIR/resolv.conf" /etc/resolv.conf
python3 -I -c "
import os, socket, sys, threading
d = sys.argv[1]
s = socket.socket(); s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1); s.bind((\"127.0.0.1\", 443)); s.listen(16)
open(os.path.join(d, \"listening\"), \"w\").close()
held = []
while True:
    c, _ = s.accept()
    with open(os.path.join(d, \"connections\"), \"a\") as f: f.write(\"1\n\")
    if os.path.exists(os.path.join(d, \"close\")): c.close()
    else: held.append(c)
" "$DIR" &
# Proof before the library is loaded: nothing outside this namespace is reachable.
python3 -I -c "
import socket
for host in (\"1.1.1.1\", \"10.0.0.1\"):
    t = socket.socket(); t.settimeout(2)
    try: t.connect((host, 443))
    except OSError as e:
        if e.errno != 101: raise SystemExit(f\"jail: {host} is not unreachable: {e}\")
    else: raise SystemExit(f\"jail: {host} is reachable\")
print(\"jail: no route out\", flush=True)
"
for _ in $(seq 50); do [ -e "$DIR/listening" ] && break; sleep 0.1; done
exec env -i DECUMA_ERIC_HOME="$DECUMA_ERIC_HOME" DECUMA_ERIC_MODE=live TMPDIR="$DIR/tmp" "$WORKER" --listen "$DIR/worker.sock"
'
