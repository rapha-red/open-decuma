#!/usr/bin/env python3
"""The selection behind scripts/affected.sh: what a change against <base> can break, each with its reason.

Usage: scripts/affected.py <check|affected> <base>. Prints the plan to stderr and shell assignments for
affected.sh to stdout. Changed files: `git diff <merge-base>` (committed and uncommitted) plus untracked.

Cargo: the crates holding a changed file and every workspace crate depending on them (dev-dependencies
included); a change only to an integration test file runs that one test binary. A data file outside
the crates (tests/, openapi/) selects the test targets whose source names its path.
Playwright: a changed spec selects itself; a path in scripts/affected.map takes its line; a strings
file selects through the keys whose entries changed; any other app source walks up its (runtime)
importers to the first screen a spec visits (`/<name>` in the spec) or a mapped file. Anything the
rules cannot place selects every spec, and the plan says why.
"""
import json
import os
import re
import shlex
import subprocess
import sys
from collections import deque
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
level, base = sys.argv[1], sys.argv[2]


def sh(*a):
    return subprocess.run(a, cwd=ROOT, capture_output=True, text=True, check=True).stdout


def say(s=""):
    print(s, file=sys.stderr)


# Self-check (scripts/affected.sh check runs it when the selection changed): path -> selection.
SELFTEST = [
    ("app/tests/zm.spec.ts", dict(specs={"zm"})),
    ("app/src/screens/Lohn.svelte", dict(specs={"bereiche", "lohn"})),
    ("app/src/screens/PrivatEst.svelte", dict(specs={"privat"})),
    ("app/src/screens/lohn/Zahlungen.svelte", dict(specs={"bereiche"})),
    ("app/src/lib/Refusal.svelte", dict(specs={"shell", "mandant", "screens"})),
    ("app/src/App.svelte", dict(specs={"shell", "mandant"})),
    ("docs/verification.md", dict(specs=set(), nextest="")),
    ("regelwerk/README.md", dict(specs=set(), nextest="", regel="0", oracles="0")),
    ("crates/decuma-lohn/src/lib.rs", dict(specs=set(), tested={"package(decuma-lohn)", "package(decuma-server)"}, cases="1")),
    ("crates/decuma-server/tests/filing.rs", dict(specs=set(), nextest_build="-p decuma-server --test server", tested={"test(/^filing::/)"}, cases="0")),
    ("unbekannt/datei.txt", dict(specs="all")),
]
if level == "selftest":
    bad = []
    for path, want in SELFTEST:
        out = subprocess.run([sys.executable, __file__, "affected", base], cwd=ROOT, capture_output=True, text=True, env={**os.environ, "AFFECTED_FILES": path})
        got = dict(shlex.split(line)[0].split("=", 1) for line in out.stdout.splitlines())
        specs = set(got.get("specs", "").split())
        for k, v in want.items():
            ok = {
                "specs": lambda: specs == v or (v == "all" and len(specs) > 20),
                "tested": lambda: all(x in got.get("nextest", "") for x in v),
            }.get(k, lambda: got.get(k) == v)()
            if not ok:
                bad.append(f"{path}: {k} expected {v}, got {got.get(k)}")
    print("\n".join(bad) or f"affected selftest: {len(SELFTEST)} paths ok")
    sys.exit(1 if bad else 0)

mb = sh("git", "merge-base", base, "HEAD").strip()
untracked = set(sh("git", "ls-files", "--others", "--exclude-standard").splitlines())
files = sorted(set(sh("git", "diff", "--name-only", mb).splitlines()) | untracked)
if os.environ.get("AFFECTED_FILES"):  # the self-check: these paths instead of the diff
    files, untracked = sorted(os.environ["AFFECTED_FILES"].split()), set()


def changed_lines(f):
    """(old line numbers, new line numbers) of f against the merge base, 1-based."""
    if f in untracked:
        return set(), set(range(1, len((ROOT / f).read_text().splitlines()) + 1))
    old, new = set(), set()
    for m in re.finditer(r"^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@", sh("git", "diff", "-U0", mb, "--", f), re.M):
        a, b, c, d = int(m[1]), int(m[2] or 1), int(m[3]), int(m[4] or 1)
        old |= set(range(a, a + b))
        new |= set(range(c, c + d))
    return old, new


def old_text(f):
    try:
        return sh("git", "show", f"{mb}:{f}")
    except subprocess.CalledProcessError:
        return ""


# ---- Cargo ---------------------------------------------------------------------------------------
meta = json.loads(sh("cargo", "metadata", "--no-deps", "--format-version", "1"))
pkgs = {p["name"]: p for p in meta["packages"]}
# A dev-dependency edge selects the dependent's tests but does not carry on: what depends on that
# crate uses its library, which did not change.
dependents_of = {n: set() for n in pkgs}
dev_dependents_of = {n: set() for n in pkgs}
for n, p in pkgs.items():
    for d in p["dependencies"]:
        if d["name"] in pkgs:
            (dev_dependents_of if d["kind"] == "dev" else dependents_of)[d["name"]].add(n)
pdir = {n: Path(p["manifest_path"]).parent.relative_to(ROOT).as_posix() for n, p in pkgs.items()}
# Integration test targets: (crate, target) -> its file, or its directory when the target is a main.rs.
targets = {}
for n, p in pkgs.items():
    for t in p["targets"]:
        if "test" in t["kind"]:
            src = Path(t["src_path"]).relative_to(ROOT).as_posix()
            targets[(n, t["name"])] = src[: -len("main.rs")] if src.endswith("/main.rs") else src
NO_NEXTEST = {("decuma-meldung", "cases"), ("decuma-einkommensteuer", "katalog")}  # harness = false
WORKSPACE_FILES = ("Cargo.toml", "Cargo.lock", "rust-toolchain.toml", "clippy.toml", ".cargo/", ".config/nextest.toml")
rs_files = {p.relative_to(ROOT).as_posix(): p.read_text(errors="replace") for d in pdir.values() for p in (ROOT / d).rglob("*.rs") if "/target/" not in p.as_posix()}

whole, binaries, cargo_why = set(), set(), []
# A test target made of modules (tests/main.rs with `mod books;`): the modules whose file changed;
# None when a shared file (main.rs, common/) changed, so the whole binary runs.
modules = {}


def add_binary(t, rs):
    binaries.add(t)
    rel = rs[len(targets[t]):] if targets[t].endswith("/") else ""
    m = rel[: -len(".rs")] if rel.endswith(".rs") and "/" not in rel and rel != "main.rs" else None
    if t not in modules or modules[t] is not None:
        modules[t] = (modules.get(t) or set()) | {m} if m else None


def rule_data(f):
    """A file the Regelwerk loads; its prose (README) changes no rule."""
    return f.startswith("regelwerk/") and not f.endswith(".md")


def target_of(rs):
    """The test target a crate file belongs to, or None for library/binary code."""
    return next((k for k, v in targets.items() if rs == v or (v.endswith("/") and rs.startswith(v))), None)


for f in files:
    if f in WORKSPACE_FILES or f.startswith(WORKSPACE_FILES):
        whole |= set(pkgs)
        cargo_why.append(f"{f}: every crate (workspace file)")
        continue
    if f.startswith("regelwerk/") and not rule_data(f):
        continue
    crate = "decuma-regelwerk" if rule_data(f) else max((n for n, d in pdir.items() if f.startswith(d + "/")), key=lambda n: len(pdir[n]), default=None)
    if crate:
        t = target_of(f)
        (add_binary(t, f) if t else whole.add(crate))
        continue
    if f.startswith(("tests/", "openapi/")):
        # Data read by tests: the test targets (or crates) whose source names the path or a parent of it.
        parts = f.split("/")
        needles = [f] + ["/".join(parts[:i]) for i in range(len(parts) - 1, 1, -1)]
        hit = set()
        for rs, text in rs_files.items():
            if any(re.search(re.escape(nd) + r'/?["{]', text) for nd in needles):
                t = target_of(rs)
                hit.add((t, rs) if t else ((next(n for n, d in pdir.items() if rs.startswith(d + "/")), None), rs))
        for (c, t), rs in hit:
            (add_binary((c, t), rs) if t else whole.add(c))
        if not hit:
            cargo_why.append(f"{f}: no test reads it")

tested = set(whole)
todo = deque(whole)
while todo:
    for d in dependents_of[todo.popleft()] - tested:
        tested.add(d)
        todo.append(d)
tested |= {d for c in tested for d in dev_dependents_of[c]}
binaries = {b for b in binaries if b[0] not in tested}
cases = any(f.startswith("tests/cases/") or rule_data(f) for f in files) or "decuma-meldung" in tested or ("decuma-meldung", "cases") in binaries
katalog = "decuma-einkommensteuer" in tested or ("decuma-einkommensteuer", "katalog") in binaries
oracles = any(f.startswith(("tests/cases/golden/", "scripts/orakel/", "tests/fixtures/elsterfse/")) or rule_data(f) for f in files)
regel = any(rule_data(f) for f in files)
clippy = sorted(whole | {c for c, _ in binaries})
def bin_filter(c, t):
    ms = modules.get((c, t))
    return f"(binary_id({c}::{t}) & ({' | '.join(f'test(/^{m}::/)' for m in sorted(ms))}))" if ms else f"binary_id({c}::{t})"


filt = [f"package({c})" for c in sorted(tested)] + [bin_filter(c, t) for c, t in sorted(binaries - NO_NEXTEST)]
nextest = f"({' | '.join(filt)}) & not (binary_id(decuma-meldung::cases) | binary_id(decuma-einkommensteuer::katalog))" if filt else ""
# Build and list only what the filter can select: the packages, and for test binaries alone just those.
nx_bins = binaries - NO_NEXTEST
nextest_build = " ".join(f"-p {c}" for c in sorted(tested | {c for c, _ in nx_bins}))
if nx_bins and not tested:
    nextest_build += "".join(f" --test {t}" for t in sorted({t for _, t in nx_bins}))

# ---- Playwright ----------------------------------------------------------------------------------
specs_dir = ROOT / "app/tests"
spec_text = {p.name[: -len(".spec.ts")]: p.read_text() for p in sorted(specs_dir.glob("*.spec.ts"))}
ALL = set(spec_text)
amap = []
for line in (ROOT / "scripts/affected.map").read_text().splitlines():
    if line.strip() and not line.startswith("#"):
        prefix, *rest = line.split()
        amap.append((prefix, rest))


def map_of(f):
    return next((rest for prefix, rest in amap if f.startswith(prefix)), None)


src = {p.relative_to(ROOT).as_posix(): p.read_text() for p in (ROOT / "app/src").rglob("*") if p.suffix in (".svelte", ".ts", ".js", ".css")}
importers = {f: set() for f in src}
IMPORT = re.compile(r"""(?:^|[\s;])(?:import|export)\s+(type\s+)?(?:[\w*{}\s,$]*?\s+from\s+)?['"](\.[^'"]+)['"]""", re.M)
for f, text in src.items():
    for m in IMPORT.finditer(text):
        if m[1]:
            continue  # a type-only import changes nothing at runtime; `npm run check` covers it
        p = os.path.normpath(os.path.join(os.path.dirname(f), m[2]))
        for c in (p, p + ".ts", p + ".js", p + ".svelte", p + "/index.ts"):
            if c in importers:
                importers[c].add(f)
                break
STRINGS = re.compile(r"^app/src/lib/(strings\.ts|strings-[^/]+\.ts|strings/[^/]+\.ts)$")
code = {f: t for f, t in src.items() if not STRINGS.match(f) and f.endswith((".svelte", ".ts"))}


def screen_specs(f, primary=False):
    """The specs that visit a screen (`/<name>` in the spec); primary: only the one(s) visiting it most."""
    if not f.startswith("app/src/screens/") or not f.endswith(".svelte"):
        return set()
    # A screen in a folder (screens/lohn/Zahlungen) is its route under that folder first (/lohn/zahlungen).
    for name in dict.fromkeys([Path(f).relative_to("app/src/screens").with_suffix("").as_posix(), Path(f).stem]):
        hits = {s: len(re.findall(rf"/{re.escape(name)}\b", t, re.I)) for s, t in spec_text.items()}
        top = max(hits.values())
        if top:
            break
    return {s for s, c in hits.items() if c and (c == top or not primary)}


def walk(start, primary=False):
    """Specs reached from these app files through their importers; (specs, [reasons for every spec])."""
    seen, todo, out, broad = set(start), deque(start), set(), []
    while todo:
        f = todo.popleft()
        m = map_of(f)
        if m is not None:
            if "*" in m:
                broad.append(f"{f} is mapped to every spec")
            out |= {s for s in m if s not in ("*", "-")}
            continue
        hit = screen_specs(f, primary)
        if hit:
            out |= hit
            continue
        if not importers.get(f):
            broad.append(f"nothing imports {f} and no spec visits it")
        for i in importers.get(f, ()):
            if i not in seen:
                seen.add(i)
                todo.append(i)
    return out, broad


def refs(key):
    """App files that name a strings key, literally or (a composed key) by its prefix."""
    lit = re.compile(r"""['"`]""" + re.escape(key) + r"""['"`]""")
    hit = {f for f, t in code.items() if lit.search(t)}
    parts = key.split(".")
    while not hit and len(parts) > 1:
        parts.pop()
        pre = re.compile(r"""['"`]""" + re.escape(".".join(parts)) + r"\.")
        hit = {f for f, t in code.items() if pre.search(t)}
    return hit


STRUCTURE = re.compile(r"^\s*(//|import |\.\.\.|type |export (type|const) |}\s*(satisfies\b.*)?;?\s*$)")
KEY = re.compile(r"""^\s*['"]([^'"]+)['"]\s*:""")


def entry_key(lines, n):
    """The key of the entry that line n belongs to; None outside the entries (an unindented line)."""
    for i in range(n - 1, -1, -1):
        if m := KEY.match(lines[i]):
            return m[1]
        if not lines[i].startswith(" "):
            return None
    return None


def keys_changed(f):
    """The strings keys whose entries changed in f, and the lines that belong to no entry."""
    old, new = changed_lines(f)
    now = (ROOT / f).read_text().splitlines() if (ROOT / f).exists() else []
    then = old_text(f).splitlines()
    keys, stray = set(), []
    for lines, nums, gone in ((now, new, False), (then, old, True)):
        for n in sorted(nums):
            line = lines[n - 1] if n <= len(lines) else ""
            if not line.strip() or STRUCTURE.match(line):
                continue  # no text in it; a broken structure fails `npm run check`
            k = entry_key(lines, n)
            if k is None:
                stray.append(f"{f}:{n}")
            elif not (gone and f"'{k}'" not in "\n".join(now)):  # a removed key: its users changed with it
                keys.add(k)
    return keys, stray


def app_shell_screens(f):
    """Screens whose component names appear on the changed lines of App.svelte (routing changes)."""
    old, new = changed_lines(f)
    lines = [l for ls, ns in (((ROOT / f).read_text().splitlines(), new), (old_text(f).splitlines(), old)) for i, l in enumerate(ls, 1) if i in ns]
    comps = dict(re.findall(r"import (\w+) from '\./(screens/[\w/]+\.svelte)'", src[f]))
    return {"app/src/" + p for c, p in comps.items() if any(re.search(rf"<{c}\b|\b{c}\b", l) for l in lines)}


# A shared component or text reaches most screens. Then the browser specs that name what it renders
# (its test ids, the texts of its strings keys) run, plus WIDE: the shell, the no-Mandant sweep over
# every route and the screens round (both widths). AFFECTED_ALL=1 runs every spec instead.
WIDE_LIMIT, WIDE = 8, {"shell", "mandant", "screens"}
ENTRY = re.compile(r"""\b(?:de|en):\s*(['"`])((?:\\.|(?!\1).)*)\1""")


def texts(key):
    """The German and English texts of a strings key, from its entry (old and new)."""
    out = set()
    for f in [g for g in src if STRINGS.match(g)]:
        for text in (src[f], old_text(f) if f in files else ""):
            i = text.find(f"'{key}':")
            if i >= 0:
                out |= {m[2] for m in ENTRY.finditer(text[i : text.find("\n  '", i + 1)])}
    return out


def named_by(texts_, ids=()):
    """Specs that name one of these texts (a fragment between placeholders, 8 characters or more) or test ids."""
    frags = {p.strip() for t in texts_ for p in re.split(r"\{[^}]*\}", t.replace("\\'", "'")) if len(p.strip()) >= 8}
    return {s for s, t in spec_text.items() if any(x in t for x in frags) or any(f"'{i}'" in t for i in ids)}


def keys_of(f):
    return set(re.findall(r"""\bt\(\s*['"`]([\w.-]+)['"`]""", src.get(f, "")))


def narrow(f, got, text_set, ids=()):
    if len(got) <= WIDE_LIMIT or os.environ.get("AFFECTED_ALL"):
        return got, ""
    named = named_by(text_set, ids) & got
    return WIDE | named, f"reaches {len(got)} specs: wide subset + {len(named)} naming its texts"


specs, why, broad = set(), [], []
for f in files:
    if f.startswith("app/tests/") and f.endswith(".spec.ts"):
        n = Path(f).name[: -len(".spec.ts")]
        if n in ALL:
            specs.add(n)
            why.append(f"{f} -> itself")
        continue
    m = map_of(f)
    note = "map"
    if f == "app/src/App.svelte" and m is not None:
        got, b = walk(app_shell_screens(f))
        got |= {s for s in m if s not in ("*", "-")}
        note = "map, and the screens on its changed lines"
    elif m is not None:
        got, b = {s for s in m if s not in ("*", "-")}, ([f"{f} is mapped to every spec"] if "*" in m else [])
    elif STRINGS.match(f):
        keys, stray = keys_changed(f)
        got, b = set(), [f"{s} is not inside a strings entry" for s in stray]
        # A text breaks the specs that assert on it (old or new wording) and, at most, the layout of the
        # screens showing it: those take the spec that visits each screen most.
        for k in sorted(keys):
            users = refs(k)
            if not users:
                b.append(f"{f}: key {k} is named nowhere literally")
            g, bb = walk(users, primary=True)
            g, _ = narrow(f, g, texts(k))
            got |= g | named_by(texts(k))
            b += bb
        shown = ", ".join(sorted(keys)[:4]) + (f" and {len(keys) - 4} more" if len(keys) > 4 else "")
        note = f"keys {shown or 'none'}: the specs naming their texts, the main spec of each screen using them"
    elif f in src:
        got, b = walk([f])
        got, note = narrow(f, got, {t for k in keys_of(f) for t in texts(k)}, re.findall(r"""data-testid=["']([\w-]+)""", src[f]))
        note = note or "importers"
    elif f.startswith("app/src/") and not (ROOT / f).exists():
        got, b, note = set(), [], "deleted; its importers changed with it"
    else:
        got, b = set(), [f"{f} is not in scripts/affected.map"]
    specs |= got
    broad += b
    why.append(f"{f} -> {' '.join(sorted(got)) or 'none'} ({note})")
if broad and not os.environ.get("AFFECTED_NARROW"):
    specs = ALL
if os.environ.get("AFFECTED_ALL"):
    specs = ALL

# ---- Plan and assignments ------------------------------------------------------------------------
app = any(f.startswith(("app/", "openapi/")) for f in files)
say(f"{level}: base {sh('git', 'rev-parse', '--short', base).strip()}, {len(files)} changed files")
say(f"  clippy:     {' '.join(clippy) or 'none'}")
if level == "affected":
    tb = ", ".join(f"{c}::{t}" + (f" ({' '.join(sorted(modules[(c, t)]))})" if modules.get((c, t)) else "") for c, t in sorted(binaries))
    say(f"  tests of:   {' '.join(sorted(tested)) or 'none'}" + (f"; test binaries {tb}" if tb else ""))
    for w in cargo_why:
        say(f"    {w}")
    say(f"  cases: {'yes' if cases else 'no'}  katalog: {'yes' if katalog else 'no'}  regelwerk: {'yes' if regel else 'no'}  oracles: {'yes' if oracles else 'no'}  app check: {'yes' if app else 'no'}")
    say(f"  playwright: {' '.join(sorted(specs)) or 'none'} ({len(specs)} of {len(ALL)} specs)")
    for b in broad[:5]:
        say(f"    every spec because {b}")
    if len(broad) > 5:
        say(f"    every spec because of {len(broad) - 5} more paths like these")
    for w in why[:40]:
        say(f"    {w}")
    if len(why) > 40:
        say(f"    ... and {len(why) - 40} more paths")
elif app:
    say("  app check:  yes")
for k, v in dict(clippy=" ".join(clippy), nextest=nextest, nextest_build=nextest_build, cases=int(cases), katalog=int(katalog), oracles=int(oracles), regel=int(regel), app=int(app), specs=" ".join(sorted(specs))).items():
    print(f"{k}={shlex.quote(str(v))}")
