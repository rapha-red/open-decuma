"""Verify the export of a Mandant (mandant.export) from the ZIP alone, without the product code.

Usage: python3 scripts/verify_export.py <export.zip>
Checks that every file is listed in manifest.json with its SHA-256 and size, that no file is
missing or extra, and that the Command-Log in verlauf/command_log.jsonl forms an unbroken hash
chain (format: https://decuma.de/en/docs/developers/architecture#command-log-format-version-1, checked by verify_chain.py).
Output: one line per finding, then a summary; exit code 0 when everything holds, 1 otherwise.
An export without payroll (manifest: payroll_included false) is never complete: its files and the
entries of its Command-Log are checked one by one, and the exit code is 3 when they hold.
"""
import hashlib
import json
import sys
import zipfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from verify_chain import verify  # noqa: E402


def main(path: str) -> int:
    findings = []
    with zipfile.ZipFile(path) as z:
        manifest = json.loads(z.read("manifest.json"))
        listed = {e["pfad"]: e for e in manifest["dateien"]}
        present = {n for n in z.namelist() if n != "manifest.json"}
        for name in sorted(present - listed.keys()):
            findings.append(f"{name}: not in the manifest")
        for name in sorted(listed.keys() - present):
            findings.append(f"{name}: in the manifest but missing")
        for name in sorted(present & listed.keys()):
            data = z.read(name)
            if hashlib.sha256(data).hexdigest() != listed[name]["sha256"] or len(data) != listed[name]["groesse"]:
                findings.append(f"{name}: SHA-256 or size differs from the manifest")
        lines = z.read("verlauf/command_log.jsonl").decode("utf-8").splitlines()
    # Any of its marks makes it a part, whatever the others say.
    part = manifest.get("payroll_included") is False or manifest.get("complete") is False
    part = part or "without_payroll" in manifest or "OHNE-LOHN.txt" in present
    chain = verify(lines, out=lambda *a: None, part=part)
    if chain:
        findings.append("verlauf/command_log.jsonl: the hash chain is broken")
    for f in findings:
        print(f)
    entries = sum(1 for line in lines if line.strip())
    log = f"{entries} entries checked one by one" if part else f"chain of {entries} entries"
    print(f"{len(listed)} files, {log}: " + ("ok" if not findings else f"{len(findings)} finding(s)"))
    if part:
        print("NOT COMPLETE: payroll is left out of this export (made without the right \"Sieht Lohn\").")
    return 1 if findings else 3 if part else 0


if __name__ == "__main__":
    if len(sys.argv) != 2:
        print(__doc__)
        sys.exit(2)
    sys.exit(main(sys.argv[1]))
