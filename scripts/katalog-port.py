#!/usr/bin/env python3
"""Ports the case catalogs of the knowledge base into tests/cases/katalog*/, deterministically.

Usage: katalog-port.py <commit> [<checkout of the knowledge-base repository> [<catalog>[/<file>.toml] ...]]
The checkout defaults to $DECUMA_KATALOG_REPO; without catalog names every catalog is ported; a
catalog named with a file ports only that file (the others of the folder stay). Given facts and expected values are copied
unchanged, ids kept; prose (class sentence, reasons, steps, calendar sentences, remarks) is not
ported. The commit is recorded in `QUELLE` of each target folder (a folder without one was ported
at the commit of tests/cases/katalog/QUELLE); `abweichungen.toml` files are kept.
"""
import json, os, subprocess, sys, tomllib

KATALOGE = {
    "umsatzsteuer-voranmeldung": "katalog",
    "fristen": "katalog-fristen",
    "offene-posten": "katalog-offene-posten",
    "lohn": "katalog-lohn",
    "rechnungen": "katalog-rechnungen",
    "kategorien": "katalog/kategorien",
    "jahresabschluss": "katalog-jahresabschluss",
    "verwaltung": "katalog-verwaltung",
    "bankformate": "katalog-bankformate",
    "datev-format": "katalog-datev-format",
}
PROSA = {"klasse", "grund", "anmerkung", "kandidaten", "bestimmt", "schritte", "kalender", "hinweis", "beschreibung"}
# The category catalog keeps its class sentence and reasons (its runner reads them); help texts,
# questions, remarks, the settled statements of an open case and conditions are prose (a condition is
# kept as the marker "ja").
PROSA_KATEGORIEN = {"anmerkung", "kandidaten", "fragen", "nicht_anbieten", "offen", "bestimmt"}
# In the invoice catalog `beschreibung` names a listed draft, recipient or issuer, in the year-end
# catalog the asset or the Beleg (Notebook, Server, Bürostuhl): a given fact.
PROSA_RECHNUNGEN = PROSA - {"beschreibung"}
# In the cases of a Beleg without German tax it is what the Beleg is for: it decides the result
# (also whether it names an event).
BESCHREIBUNG_GEGEBEN = ("ustva-rc-ohne-ausweis-", "ustva-rc-veranstaltung-")
# In the given facts of the year-end catalog `grund` is the reason a person typed (empty or not).
PROSA_JA_GEGEBEN = PROSA_RECHNUNGEN - {"grund"}
ROOT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..")


def git(repo, *args):
    return subprocess.run(["git", "-C", repo, *args], check=True, capture_output=True).stdout


def portiert(pfad):
    with open(pfad) as f:
        return f.readline().startswith("# Ported by scripts/katalog-port.py")


def ohne_prosa(v, prosa=PROSA):
    if isinstance(v, dict):
        # A yes/no under a prose name (an expected `hinweis = true`) is a value, not prose.
        return {k: ohne_prosa(x, prosa) for k, x in v.items() if k not in prosa or isinstance(x, bool)}
    if isinstance(v, list):
        return [ohne_prosa(x, prosa) for x in v]
    return v


def kategorie_fall(f):
    f = ohne_prosa(f, PROSA_KATEGORIEN)
    if "bezeichnung" in f:
        f["bezeichnung"] = {k: x for k, x in f["bezeichnung"].items() if k in ("urteil", "vorschlag")}
    for kz in f.get("erwartet", {}).get("kennzahlen", []):
        if "bedingung" in kz:
            kz["bedingung"] = "ja"
    return f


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
    nur = {}
    for a in sys.argv[3:] or list(KATALOGE):
        k, _, datei = a.partition("/")
        nur.setdefault(k, set()).add(datei)
    for name, ziel in KATALOGE.items():
        if name not in nur:
            continue
        einzeln = nur[name] - {""}
        dst = os.path.join(ROOT, "tests/cases", ziel)
        os.makedirs(dst, exist_ok=True)
        for alt in os.listdir(dst):
            if alt.endswith(".toml") and (not einzeln or alt in einzeln) and portiert(os.path.join(dst, alt)):
                os.remove(os.path.join(dst, alt))
        dateien = git(repo, "ls-tree", "--name-only", commit, f"testfaelle/{name}/").decode().split()
        if einzeln:
            dateien = [p for p in dateien if os.path.basename(p) in einzeln]
        n = 0
        for pfad in sorted(p for p in dateien if p.endswith(".toml")):
            text = git(repo, "show", f"{commit}:{pfad}").decode()
            daten = tomllib.loads(text)
            # Synthetic patterns the catalog marks for the leak check keep the marker.
            erlaubt = {w for z in text.splitlines() if "leakguard: allow" in z for w in z.split('"')[1::2] if len(w) > 3}
            out = [f"# Ported by scripts/katalog-port.py from `{pfad}` of the knowledge base (commit in", "# QUELLE of this folder, else tests/cases/katalog/QUELLE): ids, given facts and expected values unchanged; the prose is", "# not ported, read it in the catalog by id.", ""]
            # Top-level given facts shared by the cases of a file (the DATEV catalog's header line).
            out += [f"{k} = {toml_wert(v)}" for k, v in daten.items() if k != "fall"]
            for fall in daten["fall"]:
                n += 1
                out.append("[[fall]]")
                for k, v in (
                    kategorie_fall(fall)
                    if name == "kategorien"
                    else ohne_prosa(fall, PROSA_RECHNUNGEN if name in ("rechnungen", "jahresabschluss") else PROSA)
                ).items():
                    # In the payroll catalog `bestimmt` of an expected part not computable lists what
                    # is settled anyway (a contribution per side): an expected value.
                    if name == "lohn" and k == "erwartet":
                        v = ohne_prosa(fall[k], PROSA - {"bestimmt"})
                    if name == "jahresabschluss" and k == "gegeben":
                        v = ohne_prosa(fall[k], PROSA_JA_GEGEBEN)
                    if k == "gegeben" and fall["id"].startswith(BESCHREIBUNG_GEGEBEN):
                        v = ohne_prosa(fall[k], PROSA_RECHNUNGEN)
                    zeile = f"{k} = {toml_wert(True if k == 'erwartet_ablehnung' else v)}"
                    if any(f'"{w}"' in zeile for w in erlaubt):
                        zeile += "  # leakguard: allow"
                    out.append(zeile)
                out.append("")
            with open(os.path.join(dst, os.path.basename(pfad)), "w") as f:
                f.write("\n".join(out))
        with open(os.path.join(dst, "QUELLE"), "w") as f:
            f.write(commit + "  # git commit of the knowledge base, not a tax id (leakguard: allow)\n")
        print(f"{name}: {n} cases -> tests/cases/{ziel}")


main()
