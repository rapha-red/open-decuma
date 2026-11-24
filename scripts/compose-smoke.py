#!/usr/bin/env python3
"""REST smoke test of an instance started with compose.yaml (`docker compose up -d`): health, an
Account registered and confirmed through the link the server logs without SMTP, a sign-in and one
query. Uses the Python SDK (sdk/python); reaches only the local instance.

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
for _ in range(120):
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

email, passwort = "smoke@example.com", "Smoke-Test-2026!"  # leakguard: allow (throwaway instance)
d = Decuma(url)
d.account_registrieren({"email": email, "passwort": passwort})
logs = subprocess.run(["docker", "compose", "logs", "--no-color", "decuma"], capture_output=True, text=True, check=True)
tokens = re.findall(r"registrieren/bestaetigen\S*?token=([A-Za-z0-9_-]+)", logs.stdout + logs.stderr)
if not tokens:
    sys.exit("no confirmation link in the log of the decuma service")
d.account_email_bestaetigen({"token": tokens[-1]})
d.token = d.sitzung_anmelden({"email": email, "passwort": passwort})["token"]
account = d.account_lesen()
assert account["email"] == email and account["email_bestaetigt"], account
print(f"registered, confirmed, signed in: Account {account['account_id']}")
