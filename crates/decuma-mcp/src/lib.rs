//! Decuma as an MCP server. Its tools are the Commands and queries of the registry, nothing else,
//! filtered by what the caller may use. Two transports share [`handle`]: `decuma mcp` on standard
//! input and output (newline-delimited JSON-RPC 2.0), which calls the REST API of the instance,
//! and the Streamable HTTP endpoint of the server (`/mcp`), which calls the executor in process.
//!
//! Protocol revisions: 2026-07-28 (per-request `_meta`, `server/discover`, no handshake) and the
//! handshake revisions 2025-11-25, 2025-06-18 and 2025-03-26 (`initialize`), served alike and
//! without state.

use decuma_cli::{Client, Problem, inline_schema};
use decuma_commands::area::Area;
use decuma_commands::{BoxFuture, KONTO_MIT_SCHLUESSEL, Kind, Registry, Scope};
use serde_json::{Value, json};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWrite, AsyncWriteExt};

/// The revision without handshake.
pub const MODERN: &str = "2026-07-28";
/// The handshake revisions, newest first.
pub const LEGACY: &[&str] = &["2025-11-25", "2025-06-18", "2025-03-26"];
const VERSION_META: &str = "io.modelcontextprotocol/protocolVersion";

/// JSON-RPC and MCP error codes this server answers with.
pub mod fehler {
    pub const PARSE: i64 = -32700;
    pub const INVALID_REQUEST: i64 = -32600;
    pub const METHOD_NOT_FOUND: i64 = -32601;
    pub const INVALID_PARAMS: i64 = -32602;
    pub const HEADER_MISMATCH: i64 = -32020;
    pub const UNSUPPORTED_VERSION: i64 = -32022;
}

/// Where a tool call goes: the REST API (stdio) or the executor in process (HTTP).
pub trait Ruf: Sync {
    #[allow(clippy::too_many_arguments)]
    fn rufen<'a>(
        &'a self,
        kind: Kind,
        name: &'a str,
        payload: Value,
        begruendung: Option<String>,
        idempotency_key: Option<String>,
        origin: Option<Value>,
        dry_run: bool,
    ) -> BoxFuture<'a, Result<Value, Problem>>;
    /// Whether the credential may be a person's session (never on the MCP endpoint, which takes
    /// only program credentials): a Freigabe a standing approval gives is a program's only.
    fn may_be_person(&self) -> bool {
        false
    }
    /// Whether `name` is an entry the installation hides from this caller (`HiddenEntries`): it
    /// answers as an unknown tool, before any argument is checked.
    fn hides<'a>(&'a self, kind: Kind, name: &'a str) -> BoxFuture<'a, bool> {
        let _ = (kind, name);
        Box::pin(async { false })
    }
}

impl Ruf for Client {
    #[allow(clippy::too_many_arguments)]
    fn rufen<'a>(
        &'a self,
        kind: Kind,
        name: &'a str,
        payload: Value,
        begruendung: Option<String>,
        idempotency_key: Option<String>,
        origin: Option<Value>,
        dry_run: bool,
    ) -> BoxFuture<'a, Result<Value, Problem>> {
        Box::pin(self.call_mit_origin(kind, name, payload, begruendung, idempotency_key, origin, dry_run))
    }
    fn may_be_person(&self) -> bool {
        !self.token.as_deref().is_some_and(|t| t.starts_with("dk."))
    }
    fn hides<'a>(&'a self, kind: Kind, name: &'a str) -> BoxFuture<'a, bool> {
        Box::pin(self.hidden(kind, name))
    }
}

/// MCP clients accept `[A-Za-z0-9_-]`; a dot becomes an underscore.
pub fn tool_name(command: &str) -> String {
    command.replace('.', "_")
}

/// Commands no program executes, whatever the Freigaberichtlinie says: the human-only ones (the
/// Freigabe of a Meldung) and the critical ones that need a person's second factor.
/// A Freigabe a standing approval of the Mandant can give is offered: the policy decides per key.
fn nur_mensch(e: &decuma_commands::Entry) -> bool {
    // A decision of the Inhaber (RunBy::Decision) and the standing approval reach a key she let act.
    !e.standing_approval && e.run_by != decuma_commands::RunBy::Decision && (e.human_inhaber_only || e.zweiter_faktor)
}

/// What a program reaches over MCP: the Commands and queries of its Mandant, the installation's
/// reference queries (Kategorien, Steuerschlüssel, Event types; public over REST too) and the
/// Account queries opened to a key.
fn reachable(e: &decuma_commands::Entry) -> bool {
    e.scope == Scope::Mandant
        || (e.scope == Scope::Installation && e.kind == Kind::Query)
        || KONTO_MIT_SCHLUESSEL.contains(&e.name)
}

/// A tool for a program: reachable, and neither human-only, a person's own administration
/// (`FUER_TEAM`, whose handlers refuse programs) nor run by a person or the installation only
/// (`RUN_BY`); a decision on the facts of the books (`RunBy::Decision`) is offered, its handler asks
/// whether the key decides for the person. What a program with every Freigabeklasse sees.
pub fn offered(e: &decuma_commands::Entry) -> bool {
    reachable(e)
        && !nur_mensch(e)
        && !e.fuer_team
        && matches!(
            e.run_by,
            decuma_commands::RunBy::Anyone | decuma_commands::RunBy::Decision
        )
}

/// How the pattern of a decimal amount begins (rust_decimal in schemars).
const DECIMAL: &str = r"^-?\d+(\.\d+)?";

/// A payload schema as a tool carries it: without what a client does not read (`$schema`, the
/// type's `title`, `"default": null` of every optional field, the width of an integer, line breaks of
/// a description, the description of an optional field's type where the field has its own, the type
/// beside a constant, a default of false or [], the pattern of a decimal).
fn compact(mut v: Value) -> Value {
    fn walk(v: &mut Value) {
        match v {
            Value::Object(o) => {
                if o.get("default").is_some_and(Value::is_null) {
                    o.remove("default");
                }
                if o.get("format")
                    .and_then(Value::as_str)
                    .is_some_and(|f| f.contains("int"))
                {
                    o.remove("format");
                }
                if let Some(Value::String(d)) = o.get_mut("description") {
                    *d = d.replace('\n', " ");
                    if let Some(Value::Array(a)) = o.get_mut("anyOf") {
                        for x in a.iter_mut().filter_map(Value::as_object_mut) {
                            x.remove("description");
                        }
                    }
                }
                o.values_mut().for_each(walk);
                // What JSON Schema already says otherwise: the default of an absent switch or list,
                // the type of a constant, and the pattern of a decimal (INSTRUCTIONS).
                if o.get("default").is_some_and(|d| *d == json!(false) || *d == json!([])) {
                    o.remove("default");
                }
                if (o.contains_key("const") || o.contains_key("enum")) && o.get("type").is_some_and(Value::is_string) {
                    o.remove("type");
                }
                if o.get("pattern")
                    .and_then(Value::as_str)
                    .is_some_and(|p| p.starts_with(DECIMAL))
                {
                    o.remove("pattern");
                }
                or_null(o);
            }
            Value::Array(a) => a.iter_mut().for_each(walk),
            _ => {}
        }
    }
    /// `anyOf: [X, null]` of an optional field, written as X that may be null.
    fn or_null(o: &mut serde_json::Map<String, Value>) {
        let null = json!({ "type": "null" });
        let Some([Value::Object(x), n]) = o.get("anyOf").and_then(Value::as_array).map(Vec::as_slice) else {
            return;
        };
        if *n != null || x.contains_key("const") || x.contains_key("enum") {
            return;
        }
        let mut x = x.clone();
        if let Some(Value::Array(a)) = x.get_mut("oneOf") {
            a.push(null);
        } else if let Some(Value::String(t)) = x.get("type") {
            x.insert("type".into(), json!([t, "null"]));
        } else {
            return;
        }
        o.remove("anyOf");
        for (k, v) in x {
            o.entry(k).or_insert(v);
        }
    }
    if let Some(o) = v.as_object_mut() {
        o.remove("$schema");
        o.remove("title");
    }
    walk(&mut v);
    v
}

/// A list query's payload names its own columns: what `filter` keeps (no other key), what
/// `sorting` and `text` take, and the date `von` and `bis` compare.
fn columns(payload: &mut Value, c: &decuma_commands::liste::Spalten) {
    let p = &mut payload["properties"];
    if !p.is_object() {
        return;
    }
    let keys: serde_json::Map<String, Value> = c
        .kategorien
        .iter()
        .map(|k| (k.to_string(), json!({ "type": "array", "items": { "type": "string" } })))
        .collect();
    p["filter"] = json!({ "type": "object", "description": "Per column, the values to keep.", "properties": keys, "additionalProperties": false });
    if !c.sortierbar.is_empty() {
        p["sorting"]["description"] = json!(format!(
            "One of {}; a leading - sorts descending.",
            c.sortierbar.join(", ")
        ));
    }
    if !c.text.is_empty() {
        p["text"]["description"] = json!(format!("Rows whose {} contain this, ignoring case.", c.text.join(", ")));
    }
    if let Some(d) = c.datum {
        p["von"]["description"] = json!(format!("{d} from this day on (inclusive)."));
        p["bis"]["description"] = json!(format!("{d} up to this day (inclusive)."));
    }
}

/// Payloads that other tools nest are named there, not repeated: a client loads a tool whole when
/// it finds it, and the capture of a Beleg is the largest shape, nested in several tools.
const NAMED: &[&str] = &["buchung.record"];

/// Replaces each subschema of `v` that is one of `shapes` (ignoring its description) by its name;
/// the tool `own` keeps its own payload.
fn name_shapes(v: &mut Value, shapes: &[(&str, Value)], own: &str) {
    // Equal but for the description and the type (an optional field's is ["object", "null"]),
    // without copying either.
    let eigen = |k: &String| k == "description" || k == "type";
    let same = |v: &Value, s: &Value| {
        let (Some(a), Some(b)) = (v.as_object(), s.as_object()) else {
            return false;
        };
        let n = |o: &serde_json::Map<String, Value>| o.keys().filter(|k| !eigen(k)).count();
        n(a) == n(b) && b.iter().all(|(k, x)| eigen(k) || a.get(k) == Some(x))
    };
    if let Some((tool, _)) = shapes.iter().find(|(n, s)| *n != own && same(v, s)) {
        let d = v["description"].as_str().map(|d| format!("{d} ")).unwrap_or_default();
        *v = json!({ "type": v["type"].clone(), "description": format!("{d}The payload of the tool {} (its input schema), not repeated here.", tool_name(tool)) });
        return;
    }
    match v {
        Value::Object(o) => o.values_mut().for_each(|x| name_shapes(x, shapes, own)),
        Value::Array(a) => a.iter_mut().for_each(|x| name_shapes(x, shapes, own)),
        _ => {}
    }
}

/// The tools for the Commands and queries a program reaches, restricted to `visible` when given.
/// What every Command tool shares (rationale, dry_run, origin, idempotency_key) is explained once, in the server's
/// instructions ([`INSTRUCTIONS`]); each tool names it only.
pub fn tools(registry: &Registry, visible: Option<&[String]>) -> Vec<Value> {
    // A shape is named only by a tool the caller has.
    let sees = |n: &str| visible.is_none_or(|v| v.iter().any(|x| x == n));
    let shapes: Vec<(&str, Value)> = NAMED
        .iter()
        .filter(|n| sees(n))
        .filter_map(|n| Some((*n, compact(inline_schema(registry.get(n)?.payload_schema)))))
        .collect();
    registry
        .iter()
        .filter(|e| offered(e))
        .filter(|e| sees(e.name))
        .map(|e| {
            let mut payload = compact(inline_schema(e.payload_schema));
            if let Some(c) = e.columns {
                columns(&mut payload, c);
            }
            name_shapes(&mut payload, &shapes, e.name);
            let mut properties = json!({ "payload": payload });
            let mut required = json!(["payload"]);
            if e.kind == Kind::Command {
                properties["rationale"] = json!({ "type": "string", "minLength": 1, "description": "Why; stored in the Command-Log." });
                required = json!(["payload", "rationale"]);
                properties["origin"] = json!({ "type": "object", "description": "Optional: the automation or integration behind the call.",
                    "properties": { "kind": { "type": "string" }, "id": { "type": "string" }, "display_name": { "type": "string" } },
                    "required": ["kind", "id", "display_name"] });
                properties["dry_run"] = json!({ "type": "boolean", "description": "Check only; nothing is kept." });
                if e.idempotent {
                    properties["idempotency_key"] = json!({ "type": "string" });
                }
            }
            json!({
                "name": tool_name(e.name),
                "title": e.name,
                "description": e.description,
                "inputSchema": { "type": "object", "properties": properties, "required": required },
                "annotations": { "readOnlyHint": e.kind == Kind::Query },
                "_meta": { "approval_class": e.freigabeklasse, "human_only": e.human_inhaber_only },
            })
        })
        .collect()
}

async fn visible(ruf: &(impl Ruf + ?Sized)) -> Result<Vec<String>, String> {
    match ruf
        .rufen(Kind::Query, "access.commands", json!({}), None, None, None, false)
        .await
    {
        Ok(v) => Ok(serde_json::from_value(v).map_err(|e| e.to_string())?),
        Err(p) => Err(format!("{}: {}", p.code, p.detail)),
    }
}

const INSTRUCTIONS: &str = "Decuma's Commands and queries (tool names are the Command names with _ for the dot). Start with question.groups: every open decision and who decides it (decided_by). Work on your own; ask the person only for what is decided_by personal or what no document settles, and never to confirm what the person already said. An own outgoing invoice (Ausgangsrechnung) delivered as a file is captured like any Beleg with buchung.record (issuer: the Mandant), then matched to its bank receipt with bank_transaction.assign. Every Command needs a rationale, stored in the history (Command-Log). dry_run: true runs the checks and the handler in a transaction that is always rolled back; nothing is kept, logged or sent; the answer says result (ausfuehrbar, braucht_menschen, abgelehnt), the refusal, and output: what executing would return, with its warnings. origin (optional) names an automation or integration behind the call: kind (a-z, 0-9, _; up to 40), id (up to 200) and display_name (up to 120), shown in the history. idempotency_key (optional, 1 to 255 visible ASCII characters) makes a Command safe to retry: derive it from the work (a Beleg hash, a bank transaction id), not from the attempt; the same key with the same payload returns the first result with the warning dublette and runs nothing again, the same key with another payload is refused with idempotency_conflict. A Command that needs a human returns code needs_human and is not executed; tell the person where to confirm it (next_step). An amount is a decimal with a point, as a string (\"1234.50\"). Warnings come in warnings, each with the next_command it names. Ids come from the list and search rows (search finds Belege, invoices, contacts, Buchungen, Bankumsätze and pages by a few words); an open question (Rückfrage) is answered with the Command its row names.";

/// [`INSTRUCTIONS`]; with areas chosen, also that the list is a part and what that means for a next step.
fn instructions(areas: &[Area]) -> String {
    if areas.is_empty() {
        return INSTRUCTIONS.into();
    }
    let mut names: Vec<&str> = Vec::new();
    for a in areas.iter().chain([&Area::Core]) {
        if !names.contains(&a.name()) {
            names.push(a.name());
        }
    }
    format!(
        "{INSTRUCTIONS} This connection lists only the tools of {}: a tool named by a next step or row but not listed is called by its name, or the person adds its area to the address; access.commands names all you can use.",
        names.join(", ")
    )
}

fn server_info() -> Value {
    json!({ "name": "decuma", "version": env!("CARGO_PKG_VERSION") })
}

/// The protocol version a request names in `_meta` (revision 2026-07-28 and later); None for a
/// request of a handshake revision.
pub fn version(msg: &Value) -> Option<&str> {
    msg["params"]["_meta"][VERSION_META].as_str()
}

/// Answers one JSON-RPC message; None for notifications.
pub async fn handle(registry: &Registry, ruf: &(impl Ruf + ?Sized), msg: &Value) -> Option<Value> {
    handle_in(registry, ruf, msg, &[]).await
}

/// As [`handle`]; `tools/list` keeps the tools of `areas` and of core (none chosen: all). The filter
/// comes after the caller's own list, so it only leaves tools out, and `tools/call` knows nothing
/// of it: what may be called is the Freigaberichtlinie's alone.
pub async fn handle_in(registry: &Registry, ruf: &(impl Ruf + ?Sized), msg: &Value, areas: &[Area]) -> Option<Value> {
    let id = msg.get("id")?.clone();
    let params = &msg["params"];
    let modern = version(msg);
    let result = match modern {
        Some(v) if v != MODERN && !LEGACY.contains(&v) => Err((
            fehler::UNSUPPORTED_VERSION,
            "Unsupported protocol version".to_string(),
            json!({ "supported": supported(), "requested": v }),
        )),
        Some(MODERN) if !params["_meta"]["io.modelcontextprotocol/clientCapabilities"].is_object() => Err((
            fehler::INVALID_PARAMS,
            "_meta lacks io.modelcontextprotocol/clientCapabilities".to_string(),
            Value::Null,
        )),
        _ => {
            let method = msg["method"].as_str().unwrap_or_default();
            antworten(registry, ruf, method, params, areas).await
        }
    };
    Some(match result {
        Ok(mut r) => {
            if modern == Some(MODERN) {
                r["resultType"] = json!("complete");
                r["_meta"]["io.modelcontextprotocol/serverInfo"] = server_info();
            }
            json!({ "jsonrpc": "2.0", "id": id, "result": r })
        }
        Err((code, message, data)) => {
            let mut error = json!({ "code": code, "message": message });
            if !data.is_null() {
                error["data"] = data;
            }
            json!({ "jsonrpc": "2.0", "id": id, "error": error })
        }
    })
}

fn supported() -> Vec<&'static str> {
    std::iter::once(MODERN).chain(LEGACY.iter().copied()).collect()
}

async fn antworten(
    registry: &Registry,
    ruf: &(impl Ruf + ?Sized),
    method: &str,
    params: &Value,
    areas: &[Area],
) -> Result<Value, (i64, String, Value)> {
    match method {
        "initialize" => {
            let asked = params["protocolVersion"].as_str().unwrap_or_default();
            Ok(json!({
                "protocolVersion": LEGACY.iter().find(|v| **v == asked).unwrap_or(&LEGACY[0]),
                "capabilities": { "tools": { "listChanged": false } },
                "serverInfo": server_info(),
                "instructions": instructions(areas)
            }))
        }
        "server/discover" => Ok(json!({
            "supportedVersions": supported(),
            "capabilities": { "tools": {} },
            "instructions": instructions(areas)
        })),
        "ping" => Ok(json!({})),
        "tools/list" => visible(ruf)
            .await
            .map(|mut v| {
                v.retain(|n| areas.is_empty() || matches!(Area::of(n), a if a == Area::Core || areas.contains(&a)));
                json!({ "tools": tools(registry, Some(&v)) })
            })
            .map_err(|e| (fehler::INVALID_REQUEST, e, Value::Null)),
        "tools/call" => Ok(call(registry, ruf, params).await),
        other => Err((
            fehler::METHOD_NOT_FOUND,
            format!("method not found: {other}"),
            Value::Null,
        )),
    }
}

async fn call(registry: &Registry, ruf: &(impl Ruf + ?Sized), params: &Value) -> Value {
    let name = params["name"].as_str().unwrap_or_default();
    let entry = registry
        .iter()
        // The Command's own name (with a dot) is accepted too.
        .find(|e| tool_name(e.name) == tool_name(name) && reachable(e));
    let entry = match entry {
        Some(e) if !ruf.hides(e.kind, e.name).await => e,
        _ => return tool_error(json!({ "code": "unknown_command", "detail": format!("unknown tool {name}") })),
    };
    // Through MCP a person never gives a Freigabe (ADR 0046), also not one a standing approval opens.
    if nur_mensch(entry) || (entry.standing_approval && ruf.may_be_person()) {
        let why = entry
            .person_only_reason
            .map(|(en, _)| format!(": {en}"))
            .unwrap_or_default();
        return tool_error(json!({
            "code": "needs_human",
            "detail": format!("{} is executed by a person only, never through MCP{why}", entry.name),
            "next_step": "Ask the person to do this in the Decuma app."
        }));
    }
    let args = &params["arguments"];
    if let Some(fremd) = args.as_object().and_then(|a| {
        a.keys()
            .find(|k| !["payload", "rationale", "origin", "dry_run", "idempotency_key"].contains(&k.as_str()))
    }) {
        return tool_error(json!({
            "code": "validation",
            "detail": format!("unknown argument {fremd} of {}: the arguments are payload, rationale, origin, dry_run and idempotency_key", entry.name),
            "next_step": format!("Put the fields of {} under payload, as the tool's input schema shows.", entry.name)
        }));
    }
    let payload = args.get("payload").cloned().unwrap_or(json!({}));
    let begruendung = args["rationale"]
        .as_str()
        .map(str::trim)
        .filter(|b| !b.is_empty())
        .map(String::from);
    // An agent's write always says why (GoBD evidence in the Verlauf).
    if entry.kind == Kind::Command && begruendung.is_none() {
        return tool_error(json!({
            "code": "validation",
            "detail": format!("{} needs a rationale", entry.name),
            "next_step": "Say why in rationale; it is stored in the history."
        }));
    }
    let origin = args.get("origin").filter(|o| !o.is_null()).cloned();
    let dry_run = entry.kind == Kind::Command && args["dry_run"].as_bool() == Some(true);
    // As the Idempotency-Key header over REST: checked and used by the executor; a query ignores it.
    let idempotency_key = match args.get("idempotency_key").filter(|k| !k.is_null()) {
        _ if entry.kind == Kind::Query => None,
        None => None,
        Some(Value::String(k)) => Some(k.clone()),
        Some(_) => {
            return tool_error(json!({
                "code": "validation",
                "detail": "idempotency_key must be a string",
                "next_step": "Send idempotency_key as a string of 1 to 255 visible ASCII characters, or leave it out."
            }));
        }
    };
    match ruf
        .rufen(
            entry.kind,
            entry.name,
            payload,
            begruendung,
            idempotency_key,
            origin,
            dry_run,
        )
        .await
    {
        Ok(v) => json!({
            "content": [{ "type": "text", "text": v.to_string() }],
            "structuredContent": { "result": v },
            "isError": false
        }),
        Err(p) => {
            // A payload refusal points REST and CLI callers to --help and OpenAPI; an MCP caller has
            // the tool's input schema (api-run M11).
            let mut next = p.body["next_step"].clone();
            if next
                .as_str()
                .is_some_and(|n| n.contains("OpenAPI") || n.contains("/v1/openapi.json"))
            {
                next = json!("Correct the payload as the detail says; the tool's inputSchema describes it.");
            }
            tool_error(
                json!({ "code": p.code, "detail": p.detail, "next_step": next, "next_command": p.body["next_command"], "retry_payload": p.body["retry_payload"] }),
            )
        }
    }
}

/// A refusal of a tool call; a member without a value (no next Command, nothing to retry) is left out.
fn tool_error(mut problem: Value) -> Value {
    if let Some(o) = problem.as_object_mut() {
        o.retain(|_, v| !v.is_null());
    }
    json!({ "content": [{ "type": "text", "text": problem.to_string() }], "structuredContent": problem, "isError": true })
}

/// Serves until the input ends.
pub async fn serve(
    registry: &Registry,
    ruf: &(impl Ruf + ?Sized),
    input: impl AsyncBufRead + Unpin,
    mut output: impl AsyncWrite + Unpin,
) -> std::io::Result<()> {
    let mut lines = input.lines();
    while let Some(line) = lines.next_line().await? {
        if line.trim().is_empty() {
            continue;
        }
        let reply = match serde_json::from_str::<Value>(&line) {
            Ok(msg) => handle(registry, ruf, &msg).await,
            Err(e) => Some(
                json!({ "jsonrpc": "2.0", "id": null, "error": { "code": fehler::PARSE, "message": e.to_string() } }),
            ),
        };
        if let Some(r) = reply {
            output.write_all(format!("{r}\n").as_bytes()).await?;
            output.flush().await?;
        }
    }
    Ok(())
}
