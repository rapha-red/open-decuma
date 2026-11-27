#!/usr/bin/env python3
"""English public names (ADR 0048): applies scripts/rename/map.json to a checkout.

    python3 scripts/rename/apply.py [root]

Idempotent. Rewrites only the public surface: dotted Command/query/event names, MCP tool names,
env vars, warning codes, a few literals, and JSON field names (serde rename on derived Rust
types plus key positions in JSON literals, Value access and SQL jsonb operators). Rust
identifiers, DB tables and columns and German texts stay as they are. Generated files
(openapi.json, SDK types, app client) are regenerated afterwards, not rewritten here.
"""
import json
import os
import re
import sys

ROOT = os.path.abspath(sys.argv[1] if len(sys.argv) > 1 else '.')
M = json.load(open(os.path.join(os.path.dirname(os.path.abspath(__file__)), 'map.json')))
SKIP_DIRS = {'.git', 'target', 'node_modules', 'dist', 'test-results', 'adr', 'rename'}
SKIP_FILES = {'openapi.json', 'api.gen.ts', 'types.py', 'types.rs', 'package-lock.json', 'Cargo.lock',
              # read the catalog or rule data, whose keys stay German
              'datev-pruefen.py', 'katalog-port.py', 'regelwerk-versionen.py', 'bmf-kurse.py', 'test_bmf_kurse.py'}
EXT = ('.rs', '.ts', '.svelte', '.py', '.md', '.toml', '.json', '.sql', '.sh', '.yaml', '.yml', '.html', '.txt', '.snap')
TEXTLIKE = ('Dockerfile', '.env.example')


def files():
    for d, dirs, fs in os.walk(ROOT):
        dirs[:] = [x for x in dirs if x not in SKIP_DIRS]
        for f in fs:
            if f in SKIP_FILES:
                continue
            if f.endswith(EXT) or f in TEXTLIKE or f.startswith('compose'):
                yield os.path.join(d, f)


def alt(keys):
    return '|'.join(re.escape(k) for k in sorted(keys, key=len, reverse=True))


DOTTED = M['dotted']
RE_DOTTED = re.compile(r'(?<![A-Za-z0-9_.])(' + alt(DOTTED) + r')(?![A-Za-z0-9_]|\.[a-z])')
TABLES = set()
for _d, _x, _fs in os.walk(os.path.join(ROOT, 'crates/decuma-store/migrations')):
    for _f in _fs:
        TABLES |= set(re.findall(r'create table (?:if not exists )?([a-z_]+)', open(os.path.join(_d, _f)).read()))
UNDER = {k.replace('.', '_'): v.replace('.', '_') for k, v in DOTTED.items()
         if k not in M['events'] and k.replace('.', '_') not in TABLES}
RE_UNDER_Q = re.compile(r'(["\'`])(' + alt(UNDER) + r')\1')
RE_UNDER_BARE = re.compile(r'(?<![A-Za-z0-9_])(' + alt(UNDER) + r')(?=\()')
RE_ENV = re.compile(r'(?:(?<=\\n)|(?<![A-Za-z0-9_]))(' + alt(M['env']) + r')(?![A-Za-z0-9_])')
WARN = M['warnings']
RE_WARN_Q = re.compile(r'(["`])(' + alt(WARN) + r')\1')
SINGLE = M['single']
F = M['fields']
FK = alt(F)
FD = {k.replace('_', '-'): v.replace('_', '-') for k, v in F.items()}
RE_FLAG = re.compile(r'(?<![A-Za-z0-9-])--(' + alt(FD) + r')(?![A-Za-z0-9-])')
RE_SORT = re.compile(r'''((?:"sortierung"|"sorting"|sortierung|sorting|sort)\s*:\s*["'`]-?)(''' + FK + r''')(?=["'`])''')
RE_FILTER = re.compile(r'filter:\s*\{[^{}]*\}')
RE_KEY = [
    # json! / dict / object literal key; not a read Belegfeld built by a helper (`"aussteller": f("..")`)
    re.compile(r'"(' + FK + r')"(\s*:)(?!:)(?!\s*[fg]\()'),
    re.compile(r'(?<=[A-Za-z0-9_)\]])\[\s*"(' + FK + r')"\s*\]'),  # v["key"] (index, not an array literal)
    re.compile(r'(\.(?:get|get_mut|remove|contains_key|insert|entry|pointer|take)\(\s*"/?)(' + FK + r')"'),
    re.compile(r"(->>?\s*')(" + FK + r")'"),                  # SQL jsonb ->> 'key'
    re.compile(r"(#>>?\s*'\{)(" + FK + r")([,}])"),
]


NO_KEYS = {'crates/decuma-commands/src/chain.rs', 'crates/decuma-server/src/export.rs', 'scripts/verify_chain.py',
           'scripts/verify_export.py', 'scripts/verify_meldungsstand.py', 'crates/decuma-store/src/isolation.rs'}
PROTECT = ('"v": 1', '"v": FORMAT', 'FORMAT_VERSION')


def protected_ranges(text):
    """json!(...) blocks of hashed formats (Meldungsstand, Command-Log entry) keep their keys; so do
    the variable names of a seed's `merke` map (its values, result paths, follow the field names)."""
    out = [(m.start(), m.end()) for m in re.finditer(r'"merke":\s*\{[^{}]*\}', text)]
    # a Belegfeld `{wert, zustand}` of read Belegdaten keeps its keys
    out += [(m.start(), m.end()) for m in re.finditer(r'\{[^{}]*"wert"[^{}]*"(?:zustand|state)"[^{}]*\}|\{[^{}]*"(?:zustand|state)"[^{}]*"wert"[^{}]*\}', text)]
    # a fake reading (`fake.setzen(..)`) is Belegdaten fields: German keys
    for m in re.finditer(r'fake\.setzen\(', text):
        i = text.find('json!(', m.end())
        if i < 0 or i - m.end() > 200:
            continue
        depth, j = 0, i + 5
        while j < len(text):
            depth += {'(': 1, ')': -1}.get(text[j], 0)
            if depth == 0:
                break
            j += 1
        out.append((i, j))
    # stored Angabe values (`werte`) keep their German keys
    out += [(m.start(), m.end()) for m in re.finditer(r'\("[a-z_]+", json!\(\{[^{}]*\}\)\)', text)]
    for m in re.finditer(r'"(?:werte?|bezug|felder)":\s*\{', text):
        depth, j = 0, m.end() - 1
        while j < len(text):
            depth += {'{': 1, '}': -1}.get(text[j], 0)
            if depth == 0:
                break
            j += 1
        out.append((m.start(), j))
    for m in re.finditer(r'json!\(', text):
        depth, j = 0, m.end() - 1
        while j < len(text):
            depth += {'(': 1, ')': -1}.get(text[j], 0)
            if depth == 0:
                break
            j += 1
        block = text[m.start():j]
        if any(p in block for p in PROTECT) or '"zustand": "' in block:
            out.append((m.start(), j))
    return sorted(out)


def belegfeld(text):
    """After key renames: a field of read Belegdaten keeps `zustand` (see protected_ranges)."""
    return text


def merke_values(text):
    def fix(m):
        body = re.sub(r'(:\s*)"([^"]*)"', lambda q: q.group(1) + '"' + '.'.join(F.get(p, p) for p in q.group(2).split('.')) + '"', m.group(1))
        return '"merke": {' + body + '}'
    return re.sub(r'"merke":\s*\{([^{}]*)\}', fix, text)


def key_sub(text):
    rs = []
    for a, b in protected_ranges(text):
        if rs and a <= rs[-1][1]:
            rs[-1] = (rs[-1][0], max(rs[-1][1], b))
        else:
            rs.append((a, b))
    if not rs:
        return key_sub_plain(text)
    parts, last = [], 0
    for a, b in rs:
        parts.append(key_sub_plain(text[last:a]))
        parts.append(text[a:b])
        last = b
    parts.append(key_sub_plain(text[last:]))
    return ''.join(parts)


def key_sub_plain(text):
    text = belegfeld(text)
    text = RE_KEY[0].sub(lambda m: '"' + F[m.group(1)] + '"' + m.group(2), text)
    text = RE_KEY[1].sub(lambda m: m.group(0).replace('"' + m.group(1) + '"', '"' + F[m.group(1)] + '"'), text)
    text = RE_KEY[2].sub(lambda m: m.group(1) + F[m.group(2)] + '"', text)
    text = RE_KEY[3].sub(lambda m: m.group(1) + F[m.group(2)] + "'", text)
    text = RE_KEY[4].sub(lambda m: m.group(1) + F[m.group(2)] + m.group(3), text)
    return text


# --- serde rename on derived Rust types -------------------------------------------------------
RE_FIELD = re.compile(r'^(\s*)(pub(?:\([^)]*\))?\s+)?(r#)?([a-z_][a-z0-9_]*)\s*:(?!:)')
RE_ITEM = re.compile(r'^\s*(?:pub(?:\([^)]*\))?\s+)?(struct|enum)\s+([A-Za-z0-9_]+)')
report = []
R_F = {'type': 'typ', 'kind': 'art'}
RF = {}
for _k, _v in M['fields'].items():
    RF[_v] = None if _v in RF else _k


def serde_rename(path, text):
    lines = text.split('\n')
    out = []
    derived = False
    schema = False
    i = 0
    while i < len(lines):
        line = lines[i]
        s = line.strip()
        if s.startswith('#[derive(') and re.search(r'\b(Serialize|Deserialize)\b', s):
            derived = True
            schema = 'JsonSchema' in s
        elif s.startswith('#[derive(') and 'JsonSchema' in s and derived:
            schema = True
        m = RE_ITEM.match(line)
        if m and derived and line.rstrip().endswith('{'):
            derived = False
            name = m.group(2)
            scoped = M['scoped_fields'].get(name, {})
            schema = (schema or name in M['public_structs']) and not path.startswith(tuple(M['keep_paths'])) and f'{path}::{name}' not in M.get('keep_structs', [])
            # rename an internally tagged enum's tag (public types only; a kept type gets its tag back)
            j = len(out) - 1
            while j >= 0 and out[j].strip().startswith(('#[', '///', '//')):
                t = re.search(r'tag = "([a-z_]+)"', out[j])
                if t and schema and t.group(1) in F and f'{path}::{name}' not in M.get('keep_tags', []):
                    out[j] = out[j].replace(f'tag = "{t.group(1)}"', f'tag = "{F[t.group(1)]}"')
                elif t and (path.startswith(tuple(M['keep_paths'])) or f'{path}::{name}' in M.get('keep_structs', []) + M.get('keep_tags', [])) and t.group(1) in R_F:
                    out[j] = out[j].replace(f'tag = "{t.group(1)}"', f'tag = "{R_F[t.group(1)]}"')
                j -= 1
            out.append(line)
            depth, k, existing = 1, i + 1, set()
            while k < len(lines) and depth > 0:
                fm = RE_FIELD.match(lines[k])
                if fm and depth == (1 if m.group(1) == 'struct' else 2):
                    existing.add(fm.group(4))
                depth += lines[k].count('{') - lines[k].count('}')
                k += 1
            depth, i, attrs, seen = 1, i + 1, [], {}
            body = []
            while i < len(lines) and depth > 0:
                ln = lines[i]
                st = ln.strip()
                fm = RE_FIELD.match(ln)
                target = depth == 1 if m.group(1) == 'struct' else depth == 2
                if fm and target and not st.startswith(('//', '#')):
                    f = fm.group(4)
                    new = scoped.get(f) or F.get(f)
                    a = ' '.join(attrs)
                    final = new or f
                    if schema and re.search(r'serde\([^)]*\b(rename|flatten|skip)\b(?!_)', a):
                        new = None
                        final = f
                    if new and (new in seen.values() or new in existing):
                        report.append(f'{path}: {name}.{f} -> {new} collides; kept')
                        new = None
                    if not schema:
                        # only types of the public surface (they derive JsonSchema) are renamed; rule data,
                        # case files and other formats keep their keys: undo an earlier rename
                        mine = scoped.get(f) or F.get(f)
                        if mine and body and body[-1].strip() == f'#[serde(rename = "{mine}")]':
                            body.pop()
                        new = None
                    if new:
                        body.append(f'{fm.group(1)}#[serde(rename = "{new}")]')
                    if not new and f in seen.values():
                        report.append(f'{path}: {name}.{f} collides with a renamed field')
                    seen[f] = new or f
                    attrs = []
                elif st.startswith('#['):
                    attrs.append(st)
                elif st and not st.startswith('//'):
                    attrs = []
                if m.group(1) == 'enum' and depth == 1 and re.match(r'^\s*[A-Z][A-Za-z0-9]*\s*\{', ln):
                    seen = {}
                    one = re.match(r'^(\s*[A-Z][A-Za-z0-9]*\s*\{)(.*)(\}\s*,?\s*)$', ln)
                    if one and schema:
                        def inline(q):
                            f = q.group(2)
                            new = F.get(f)
                            return q.group(1) + (f'#[serde(rename = "{new}")] ' if new else '') + f + q.group(3)
                        inner = re.sub(r'(^|,\s*)(?!#)([a-z_][a-z0-9_]*)(\s*:(?!:))', inline, one.group(2).strip())
                        if '#[serde(rename' not in one.group(2):
                            ln = one.group(1) + ' ' + inner + ' ' + one.group(3).lstrip()
                body.append(ln)
                depth += ln.count('{') - ln.count('}')
                i += 1
            out.extend(body)
            continue
        if m or (s and not s.startswith(('#', '//'))):
            derived = False
        out.append(line)
        i += 1
    return '\n'.join(out)


RE_QF = re.compile(r'(?<!alias = )"(' + FK + r')"')


def quoted_all(text):
    """Every quoted field name in SECRET lists, FREIGABE_ORT placeholders and Spalten blocks."""
    text = re.sub(r'const SECRET[^\n]*', lambda m: RE_QF.sub(lambda q: '"' + F[q.group(1)] + '"', m.group(0)), text)
    text = re.sub(r'FREIGABE_ORT[^\n]*', lambda m: re.sub(r'\{(' + FK + r')\}', lambda q: '{' + F[q.group(1)] + '}', m.group(0)), text)
    out, last = [], 0
    for m in re.finditer(r'Spalten \{', text):
        if m.start() < last:
            continue
        depth, j = 0, m.end() - 1
        while j < len(text):
            depth += {'{': 1, '}': -1}.get(text[j], 0)
            if depth == 0:
                break
            j += 1
        out.append(text[last:m.start()])
        out.append(RE_QF.sub(lambda q: '"' + F[q.group(1)] + '"', text[m.start():j]))
        last = j
    out.append(text[last:])
    return ''.join(out)


# A field renamed together with its enum values (`seite: soll` -> `side: debit`), where the key and
# a literal value stand together: quoted keys, and comparisons of a read value (`.side === 'debit'` in
# TypeScript). Bare keys in TypeScript and values held in variables are left to svelte-check (local
# state of a screen may keep its own words and map them at the call).
VALUES = [
    (k, v['key'], v['values'], re.compile(r'''(["'])''' + re.escape(k) + r'''\1(\s*:\s*)(["'])(''' + alt(v['values']) + r''')\3'''),
     re.compile(r'''(?<![A-Za-z0-9_])''' + re.escape(k) + r'''(\s*:\s*)(["'])(''' + alt(v['values']) + r''')\2'''),
     re.compile(r'''(\.''' + re.escape(k) + r'''|\[["']''' + re.escape(k) + r'''["']\])(\s*[!=]==?\s*)(["'])(''' + alt(v['values']) + r''')\3'''))
    for k, v in M.get('values', {}).items()
]


def values(rel, t):
    for k, key, vals, quoted, bare, cmp in VALUES:
        t = quoted.sub(lambda m: m.group(1) + key + m.group(1) + m.group(2) + m.group(3) + vals[m.group(4)] + m.group(3), t)
        # `.seite == "soll"` in Rust is a field of a Rust value, not of JSON: only `["seite"]` there
        t = cmp.sub(lambda m: m.group(0) if m.group(1).startswith('.') and not rel.endswith(('.ts', '.svelte'))
                    else m.group(1).replace(k, key) + m.group(2) + m.group(3) + vals[m.group(4)] + m.group(3), t)
    return t


def edit(path, text):
    rel = os.path.relpath(path, ROOT)
    t = RE_DOTTED.sub(lambda m: DOTTED[m.group(1)], text)
    if not ('/src/' in rel and rel.startswith('crates/')) or rel.startswith(('crates/decuma-server/src/', 'crates/decuma-mcp/src/')):
        t = values(rel, t)
    if ('/tests/' in rel and not rel.startswith('app/')) or rel.startswith(('sdk/', 'docs/sdk', 'crates/decuma-mcp/')):
        t = RE_UNDER_Q.sub(lambda m: m.group(1) + UNDER[m.group(2)] + m.group(1), t)
    if rel.startswith(('sdk/', 'docs/sdk')) or rel.endswith('.py'):
        t = RE_UNDER_BARE.sub(lambda m: UNDER[m.group(1)], t)
    t = RE_ENV.sub(lambda m: M['env'][m.group(1)], t)
    for a, b in M['literal'].items():
        t = re.sub(re.escape(a) + r'(?![a-z])', b, t)
    for a, b in SINGLE.items():
        t = t.replace(f'queries/{a}', f'queries/{b}').replace(f"query('{a}'", f"query('{b}'")
        if rel.endswith('.rs'):
            t = t.replace(f'"{a}"', f'"{b}"')
        if rel.endswith('.md'):
            t = t.replace(f'`{a}`', f'`{b}`')
    if rel.endswith(('.rs', '.md', '.py', '.ts')) and not rel.startswith('deploy/') and rel != 'crates/decuma-server/tests/setup.rs':
        t = RE_FLAG.sub(lambda m: '--' + FD[m.group(1)], t)
    t = RE_SORT.sub(lambda m: m.group(1) + F[m.group(2)], t)
    if rel.endswith(('.ts', '.svelte')):
        t = RE_FILTER.sub(lambda m: re.sub(r'(?<![A-Za-z0-9_.])(' + FK + r')(\s*:)', lambda q: F[q.group(1)] + q.group(2), m.group(0)), t)
    if rel.endswith(('.rs', '.ts', '.svelte', '.py', '.md')) and '/tests/cases/' not in rel:
        t = RE_WARN_Q.sub(lambda m: m.group(1) + WARN[m.group(2)] + m.group(1), t)
    domain_src = '/src/' in rel and rel.startswith('crates/') and not re.match(r'crates/decuma-(cli|mcp|api)/|crates/decuma-server/src/(lib|mcp|run|dateien)\.rs', rel) and not rel.endswith('.json')
    data_reader = domain_src or '/tests/cases/' in rel or rel.endswith('.rs') and re.search(r'toml::|\.toml"', text) and not rel.startswith('crates/decuma-server/tests/')
    if rel.endswith('.json') and rel.startswith('tests/fixtures/'):
        t = merke_values(t)
    if rel not in NO_KEYS and rel not in M.get('no_key_files', []) and not data_reader and not rel.startswith(tuple(M['keep_paths'])) and (rel.endswith(('.rs', '.py')) or (rel.endswith('.json') and rel.startswith(('tests/', 'crates/'))) or (rel.endswith(('.ts', '.md')) and rel.startswith(('sdk/', 'docs/sdk')))):
        t = key_sub(t)
        t = re.sub(r'(\["felder"\]\["[a-z_]+"\])\["state"\]', r'\1["zustand"]', t)
        t = t.replace('["felder"]["rows"]', '["felder"]["zeilen"]')
        # a read into stored Angabe values keeps the German key
        t = re.sub(r'(\["(?:werte?|eigenbeleg)"\])\["([a-z_]+)"\]', lambda m: m.group(1) + '["' + (RF.get(m.group(2)) or m.group(2)) + '"]', t)
        # the context sent to a decision port is the port's own format (German keys)
        t = re.sub(r'(kontext\[")([a-z_]+)("\])', lambda m: m.group(1) + (RF.get(m.group(2)) or m.group(2)) + m.group(3), t)
        # the income-tax engine's result keeps its German keys
        t = re.sub(r'(\["anlagen_v"\]\[\d+\])\["rows"\]', r'\1["zeilen"]', t)
        # a Buchung line's side is `seite` (Soll/Haben), only list paging is `page`
        t = re.sub(r'\b(z|gegen|rl\[\d\])\["page"\]', r'\1["seite"]', t)
        # policy cells are keyed by actor kind, which stays German
        t = t.replace('["cells"]["rule"]', '["cells"]["regel"]')
        # an enum variant is a value, not a field: `grundlage: { vorjahr: ... }`
        t = re.sub(r'("grundlage":\s*\{\s*)"prior_year"', r'\1"vorjahr"', t)
    if rel.endswith('.rs') and rel not in NO_KEYS:
        t = quoted_all(t)
    if rel.endswith('.rs') and not rel.startswith('sdk/'):
        t = serde_rename(rel, t)
    return t


changed = 0
for p in files():
    try:
        text = open(p, encoding='utf-8').read()
    except (UnicodeDecodeError, OSError):
        continue
    new = edit(p, text)
    if new != text:
        open(p, 'w', encoding='utf-8').write(new)
        changed += 1
print(f'apply.py: {changed} files changed')
for r in report:
    print(r)
