#!/usr/bin/env python3
"""Check a knowledge bundle against OKF v0.2 and the Decuma profile (CONTEXT.md).

    python3 scripts/check_okf.py kb        # exit 1 on any error
    python3 scripts/check_okf.py --self-test

Errors: spec §11 conformance (every concept has frontmatter with a non-empty `type`; an index.md
has no frontmatter, except `okf_version` at the bundle root; log.md dates are YYYY-MM-DD) plus the
Decuma profile: `type`, `title`, `description`, `tags`, `status` present, `status` in the closed
set, an `index.md` in every directory holding only headings and entries that resolve, and no
`Job Description` naming its client. Other frontmatter keys are allowed (OKF permits extensions).
Warnings: body links that do not resolve; the spec tolerates them, they may be knowledge not yet
written.
"""
import re
import sys
import tempfile
from pathlib import Path

import yaml

REQUIRED = ("type", "title", "description", "tags", "status")
STATUS = {"draft", "stable", "deprecated"}
FRONTMATTER = re.compile(r"\A---\n(.*?)\n---[ \t]*(?:\n|\Z)", re.S)
LINK = re.compile(r"\[[^\]]*\]\(([^)\s]+)\)")


def split(text):
    m = FRONTMATTER.match(text)
    return (yaml.safe_load(m.group(1)) or {}, text[m.end():]) if m else (None, text)


def local_links(root, f, body):
    """(target, exists) for every non-URL link; `/x` is bundle-relative, anything else file-relative."""
    for target in LINK.findall(body):
        path = target.split("#")[0]
        if not path or "://" in target or target.startswith("mailto:"):
            continue
        dest = root / path.lstrip("/") if path.startswith("/") else f.parent / path
        yield target, dest.exists()


def check(bundle):
    root = Path(bundle)
    errors, warnings = [], []
    # A client folder's `_client.md` names the client; no Job Description beneath it may.
    # ponytail: substring match on the `_client.md` title and folder name (>= 3 chars), so a client
    # whose name is a common word would false-positive; add an alias list if one ever appears.
    client_names = {}
    for c in root.rglob("_client.md"):
        try:
            cfm, _ = split(c.read_text(encoding="utf-8").replace("\r\n", "\n"))
        except yaml.YAMLError:
            continue
        names = {c.parent.name.lower(), str((cfm or {}).get("title", "")).lower()}
        client_names[c.parent] = {n for n in names | {n.replace("-", " ") for n in names} if len(n) >= 3}
    for d in [root, *sorted(p for p in root.rglob("*") if p.is_dir())]:
        if not (d / "index.md").is_file():
            errors.append(f"{d.relative_to(root).as_posix() or '.'}/: no index.md")
    for f in sorted(root.rglob("*.md")):
        rel = f.relative_to(root).as_posix()
        text = f.read_text(encoding="utf-8").replace("\r\n", "\n")
        try:
            fm, body = split(text)
        except yaml.YAMLError as exc:
            errors.append(f"{rel}: frontmatter is not valid YAML ({exc})")
            continue
        if f.name == "index.md":
            if fm is not None and not (f.parent == root and set(fm) <= {"okf_version"}):
                errors.append(f"{rel}: index.md carries frontmatter (only the root may, okf_version only)")
            errors += [f"{rel}: index entry points at missing {t}" for t, ok in local_links(root, f, body) if not ok]
            for line in body.splitlines():
                if line.strip() and not (line.startswith("# ") or re.fullmatch(r"\* \[[^\]]+\]\([^)\s]+\)( - .+)?", line)):
                    errors.append(f"{rel}: index line '{line[:40]}' is neither '# Heading' nor '* [Title](path) - description'")
                    break
            continue
        if f.name == "log.md":
            errors += [f"{rel}: log heading '{h}' is not YYYY-MM-DD"
                       for h in re.findall(r"^## (.+?)\s*$", body, re.M) if not re.fullmatch(r"\d{4}-\d{2}-\d{2}", h)]
            continue
        if not isinstance(fm, dict):
            errors.append(f"{rel}: no frontmatter")
            continue
        missing = [k for k in REQUIRED if fm.get(k) in (None, "", [], {})]
        if missing:
            errors.append(f"{rel}: missing {', '.join(missing)}")
        if fm.get("status") and fm["status"] not in STATUS:
            errors.append(f"{rel}: status '{fm['status']}' not in {sorted(STATUS)}")
        if fm.get("type") == "Job Description":
            names = set().union(*(n for d, n in client_names.items() if d in f.parents))
            exposed = (str([fm.get("title"), fm.get("description"), fm.get("tags")]) + body).lower()
            hits = sorted(n for n in names if n in exposed)
            if hits:
                errors.append(f"{rel}: Job Description names its client ({', '.join(hits)}); it is public copy")
        warnings += [f"{rel}: link to missing {t}" for t, ok in local_links(root, f, body) if not ok]
    return errors, warnings


def self_test():
    concept = "---\ntype: {type}\ntitle: {title}\ndescription: D.\ntags: [x]\nstatus: {status}\n---\n\nSee [b](/a/good.md).\n"
    with tempfile.TemporaryDirectory() as tmp:
        kb = Path(tmp) / "kb"
        (kb / "a").mkdir(parents=True)
        (kb / "index.md").write_text('---\nokf_version: "0.2"\n---\n\n# Sections\n\n* [a](a/index.md) - A\n')
        (kb / "log.md").write_text("# Bundle history\n\n## 2026-09-11\n* **Creation**: x\n")
        (kb / "a" / "index.md").write_text("# A\n\n* [good](good.md) - D.\n")
        (kb / "a" / "good.md").write_text(concept.format(type="Guide", title="T", status="stable"))
        (kb / "acmecorp").mkdir()
        (kb / "acmecorp" / "index.md").write_text("# C\n\n* [client](_client.md) - D.\n* [jd](jd.md) - D.\n")
        (kb / "acmecorp" / "_client.md").write_text(concept.format(type="Client", title="AcmeCorp", status="stable"))
        (kb / "acmecorp" / "jd.md").write_text(concept.format(type="Job Description", title="Engineer", status="stable"))
        errors, warnings = check(kb)
        assert errors == [] and warnings == [], (errors, warnings)

        (kb / "a" / "nofm.md").write_text("# no frontmatter\n")
        (kb / "a" / "badstatus.md").write_text(concept.format(type="Guide", title="T", status="final"))
        (kb / "a" / "notitle.md").write_text(concept.format(type="Guide", title="''", status="draft"))
        (kb / "a" / "index.md").write_text("---\ntype: Index\n---\n# A\n\n* [gone](gone.md) - x\n\nSome prose.\n")
        (kb / "acmecorp" / "jd.md").write_text(concept.format(type="Job Description", title="Engineer (AcmeCorp)", status="stable"))
        (kb / "b").mkdir()
        (kb / "b" / "orphan.md").write_text(concept.format(type="Guide", title="T", status="draft").replace("/a/good.md", "/nope.md"))
        errors, warnings = check(kb)
        for needle in ("a/nofm.md: no frontmatter", "a/badstatus.md: status 'final'", "a/notitle.md: missing title",
                       "a/index.md: index.md carries frontmatter", "a/index.md: index entry points at missing gone.md",
                       "a/index.md: index line 'Some prose.'", "b/: no index.md",
                       "acmecorp/jd.md: Job Description names its client (acmecorp)"):
            assert any(needle in e for e in errors), f"expected error containing {needle!r}, got {errors}"
        assert any("b/orphan.md: link to missing /nope.md" in w for w in warnings), warnings
    print("self-test ok")


if __name__ == "__main__":
    if sys.argv[1:] == ["--self-test"]:
        self_test()
        sys.exit(0)
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    errs, warns = check(sys.argv[1])
    for line in errs:
        print(f"ERROR   {line}")
    for line in warns:
        print(f"WARNING {line}")
    concepts = sum(1 for p in Path(sys.argv[1]).rglob("*.md") if p.name not in ("index.md", "log.md"))
    print(f"{concepts} concepts, {len(errs)} errors, {len(warns)} warnings")
    sys.exit(1 if errs else 0)
