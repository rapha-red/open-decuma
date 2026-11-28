#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Generates the typed part of the Python and Rust SDKs from openapi/openapi.json and sets the
version of all three SDKs to the version of the document (ADR 0033). The TypeScript types come
from openapi-typescript (`npm run gen` in sdk/typescript).

Only the JSON Schema subset the registry emits is understood; anything else stops the run with
the place it was found, so a new construct is never turned into a silent `Any`.

    python3 sdk/generate.py
"""

import json
import re
import subprocess
import sys
from pathlib import Path

SDK = Path(__file__).resolve().parent
DOC = json.loads((SDK.parent / "openapi" / "openapi.json").read_text())
SCHEMAS = DOC["components"]["schemas"]
VERSION = DOC["info"]["version"]
# The hand-written core has its own Problem, whose code stays a string so that a code added to
# the instance later does not break an older SDK.
SKIP = {"Problem"}
OP = re.compile(r"^/v1/(commands|queries)/([a-z0-9_.]+)$")
FILES = {"/v1/files", "/v1/files/{ref}"}  # `upload` and `datei` of the hand-written cores
RUST_KEYWORDS = set(
    "as async await box break const continue crate do dyn else enum extern false final fn for if impl in let loop "
    "macro match mod move mut override priv pub ref return self static struct super trait true try type typeof "
    "unsafe use virtual where while yield".split()
)


def fail(where, why):
    sys.exit(f"generate.py: {where}: {why}")


def ref_name(s):
    return s["$ref"].rsplit("/", 1)[1]


def is_null(s):
    return isinstance(s, dict) and s.get("type") == "null"


def classify(s, where):
    """One schema as a small tuple both emitters read."""
    if s is True or (isinstance(s, dict) and not {"type", "$ref", "anyOf", "oneOf", "enum", "const"} & s.keys()):
        return ("any",)
    if "$ref" in s:
        return ("ref", ref_name(s))
    if "anyOf" in s:
        rest = [x for x in s["anyOf"] if not is_null(x)]
        if len(s["anyOf"]) == 2 and len(rest) == 1:
            return ("null", rest[0])
        fail(where, "anyOf other than [schema, null]")
    if "oneOf" in s:
        fail(where, "oneOf inside a property (only named schemas)")
    t = s["type"]
    ts = t if isinstance(t, list) else [t]
    if "null" in ts:
        rest = [x for x in ts if x != "null"]
        return ("null", {**s, "type": rest[0] if len(rest) == 1 else rest})
    if sorted(ts) == ["number", "string"]:
        return ("decimal",)
    if ts == ["string"]:
        if "enum" in s or "const" in s:
            return ("enum", s.get("enum", [s.get("const")]))
        return ("string", s.get("format"))
    if ts == ["integer"]:
        return ("int", s.get("format"))
    if ts == ["number"]:
        return ("float", s.get("format"))
    if ts == ["boolean"]:
        return ("bool",)
    if ts == ["array"] and "prefixItems" in s and "items" not in s:
        return ("tuple", s["prefixItems"])
    if ts == ["array"]:
        return ("array", s["items"])
    if ts == ["object"] and "properties" in s:
        return ("inline", s)
    if ts == ["object"] and "properties" not in s and isinstance(s.get("additionalProperties"), dict):
        return ("map", s["additionalProperties"])
    if ts == ["object"] and "properties" not in s and len(s.get("patternProperties", {})) == 1:
        return ("map", next(iter(s["patternProperties"].values())))  # keys are checked by the instance
    fail(where, f"unsupported schema {json.dumps(s)[:160]}")


def shape(name, s):
    """What a named schema becomes: struct, enum (strings), tagged (internally), external, alias."""
    if "oneOf" in s:
        vs = s["oneOf"]
        if all(v.get("type") == "string" for v in vs):
            return ("enum", [x for v in vs for x in v.get("enum", [v.get("const")])])
        if all(v.get("type") == "object" for v in vs):
            consts = [
                {k for k, p in v.get("properties", {}).items() if isinstance(p, dict) and "const" in p} for v in vs
            ]
            tag = set.intersection(*consts)
            if len(tag) == 1:
                return ("tagged", tag.pop(), vs)
            if all(len(v.get("required", [])) == 1 == len(v.get("properties", {})) for v in vs):
                return ("external", vs)
        fail(name, "oneOf that is neither strings nor tagged objects")
    if "anyOf" in s and all(v.get("type") == "object" and v.get("required") for v in s["anyOf"]):
        return ("untagged", s["anyOf"])  # told apart by their required keys
    if s.get("type") == "object" and ("properties" in s or s.get("additionalProperties") is False):
        return ("struct", s)
    if s.get("type") == "string" and "enum" in s:
        return ("enum", s["enum"])
    return ("alias", s)


def pascal(text):
    parts = [p for p in re.split(r"[^A-Za-z0-9]+", text) if p]
    out = "".join(p[:1].upper() + p[1:].lower() for p in parts)
    return out if out[:1].isalpha() else "V" + out


def doc_lines(text, indent, prefix):
    return [f"{indent}{prefix}{line}".rstrip() for line in (text or "").strip().splitlines() if text]


def operations():
    ops = []
    for path, item in DOC["paths"].items():
        if path in FILES:
            continue
        m = OP.match(path)
        if not m or list(item) != ["post"]:
            fail(path, "a route that is neither a Command nor a query; extend the hand-written cores")
        o = item["post"]
        body = o["requestBody"]["content"]["application/json"]["schema"]["properties"]
        payload = ref_name(body["payload"]) if "payload" in body else None
        result = o["responses"]["200"]["content"]["application/json"]["schema"]
        ops.append(
            {
                "kind": m.group(1),
                "name": m.group(2),
                "method": m.group(2).replace(".", "_"),
                "payload": payload,
                "result": result,
                "summary": o.get("summary", ""),
                "x": o["x-decuma"],
            }
        )
    return sorted(ops, key=lambda o: (o["kind"], o["name"]))


def inline_name(names, where, s):
    """A name for an object written inline in a property: parent and property, as PascalCase."""
    name = pascal(where.replace(".", "_"))
    if name in SCHEMAS or names.get(name, s) != s:
        fail(where, f"generated name {name} is taken")
    names[name] = s
    return name


def op_aliases(ops, ty):
    """Stable names per operation, `<Operation>Payload` and `<Operation>Output` (`BefehlPruefenPayload`):
    the schema names of the document carry a number where two schemas share a name (`Pruefung2`), and
    that number moves when the registry grows. Returns (alias, target) pairs."""
    out = []
    for o in ops:
        base = "".join(p[:1].upper() + p[1:] for p in o["method"].split("_"))
        for suffix, target in (("Payload", o["payload"] or "Leer"), ("Output", ty(o["result"], o["name"]))):
            if base + suffix in SCHEMAS and base + suffix != target:
                fail(o["name"], f"alias {base + suffix} is taken by a schema")
            if base + suffix != target:  # a schema that already has the stable name needs no alias
                out.append((base + suffix, target))
    return out


def all_optional(name):
    s = SCHEMAS.get(name, {})
    return shape(name, s)[0] == "struct" and not s.get("required")


# ---------- Rust ----------


class Rust:
    def __init__(self):
        self.out = []
        self.extra = {}  # inline enums of properties, by generated name
        self.inline = {}  # inline objects of properties, by generated name

    def ty(self, s, where):
        c = classify(s, where)
        k = c[0]
        if k == "any":
            return "serde_json::Value"
        if k == "ref":
            return c[1]
        if k == "null":
            return f"Option<{self.ty(c[1], where)}>"
        if k == "decimal":
            return "rust_decimal::Decimal"
        if k == "inline":
            return inline_name(self.inline, where, c[1])
        if k == "enum":
            name = pascal(where.replace(".", "_"))
            if name in SCHEMAS or self.extra.get(name, c[1]) != c[1]:
                fail(where, f"generated enum name {name} is taken")
            self.extra[name] = c[1]
            return name
        if k == "string":
            return {
                None: "String",
                "uuid": "uuid::Uuid",
                "date": "chrono::NaiveDate",
                "date-time": "chrono::DateTime<chrono::Utc>",
            }.get(c[1]) or fail(where, f"string format {c[1]}")
        if k == "int":
            return {
                None: "i64",
                "int32": "i32",
                "int64": "i64",
                "uint": "u64",
                "uint8": "u8",
                "uint32": "u32",
                "uint64": "u64",
            }.get(c[1]) or fail(where, f"integer format {c[1]}")
        if k == "float":
            return {None: "f64", "double": "f64", "float": "f32"}.get(c[1]) or fail(where, f"number format {c[1]}")
        if k == "bool":
            return "bool"
        if k == "tuple":
            return "(" + ", ".join(self.ty(x, where + "()") for x in c[1]) + ")"
        if k == "array":
            return f"Vec<{self.ty(c[1], where + '[]')}>"
        if k == "map":
            return f"std::collections::BTreeMap<String, {self.ty(c[1], where + '{}')}>"

    def fields(self, s, where, indent, skip=(), pub="pub ", boxed=None):
        lines, required = [], set(s.get("required", []))
        for key, p in sorted(s.get("properties", {}).items()):
            if key in skip:
                continue
            t = self.ty(p, f"{where}.{key}")
            if t == boxed:
                t = f"Box<{t}>"  # a direct recursion needs a known size
            if key not in required and not t.startswith("Option<"):
                t = f"Option<{t}>"
            lines += doc_lines(isinstance(p, dict) and p.get("description"), indent, "/// ")
            if t.startswith("Option<"):
                lines.append(f'{indent}#[serde(default, skip_serializing_if = "Option::is_none")]')
            ident = f"r#{key}" if key in RUST_KEYWORDS else key
            lines.append(f"{indent}{pub}{ident}: {t},")
        return lines

    def enum(self, name, values, description=None):
        lines = doc_lines(description, "", "/// ")
        lines += ["#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]", f"pub enum {name} {{"]
        names = [pascal(v) for v in values]
        if len(set(names)) < len(names):  # values told apart only by separators: name them
            words = {".": " dot ", "-": " dash ", "/": " slash "}
            names = [pascal("".join(words.get(ch, ch) for ch in v)) for v in values]
        if len(set(names)) < len(names):
            fail(name, "two values map to one variant")
        for v, variant in zip(values, names):
            lines += [f'    #[serde(rename = "{v}")]', f"    {variant},"]
        return lines + ["}", ""]

    def define(self, name, s):
        sh = shape(name, s)
        desc = s.get("description")
        if sh[0] == "enum":
            return self.enum(name, sh[1], desc)
        lines = doc_lines(desc, "", "/// ")
        if sh[0] == "struct":
            body = self.fields(s, name, "    ")
            derive = "Default, " if all(" Option<" in b for b in body if b.lstrip().startswith("pub ")) else ""
            return lines + [
                f"#[derive(Debug, Clone, PartialEq, {derive}Serialize, Deserialize)]",
                f"pub struct {name} {{",
                *body,
                "}",
                "",
            ]
        if sh[0] == "tagged":
            tag, vs = sh[1], sh[2]
            lines += ["#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]", f'#[serde(tag = "{tag}")]']
            lines.append(f"pub enum {name} {{")
            for v in vs:
                value = v["properties"][tag]["const"]
                lines += doc_lines(v.get("description"), "    ", "/// ")
                lines += [f'    #[serde(rename = "{value}")]', f"    {pascal(value)} {{"]
                lines += self.fields(v, f"{name}.{value}", "        ", skip={tag}, pub="")
                lines.append("    },")
            return lines + ["}", ""]
        if sh[0] == "external":
            lines += ["#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]", f"pub enum {name} {{"]
            for v in sh[1]:
                key, p = next(iter(v["properties"].items()))
                lines += doc_lines(v.get("description"), "    ", "/// ")
                lines += [f'    #[serde(rename = "{key}")]', f"    {pascal(key)}({self.ty(p, f'{name}.{key}')}),"]
            return lines + ["}", ""]
        if sh[0] == "untagged":
            lines += ["#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]", "#[serde(untagged)]"]
            lines.append(f"pub enum {name} {{")
            for v in sh[1]:
                lines += doc_lines(v.get("description"), "    ", "/// ")
                lines.append(f"    {pascal(v['required'][0])} {{")
                lines += self.fields(v, f"{name}.{v['required'][0]}", "        ", pub="", boxed=name)
                lines.append("    },")
            return lines + ["}", ""]
        return lines + [f"pub type {name} = {self.ty(s, name)};", ""]

    def render(self, ops):
        body = []
        for name in sorted(SCHEMAS):
            if name not in SKIP:
                body += self.define(name, SCHEMAS[name])
        done = set()
        while set(self.inline) - done:  # an inline object may hold another
            for name in sorted(set(self.inline) - done):
                done.add(name)
                body += self.define(name, self.inline[name])
        for name in sorted(self.extra):
            body += self.enum(name, self.extra[name])
        methods = ["impl crate::Client {"]
        for o in ops:
            p = f"&{o['payload']}" if o["payload"] else "&Leer"
            r = self.ty(o["result"], o["name"])
            r = f"crate::Outcome<{r}>"
            methods += doc_lines(o["summary"], "    ", "/// ")
            if o["kind"] == "commands":
                methods += [
                    f"    pub async fn {o['method']}(&self, payload: {p}, opts: &crate::Opts) -> Result<{r}, crate::Error> {{",
                    f'        self.command("{o["name"]}", payload, opts).await',
                ]
            else:
                methods += [
                    f"    pub async fn {o['method']}(&self, payload: {p}) -> Result<{r}, crate::Error> {{",
                    f'        self.query("{o["name"]}", payload).await',
                ]
            methods.append("    }")
        methods.append("}")
        aliases = [f"pub type {a} = {t};" for a, t in op_aliases(ops, self.ty)]
        return "\n".join(
            [
                "// SPDX-License-Identifier: Apache-2.0",
                f"//! Types and one method per Command and query of the Decuma API {VERSION}.",
                "//! Generated by sdk/generate.py from openapi/openapi.json; do not edit.",
                "// Names follow the wire exactly (schema and property names of the document).",
                "#![allow(clippy::all, non_camel_case_types, non_snake_case)]",
                "",
                "use serde::{Deserialize, Serialize};",
                "",
                *body,
                "// Stable names per operation: `<Operation>Payload`, `<Operation>Output`.",
                *aliases,
                "",
                *methods,
                "",
            ]
        )


# ---------- Python ----------


class Python:
    def __init__(self):
        self.classes, self.aliases, self.inline = [], {}, {}

    def ty(self, s, where):
        c = classify(s, where)
        k = c[0]
        if k == "any":
            return "Any"
        if k == "ref":
            return c[1]
        if k == "null":
            return f"{self.ty(c[1], where)} | None"
        if k == "decimal":
            return "Decimal | str"
        if k == "inline":
            name = inline_name(self.inline, where, c[1])
            self.typeddict(name, c[1], name, c[1].get("description"))
            return name
        if k == "enum":
            return "Literal[" + ", ".join(json.dumps(v) for v in c[1]) + "]"
        if k == "string":
            return "str"
        if k == "int":
            return "int"
        if k == "float":
            return "float"
        if k == "bool":
            return "bool"
        if k == "tuple":
            return "tuple[" + ", ".join(self.ty(x, where + "()") for x in c[1]) + "]"
        if k == "array":
            return f"list[{self.ty(c[1], where + '[]')}]"
        if k == "map":
            return f"dict[str, {self.ty(c[1], where + '{}')}]"

    def typeddict(self, name, s, where, desc=None):
        lines = [f"class {name}(TypedDict):"]
        if desc:
            lines.append(f"    {json.dumps(desc, ensure_ascii=False)}")
        required = set(s.get("required", []))
        for key, p in sorted(s.get("properties", {}).items()):
            t = self.ty(p, f"{where}.{key}")
            lines.append(f"    {key}: {t if key in required else f'NotRequired[{t}]'}")
        if len(lines) == 1:
            lines.append("    pass")
        self.classes.append("\n".join(lines))

    def define(self, name, s):
        sh = shape(name, s)
        if sh[0] == "enum":
            self.aliases[name] = "Literal[" + ", ".join(json.dumps(v) for v in sh[1]) + "]"
        elif sh[0] == "struct":
            self.typeddict(name, s, name, s.get("description"))
        elif sh[0] == "tagged":
            names = []
            for v in sh[2]:
                n = name + pascal(v["properties"][sh[1]]["const"])
                self.typeddict(n, v, n, v.get("description"))
                names.append(n)
            self.aliases[name] = " | ".join(names)
        elif sh[0] in ("external", "untagged"):
            names = []
            for v in sh[1]:
                n = name + pascal(v["required"][0])
                self.typeddict(n, v, n, v.get("description"))
                names.append(n)
            self.aliases[name] = " | ".join(names)
        else:
            self.aliases[name] = self.ty(s, name)

    def render(self, ops):
        for name in sorted(SCHEMAS):
            if name not in SKIP:
                self.define(name, SCHEMAS[name])
        # Aliases are evaluated at import: each after the aliases it names (classes come first).
        done, ordered = set(), []

        def visit(n):
            if n in done:
                return
            done.add(n)
            for m in re.findall(r"[A-Za-z_][A-Za-z0-9_]*", self.aliases[n]):
                if m in self.aliases and m != n:
                    visit(m)
            ordered.append(n)

        for n in sorted(self.aliases):
            visit(n)
        aliases = [f"{a} = {t}" for a, t in op_aliases(ops, self.ty)]
        methods = [
            "class Methods:",
            '    """One method per Command and query; each calls `command` or `query` of the client."""',
            "",
            "    command: Callable[..., Any]",
            "    query: Callable[..., Any]",
        ]
        for o in ops:
            p = o["payload"]
            r = self.ty(o["result"], o["name"])
            opt = not p or all_optional(p)
            arg = f"payload: {p or 'Leer'} | None = None" if opt else f"payload: {p}"
            methods.append("")
            if o["kind"] == "commands":
                methods.append(
                    f"    def {o['method']}(self, {arg}, *, idempotency_key: str | None = None, "
                    f"rationale: str | None = None) -> {r}:"
                )
                methods.append(f"        {json.dumps(o['summary'], ensure_ascii=False)}")
                methods.append(
                    f'        return self.command("{o["name"]}", payload, idempotency_key=idempotency_key, '
                    "rationale=rationale)"
                )
            else:
                methods.append(f"    def {o['method']}(self, {arg}) -> {r}:")
                methods.append(f"        {json.dumps(o['summary'], ensure_ascii=False)}")
                methods.append(f'        return self.query("{o["name"]}", payload)')
        return "\n".join(
            [
                "# SPDX-License-Identifier: Apache-2.0",
                f'"""Types and one method per Command and query of the Decuma API {VERSION}.',
                "",
                'Generated by sdk/generate.py from openapi/openapi.json; do not edit."""',
                "",
                "from __future__ import annotations",
                "",
                "from decimal import Decimal",
                "from typing import Any, Callable, Literal, NotRequired, TypedDict",
                "",
                f'VERSION = "{VERSION}"',
                "",
                *[f"{c}\n\n" for c in self.classes],
                *[f"{n} = {self.aliases[n]}" for n in ordered],
                "",
                "# Stable names per operation: `<Operation>Payload`, `<Operation>Output`.",
                *aliases,
                "",
                "",
                *methods,
                "",
            ]
        )


def set_version(path, pattern, repl):
    text = path.read_text()
    new, n = re.subn(pattern, repl, text, count=1, flags=re.M)
    if n != 1:
        fail(path, "no version field")
    path.write_text(new)


def main():
    ops = operations()
    rs = SDK / "rust" / "src" / "types.rs"
    rs.write_text(Rust().render(ops))
    subprocess.run(["rustfmt", "--edition", "2024", str(rs)], check=True)
    (SDK / "python" / "decuma" / "types.py").write_text(Python().render(ops))
    set_version(SDK / "rust" / "Cargo.toml", r'^version = ".*"$', f'version = "{VERSION}"')
    set_version(SDK / "python" / "pyproject.toml", r'^version = ".*"$', f'version = "{VERSION}"')
    set_version(SDK / "typescript" / "package.json", r'^  "version": ".*",$', f'  "version": "{VERSION}",')
    print(f"generated the Python and Rust SDKs for {len(ops)} Commands and queries, version {VERSION}")


if __name__ == "__main__":
    main()
