#!/usr/bin/env python3
"""Every page of the docs exists in German and English: docs/src/content/docs/{de,en}/ hold the same
paths (the English address is derived from the path, docs/src/site.mjs). Exit 1 naming each page
without its twin. No build, standard library only (local gate and affected; no CI)."""
import sys
from pathlib import Path

root = Path(__file__).resolve().parent.parent / "docs/src/content/docs"
pages = {lang: {p.relative_to(root / lang).with_suffix("").as_posix() for p in (root / lang).rglob("*.md*")} for lang in ("de", "en")}
missing = [f"{lang}/{p}: no {other}/ twin" for lang, other in (("de", "en"), ("en", "de")) for p in sorted(pages[lang] - pages[other])]
print("\n".join(missing) or f"docs-twins: ok, {len(pages['de'])} pages in de and en")
sys.exit(1 if missing else 0)
