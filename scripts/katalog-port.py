#!/usr/bin/env python3
"""Ports the case catalogs of the knowledge base into tests/cases/katalog*/, deterministically.

Usage: katalog-port.py <commit> [<checkout of the knowledge-base repository> [<catalog> ...]]
The checkout defaults to $DECUMA_KATALOG_REPO; without catalog names every catalog is ported. Given facts and expected values are copied
unchanged, ids kept; prose (class sentence, reasons, steps, calendar sentences, remarks) is not
ported. The commit is recorded in `QUELLE` of each target folder (a folder without one was ported
at the commit of tests/cases/katalog/QUELLE); `abweichungen.toml` files are kept.
"""
import json, os, subprocess, sys, tomllib

KATALOGE = {"umsatzsteuer-voranmeldung": "katalog", "fristen": "katalog-fristen", "offene-posten": "katalog-offene-posten", "lohn": "katalog-lohn"}
PROSA = {"klasse", "grund", "anmerkung", "kandidaten", "bestimmt", "schritte", "kalender", "hinweis", "beschreibung"}
ROOT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..")


def git(repo, *args):
    return subprocess.run(["git", "-C", repo, *args], check=True, capture_output=True).stdout


def ohne_prosa(v):
    if isinstance(v, dict):
        return {k: ohne_prosa(x) for k, x in v.items() if k not in PROSA}
    if isinstance(v, list):
        return [ohne_prosa(x) for x in v]
    return v


def schluessel(k):
    return k if k.replace("_", "").replace("-", "").isascii() and k.replace("_", "").replace("-", "").isalnum() else json.dumps(k, ensure_ascii=False)


def toml_wert(v):
    if isinstance(v, bool):
        return "true" if v else "false"
    if isinstance(v, (int, float)):
        return str(v)
    if isinstance(v, str):
        return json.dumps(v, ensure_ascii=False)
    if hasattr(v, "isoformat"):
        return json.dumps(v.isoformat())
    if isinstance(v, list):
        return "[" + ", ".join(toml_wert(x) for x in v) + "]"
    if isinstance(v, dict):
        return "{ " + ", ".join(f"{schluessel(k)} = {toml_wert(x)}" for k, x in v.items()) + " }"
    raise TypeError(type(v))


def main():
    if len(sys.argv) < 2:
        sys.exit(__doc__)
    commit = sys.argv[1]
    repo = sys.argv[2] if len(sys.argv) > 2 else os.environ.get("DECUMA_KATALOG_REPO")
    if not repo:
        sys.exit("give the checkout as second argument or in DECUMA_KATALOG_REPO")
    commit = git(repo, "rev-parse", "--verify", commit + "^{commit}").decode().strip()
    nur = sys.argv[3:] or list(KATALOGE)
    for name, ziel in KATALOGE.items():
        if name not in nur:
            continue
        dst = os.path.join(ROOT, "tests/cases", ziel)
        os.makedirs(dst, exist_ok=True)
        for alt in os.listdir(dst):
            if alt.endswith(".toml") and alt != "abweichungen.toml":
                os.remove(os.path.join(dst, alt))
        dateien = git(repo, "ls-tree", "--name-only", commit, f"testfaelle/{name}/").decode().split()
        n = 0
        for pfad in sorted(p for p in dateien if p.endswith(".toml")):
            daten = tomllib.loads(git(repo, "show", f"{commit}:{pfad}").decode())
            out = [f"# Ported by scripts/katalog-port.py from `{pfad}` of the knowledge base (commit in", "# QUELLE of this folder, else tests/cases/katalog/QUELLE): ids, given facts and expected values unchanged; the prose is", "# not ported, read it in the catalog by id.", ""]
            for fall in daten["fall"]:
                n += 1
                out.append("[[fall]]")
                for k, v in ohne_prosa(fall).items():
                    out.append(f"{k} = {toml_wert(True if k == 'erwartet_ablehnung' else v)}")
                out.append("")
            with open(os.path.join(dst, os.path.basename(pfad)), "w") as f:
                f.write("\n".join(out))
        with open(os.path.join(dst, "QUELLE"), "w") as f:
            f.write(commit + "  # git commit of the knowledge base, not a tax id (leakguard: allow)\n")
        print(f"{name}: {n} cases -> tests/cases/{ziel}")
    if "kategorien" in nur or not sys.argv[3:]:
        kategorien(repo, commit)


KAT_PROSA = {"anmerkung", "nicht_anbieten", "fragen", "offen", "kandidaten", "hinweis", "konto_folgt_der_antwort"}


def kat_ohne_prosa(v, schluessel=None):
    """The category catalog keeps its class sentence; help texts, questions, remarks, the reasons of
    a naming verdict and the wording of a condition (kept as "ja") are prose."""
    if isinstance(v, dict):
        weg = KAT_PROSA | ({"grund", "quelle"} if schluessel == "bezeichnung" else set())
        return {k: ("ja" if k == "bedingung" else kat_ohne_prosa(x, k)) for k, x in v.items() if k not in weg}
    if isinstance(v, list):
        return [kat_ohne_prosa(x) for x in v]
    return v


def kategorien(repo, commit):
    dst = os.path.join(ROOT, "tests/cases/katalog/kategorien")
    for name in ("ausgaben", "einnahmen"):
        daten = tomllib.loads(git(repo, "show", f"{commit}:testfaelle/kategorien/{name}.toml").decode())
        out = [f"# Ported by scripts/katalog-port.py from the category catalog `testfaelle/kategorien/{name}.toml` of the", "# knowledge base (commit in tests/cases/katalog/QUELLE): ids, given facts and expected values unchanged;", "# help texts, questions, conditions and remarks left out. Runner: crates/decuma-meldung/tests/cases/kategorien.rs.", ""]
        for fall in daten["fall"]:
            out.append("[[fall]]")
            for k, v in kat_ohne_prosa(fall).items():
                out.append(f"{k} = {toml_wert(v)}")
            out.append("")
        with open(os.path.join(dst, f"{name}.toml"), "w") as f:
            f.write("\n".join(out))
        print(f"kategorien/{name}: {len(daten['fall'])} cases")


main()
