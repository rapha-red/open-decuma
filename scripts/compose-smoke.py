#!/usr/bin/env python3
"""REST smoke test of an instance started with compose.yaml (scripts/selfhost-check.sh starts a
throwaway one): health, the first Account created through the Einrichtungslink (the way of a new
install without SMTP), a sign-in and one query. Uses the Python SDK (sdk/python); reaches only the
local instance. Runs `docker compose` with the environment it is given (project name, passwords).

    python3 scripts/compose-smoke.py [http://127.0.0.1:8080]
"""

import re
import subprocess
import sys
import time
import urllib.request
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent / "sdk" / "python"))
from decuma import Decuma  # noqa: E402

url = sys.argv[1] if len(sys.argv) > 1 else "http://127.0.0.1:8080"
for _ in range(180):
    try:
        with urllib.request.urlopen(f"{url}/health", timeout=2) as r:
            if r.status == 200:
                break
    except OSError:
        pass
    time.sleep(1)
else:
    sys.exit(f"{url}/health did not answer")
print("health ok")

# The link is printed only to a terminal; script(1) gives the command one.
befehl = "docker compose --env-file /dev/null exec decuma decuma einrichtungslink"
aus = subprocess.run(["script", "-qec", befehl, "/dev/null"], capture_output=True, text=True, check=True).stdout
code = re.search(r"code=([A-Za-z0-9]+)", aus)
if not code:
    sys.exit(f"no Einrichtungslink in: {aus}")

email, passwort = "erika.muster@example.com", "Muster-Passwort-2026!"  # leakguard: allow (throwaway instance)
d = Decuma(url)
d.account_registrieren({"email": email, "passwort": passwort, "einrichtungscode": code.group(1)})
d.token = d.sitzung_anmelden({"email": email, "passwort": passwort})["token"]
account = d.account_lesen()
assert account["email"] == email and account["email_bestaetigt"], account
print(f"first Account through the Einrichtungslink, signed in, account.lesen: {account['account_id']}")
