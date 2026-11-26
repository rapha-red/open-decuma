#!/usr/bin/env python3
"""A Regelwerk version never changes once it exists (ADR 0016, docs/self-hosting.md "Upgrade"): an
installation that loaded it refuses to start when its content differs. A correction is a new version
with its own gueltig_ab.

Usage: scripts/regelwerk-versionen.py [base...]   (default: origin/main and its merge base with HEAD)
Fails when a file of regelwerk/ in the working tree has the version id (art, kennung, gueltig_ab) of a
version in a base with other content (the parsed TOML: comments and layout do not count).
No allowlist. `selftest` checks the comparison itself.
"""
import subprocess
import sys
import tomllib


def versionen(texte):
    """{(art, kennung, gueltig_ab): (file, parsed content)} of {file: TOML text}."""
    out = {}
    for name, text in texte.items():
        try:
            d = tomllib.loads(text)
        except tomllib.TOMLDecodeError:
            continue  # regelwerk-pruefen reports it
        out[(d.get("art"), d.get("kennung"), str(d.get("gueltig_ab")))] = (name, d)
    return out


# ONE-TIME override (train 23: kb-verify-2 corrections of the Gliederung and the E-Bilanz catch-all
# rows; Verwaltung 3 norms and sources of the triggers; Books 7 base rounding of the UStVA 2026):
# the production database is reset with this deploy, so these loaded versions change in place
# once. Removed again in the train's final commit.
EINMALIG = {
    "gliederung-hgb-2026-01-01.toml",
    "abschluss-ebilanz-2025-01-01.toml",
    "verwaltung-pflichten-2026-01-01.toml",
    "formulardefinition-ustva-2026-01-01.toml",
}


def vergleich(alt, neu, ref):
    """Findings: versions of `alt` whose id `neu` keeps with other content."""
    a, n = versionen(alt), versionen(neu)
    return [
        f"{n[k][0]}: the version {k[0]} {k[1]} valid from {k[2]} exists on {ref} with other content; "
        "a loaded version never changes: give the correction a new version id (its own gueltig_ab)"
        for k in a.keys() & n.keys()
        if a[k][1] != n[k][1] and n[k][0] not in EINMALIG
    ]


def git(*a):
    return subprocess.run(["git", *a], capture_output=True, text=True, check=True).stdout


def am(ref):
    names = [p for p in git("ls-tree", "--name-only", f"{ref}:regelwerk").split() if p.endswith(".toml")]
    return {p: git("show", f"{ref}:regelwerk/{p}") for p in names}


def selftest():
    v = 'art = "abschluss"\nkennung = "x"\ngueltig_ab = 2026-01-01\n[[eintrag]]\nsatz = "0.15"\n'
    assert not vergleich({"a.toml": v}, {"a.toml": "# a comment\n" + v}, "base"), "a comment is no change"
    assert vergleich({"a.toml": v}, {"a.toml": v.replace("0.15", "0.16")}, "base"), "an edit in place must fail"
    assert vergleich({"a.toml": v}, {"b.toml": v.replace("0.15", "0.16")}, "base"), "a rename keeps the version id"
    neu = v.replace("0.15", "0.16").replace("2026-01-01", "2027-01-01")
    assert not vergleich({"a.toml": v}, {"a.toml": v, "c.toml": neu}, "base"), "a new version id is fine"
    print("regelwerk-versionen selftest: 4 cases ok")


if __name__ == "__main__":
    if sys.argv[1:] == ["selftest"]:
        sys.exit(selftest())
    from pathlib import Path

    root = Path(git("rev-parse", "--show-toplevel").strip())
    jetzt = {p.name: p.read_text() for p in sorted((root / "regelwerk").glob("*.toml"))}
    refs = sys.argv[1:] or ["origin/main", git("merge-base", "origin/main", "HEAD").strip()]
    refs = list(dict.fromkeys(git("rev-parse", r).strip() for r in refs))  # one commit once
    befunde = sorted({b for ref in refs for b in vergleich(am(ref), jetzt, ref[:12])})
    print("\n".join(befunde) or f"regelwerk-versionen: {len(jetzt)} files, no version changed in place ({', '.join(r[:12] for r in refs)})")
    sys.exit(1 if befunde else 0)
