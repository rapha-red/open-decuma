"""leakguard: keep real-world data and secrets out of this public repository.

Checks file paths and text for secrets, personal and company identifiers (IBAN, Steuernummer,
USt-IdNr., Steuer-ID), data files, and an optional private denylist of names.

Usage:
  python3 scripts/leakguard.py --staged      # pre-commit: staged changes only
  python3 scripts/leakguard.py --all         # every tracked file
  python3 scripts/leakguard.py --history     # every blob and commit message in git history

Denylist: one term per line (case-insensitive substring, '#' comments), read from the file named in
$DECUMA_LEAK_DENYLIST, else from `git config decuma.leakDenylist` (the summary line says "with denylist" or "without denylist"). The denylist
itself must never be committed here.

A line containing the marker "leakguard: allow" is skipped (for documented synthetic examples).
Exit code 1 on any finding.
"""
import os
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
ALLOW_MARKER = "leakguard: allow"
# A Cargo.lock checksum is a SHA-256 in hex; its digit runs look like identifiers but are not.
CHECKSUM_LINE = re.compile(r'^checksum = "[0-9a-f]{64}"$')
BLOCKED_EXT = (".pfx", ".p12", ".pem", ".key", ".pdf", ".zip", ".xlsx", ".xls", ".ods", ".sqlite", ".db",
               ".mt940", ".sta", ".camt")
BLOCKED_NAMES = (".env",)
# Data files are allowed only as synthetic fixtures.
FIXTURE_DIRS = ("tests/fixtures/",)
FIXTURE_ONLY_EXT = (".csv", ".tsv")

PATTERNS = {
    "IBAN": re.compile(r"\b[A-Z]{2}\d{2}(?: ?[0-9A-Z]{4}){3,7}(?: ?[0-9A-Z]{1,3})?\b"),
    "Steuernummer": re.compile(r"\b\d{2,3}/\d{3,4}/\d{4,5}\b"),
    "Steuernummer (ELSTER, 13-stellig)": re.compile(r"(?<!\d)\d{13}(?!\d)"),
    "Steuer-ID": re.compile(r"(?<![\d.,])\d{2} ?\d{3} ?\d{3} ?\d{3}(?![\d.,])"),
    "USt-IdNr": re.compile(r"\b(?:DE\d{9}|ATU\d{8}|BE0?\d{9}|FR[0-9A-Z]{2}\d{9}|NL\d{9}B\d{2}|IE\d{7}[A-Z]{1,2}|LU\d{8}|IT\d{11}|ES[0-9A-Z]\d{7}[0-9A-Z]|PL\d{10}|CH[E]?-?\d{3}\.?\d{3}\.?\d{3})\b"),
    "E-Mail": re.compile(r"\b(?!noreply@|no-reply@)[A-Za-z0-9._%+-]+@(?!example\.(?:com|org|net)\b)(?!users\.noreply\.github\.com\b)[A-Za-z0-9.-]+\.[A-Za-z]{2,}\b"),
    "Stripe-Key": re.compile(r"\b[sr]k_(?:live|test)_[0-9A-Za-z]{16,}"),
    "GitHub-Token": re.compile(r"\b(?:ghp|gho|ghs|ghu)_[0-9A-Za-z]{30,}|github_pat_[0-9A-Za-z_]{40,}"),
    "AWS-Key": re.compile(r"\bAKIA[0-9A-Z]{16}\b"),
    "Slack-Token": re.compile(r"\bxox[baprs]-[0-9A-Za-z-]{10,}"),
    "LLM-API-Key": re.compile(r"\bsk-(?:ant-|proj-)?[0-9A-Za-z_-]{30,}"),
    "Private Key": re.compile(r"-----BEGIN [A-Z ]*PRIVATE KEY-----"),
    "Secret assignment": re.compile(r"(?i)\b(?:api[_-]?key|secret|token|passwor[dt]|pw)\s*[:=]\s*['\"][^'\"\s]{12,}['\"]"),
}


def deny_pattern(term: str) -> re.Pattern:
    """Whole-word, case-insensitive match, so "AVIO" does not hit "behaviour"."""
    edge = "0-9A-Za-zÄÖÜäöüß"
    return re.compile(rf"(?<![{edge}]){re.escape(term)}(?![{edge}])", re.I)


def load_denylist() -> list[re.Pattern]:
    path = os.environ.get("DECUMA_LEAK_DENYLIST") or subprocess.run(
        ["git", "config", "--get", "decuma.leakDenylist"], capture_output=True, text=True, cwd=ROOT
    ).stdout.strip()
    p = Path(path) if path else None
    if p is None or not p.is_file():
        return []
    terms = []
    for line in p.read_text(encoding="utf-8").splitlines():
        line = line.strip()
        if line and not line.startswith("#"):
            terms.append(deny_pattern(line))
    return terms


def check_path(path: str) -> list[str]:
    name = path.rsplit("/", 1)[-1].lower()
    if name in BLOCKED_NAMES or name.startswith(".env."):
        return [f"{path}: environment file"]
    if name.endswith(BLOCKED_EXT):
        return [f"{path}: blocked file type (certificate, document or data export)"]
    if name.endswith(FIXTURE_ONLY_EXT) and not path.startswith(FIXTURE_DIRS):
        return [f"{path}: data file outside {', '.join(FIXTURE_DIRS)}"]
    return []


def check_text(label: str, text: str, denylist: list[re.Pattern]) -> list[str]:
    problems = []
    for n, line in enumerate(text.splitlines(), 1):
        if ALLOW_MARKER in line:
            continue
        for kind, rx in PATTERNS.items():
            if rx.search(line) and not CHECKSUM_LINE.match(line):
                problems.append(f"{label}:{n}: {kind}")
        for term in denylist:
            if term.search(line):
                problems.append(f"{label}:{n}: denylisted term")
    return problems


def git(*args: str) -> bytes:
    return subprocess.run(["git", *args], cwd=ROOT, capture_output=True, check=True).stdout


def decode(data: bytes) -> str | None:
    if b"\0" in data[:8000]:
        return None
    try:
        return data.decode("utf-8")
    except UnicodeDecodeError:
        return None


def scan(mode: str) -> list[str]:
    denylist = load_denylist()
    problems: list[str] = []
    if mode in ("--staged", "--all"):
        if mode == "--staged":
            # the identity that will be published with this commit
            for var in ("GIT_AUTHOR_IDENT", "GIT_COMMITTER_IDENT"):
                ident = git("var", var).decode().rsplit(">", 1)[0] + ">"
                problems += check_text(var, ident, denylist)
            paths = [p for p in git("diff", "--cached", "--name-only", "--diff-filter=ACMR", "-z").decode().split("\0") if p]
            read = lambda p: git("show", f":{p}")  # noqa: E731
        else:
            paths = [p for p in git("ls-files", "-z").decode().split("\0") if p]
            read = lambda p: (ROOT / p).read_bytes()  # noqa: E731
        for p in paths:
            if p == "scripts/leakguard.py" or p.startswith("tests/test_leakguard"):
                continue  # the guard and its tests contain the patterns by design
            problems += check_path(p)
            text = decode(read(p))
            if text is not None:
                problems += check_text(p, text, denylist)
    elif mode == "--history":
        # ponytail: one git call per object; switch to `git cat-file --batch` once history is large
        for line in git("log", "--all", "--format=%H%x00%an <%ae>%x00%cn <%ce>%x01").decode(errors="replace").split("\x01"):
            if "\0" in line:
                sha, author, committer = line.strip().split("\0")
                problems += check_text(f"commit {sha[:10]} author", author, denylist)
                problems += check_text(f"commit {sha[:10]} committer", committer, denylist)
        for line in git("log", "--all", "--format=%H%x00%B%x01").decode(errors="replace").split("\x01"):
            if "\0" in line:
                sha, msg = line.strip().split("\0", 1)
                problems += check_text(f"commit {sha[:10]} message", msg, denylist)
        for sha in git("rev-list", "--all", "--objects").decode().split("\n"):
            parts = sha.split(" ", 1)
            if len(parts) != 2:
                continue
            obj, path = parts
            if git("cat-file", "-t", obj).strip() != b"blob":
                continue
            if path == "scripts/leakguard.py" or path.startswith("tests/test_leakguard"):
                continue
            problems += check_path(path)
            text = decode(git("cat-file", "-p", obj))
            if text is not None:
                problems += check_text(f"{path}@{obj[:10]}", text, denylist)
    else:
        raise SystemExit(__doc__)
    return sorted(set(problems))


if __name__ == "__main__":
    found = scan(sys.argv[1] if len(sys.argv) > 1 else "")
    for f in found:
        print("LEAK:", f, file=sys.stderr)
    denylist_note = "with denylist" if load_denylist() else "WITHOUT denylist (set DECUMA_LEAK_DENYLIST)"
    print(f"leakguard {sys.argv[1]}: {len(found)} finding(s), {denylist_note}", file=sys.stderr)
    sys.exit(1 if found else 0)
