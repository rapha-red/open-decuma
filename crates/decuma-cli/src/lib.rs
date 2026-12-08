//! The command line client, generated from the registry: one subcommand per Command and query,
//! arguments from the payload schema. It talks to the REST API only.
//!
//! Exit codes: 0 ok, 1 transport or internal error, 2 usage, then one per problem code
//! (see [`exit_code`]).

use std::io::IsTerminal;
use std::path::PathBuf;

use clap::{Arg, ArgMatches};
use decuma_commands::{Kind, Registry, Scope, Sprache};
use serde_json::{Map, Value, json};

/// Exit code per problem code; stable, documented in `--help`.
pub fn exit_code(code: &str) -> u8 {
    match code {
        "validation" => 3,
        "not_authenticated" => 4,
        "not_allowed" => 5,
        "needs_human" => 6,
        "unknown_command" => 7,
        "idempotency_conflict" => 8,
        "not_found" => 9,
        "conflict" => 10,
        "second_factor_required" => 11,
        "busy" => 12,
        _ => 1,
    }
}

const EXIT_CODES: &str = "Exit codes: 0 ok, 1 error, 2 usage, 3 validation, 4 not authenticated, 5 not allowed, \
6 needs a human, 7 unknown command, 8 idempotency conflict, 9 not found, 10 conflict, 11 second factor required, \
12 busy (try again).

A value @PATH reads that file (a base64 field gets the file encoded); a boolean takes --flag or --flag=false.";

/// Where credentials live when not in the environment: `<config dir>/decuma/`.
pub fn config_dir() -> Option<PathBuf> {
    dirs::config_dir().map(|d| d.join("decuma"))
}

/// A problem returned by the API, or a transport error as `internal`.
#[derive(Debug)]
pub struct Problem {
    pub code: String,
    pub detail: String,
    pub body: Value,
}

#[derive(Clone)]
pub struct Client {
    pub url: String,
    pub token: Option<String>,
    pub mandant: Option<String>,
    /// Sent as `Accept-Language`: the language of `detail`, `next_step` and warnings.
    pub sprache: Option<Sprache>,
    http: reqwest::Client,
}

fn transport(e: reqwest::Error) -> Problem {
    Problem {
        code: "internal".into(),
        detail: e.to_string(),
        body: Value::Null,
    }
}

/// The language of the command line: from `LANG` (`de_DE.UTF-8` is German).
pub fn sprache_aus_lang() -> Option<Sprache> {
    std::env::var("LANG").ok().as_deref().and_then(Sprache::from_tag)
}

impl Client {
    pub fn new(url: &str, token: Option<String>, mandant: Option<String>) -> Self {
        Self {
            url: url.trim_end_matches('/').to_string(),
            token,
            mandant,
            sprache: None,
            http: reqwest::Client::new(),
        }
    }

    /// The token from `DECUMA_API_KEY`, else the API-Schlüssel file, else the session of `login`.
    pub fn token_from_env_or_config() -> Option<String> {
        if let Ok(k) = std::env::var("DECUMA_API_KEY")
            && !k.is_empty()
        {
            return Some(k);
        }
        let dir = config_dir()?;
        ["api-key", "session"]
            .iter()
            .find_map(|f| std::fs::read_to_string(dir.join(f)).ok())
            .map(|s| s.trim().to_string())
    }

    fn send(&self, mut req: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        if let Some(t) = &self.token {
            req = req.bearer_auth(t);
        }
        if let Some(m) = &self.mandant {
            req = req.header("decuma-mandant", m);
        }
        if let Some(s) = self.sprache {
            req = req.header("accept-language", s.as_str());
        }
        req
    }

    /// `GET /v1/files/{ref}` (a file hash or a download reference, also as its path) into `ziel`.
    pub async fn herunterladen(&self, r: &str, ziel: &std::path::Path) -> Result<u64, Problem> {
        let r = r.trim_start_matches("/v1/files/");
        let resp = self
            .send(self.http.get(format!("{}/v1/files/{r}", self.url)))
            .send()
            .await
            .map_err(transport)?;
        if !resp.status().is_success() {
            let body: Value = resp.json().await.map_err(transport)?;
            return Err(Problem {
                code: body["code"].as_str().unwrap_or("internal").into(),
                detail: body["detail"].as_str().unwrap_or_default().into(),
                body,
            });
        }
        let bytes = resp.bytes().await.map_err(transport)?;
        std::fs::write(ziel, &bytes).map_err(|e| Problem {
            code: "internal".into(),
            detail: format!("{}: {e}", ziel.display()),
            body: Value::Null,
        })?;
        Ok(bytes.len() as u64)
    }

    pub async fn call(
        &self,
        kind: Kind,
        name: &str,
        payload: Value,
        begruendung: Option<String>,
        idempotency_key: Option<String>,
    ) -> Result<Value, Problem> {
        self.call_mit_origin(kind, name, payload, begruendung, idempotency_key, None, false)
            .await
    }

    /// [`Client::call`] with the caller's origin (`{kind, id, display_name}`, https://decuma.de/en/docs/developers/sdks) and, for
    /// a Command, as its dry run.
    #[allow(clippy::too_many_arguments)]
    pub async fn call_mit_origin(
        &self,
        kind: Kind,
        name: &str,
        payload: Value,
        begruendung: Option<String>,
        idempotency_key: Option<String>,
        origin: Option<Value>,
        dry_run: bool,
    ) -> Result<Value, Problem> {
        let path = if kind == Kind::Command { "commands" } else { "queries" };
        let mut body = json!({ "payload": payload, "rationale": begruendung });
        if let Some(o) = origin {
            body["origin"] = o;
        }
        if dry_run {
            body["dry_run"] = json!(true);
        }
        let mut req = self.send(self.http.post(format!("{}/v1/{path}/{name}", self.url)).json(&body));
        if let Some(k) = idempotency_key {
            req = req.header("idempotency-key", k);
        }
        let resp = req.send().await.map_err(transport)?;
        let ok = resp.status().is_success();
        let body: Value = resp.json().await.map_err(transport)?;
        if ok {
            Ok(body)
        } else {
            Err(Problem {
                code: body["code"].as_str().unwrap_or("internal").into(),
                detail: body["detail"].as_str().unwrap_or_default().into(),
                body,
            })
        }
    }

    /// Whether the instance hides the entry from this caller (`HiddenEntries`): REST answers a hidden
    /// name as unknown before it reads the body, and a body that is no envelope runs nothing.
    pub async fn hidden(&self, kind: Kind, name: &str) -> bool {
        let path = if kind == Kind::Command { "commands" } else { "queries" };
        let req = self.send(self.http.post(format!("{}/v1/{path}/{name}", self.url)).json(&"x"));
        match req.send().await {
            Ok(r) => r.json::<Value>().await.is_ok_and(|b| b["code"] == "unknown_command"),
            Err(_) => false,
        }
    }

    /// Names of the flags that are on, asked from the instance; empty when it is not reachable.
    pub async fn flags_on(&self) -> Vec<String> {
        match self
            .call(Kind::Query, "installation.flags", json!({}), None, None)
            .await
        {
            Ok(Value::Array(flags)) => flags
                .iter()
                .filter(|f| f["on"] == true)
                .filter_map(|f| f["name"].as_str().map(String::from))
                .collect(),
            _ => vec![],
        }
    }
}

/// The payload schema with every definition inlined, as CLI and MCP need it.
pub use decuma_commands::inline_schema;

const RESERVED: &[&str] = &[
    "payload",
    "payload-file",
    "rationale",
    "idempotency-key",
    "dry-run",
    "mandant",
    "output",
    "url",
    "help",
];

fn property_type(schema: &Value) -> &str {
    match &schema["type"] {
        Value::String(t) => t,
        Value::Array(ts) => ts
            .iter()
            .filter_map(Value::as_str)
            .find(|t| *t != "null")
            .unwrap_or("object"),
        _ => "object",
    }
}

fn required(schema: &Value) -> Vec<&str> {
    schema["required"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect()
}

/// The allowed values of a schema: its `enum`, `const`, or those of its `oneOf`/`anyOf` branches.
fn values(s: &Value) -> Vec<String> {
    let mut out: Vec<String> = s["enum"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(String::from)
        .collect();
    out.extend(s["const"].as_str().map(String::from));
    for k in ["oneOf", "anyOf"] {
        for b in s[k].as_array().into_iter().flatten() {
            out.extend(values(b));
        }
    }
    out
}

/// A compact shape of a schema for `--help`: values `a | b`, objects `{field, optional?: shape}`,
/// lists `[shape]`, otherwise the type.
fn shape(s: &Value, depth: usize) -> String {
    let v = values(s);
    if !v.is_empty() {
        return v.join(" | ");
    }
    let branches: Vec<&Value> = ["oneOf", "anyOf"]
        .iter()
        .flat_map(|k| s[*k].as_array().into_iter().flatten())
        .filter(|b| b["type"] != "null")
        .collect();
    if !branches.is_empty() {
        return branches.iter().map(|b| shape(b, depth)).collect::<Vec<_>>().join(" | ");
    }
    match property_type(s) {
        "array" => format!("[{}]", shape(&s["items"], depth)),
        "object" if depth < 4 && s["properties"].is_object() => {
            let req = required(s);
            let felder: Vec<String> = s["properties"]
                .as_object()
                .into_iter()
                .flatten()
                .map(|(k, p)| {
                    let name = if req.contains(&k.as_str()) {
                        k.clone()
                    } else {
                        format!("{k}?")
                    };
                    let inner = shape(p, depth + 1);
                    if ["string", "integer", "number", "boolean"].contains(&inner.as_str()) {
                        name
                    } else {
                        format!("{name}: {inner}")
                    }
                })
                .collect();
            format!("{{{}}}", felder.join(", "))
        }
        t => t.to_string(),
    }
}

fn base64_field(prop: &Value) -> bool {
    prop["contentEncoding"] == "base64"
}

/// One subcommand per Command and query of the registry.
pub fn subcommands(registry: &Registry) -> Vec<clap::Command> {
    registry
        .iter()
        .map(|e| {
            let schema = inline_schema(e.payload_schema);
            let required = required(&schema);
            let mut cmd = clap::Command::new(e.name)
                .about(e.description)
                .after_help(EXIT_CODES)
                .arg(
                    Arg::new("payload")
                        .long("payload")
                        .value_name("JSON")
                        .help("The whole payload as JSON"),
                )
                .arg(
                    Arg::new("payload-file")
                        .long("payload-file")
                        .value_name("PATH")
                        .help("Read the payload from a JSON file"),
                )
                .arg(
                    Arg::new("url")
                        .long("url")
                        .env("DECUMA_URL")
                        .hide_env_values(true)
                        .default_value("http://127.0.0.1:8080")
                        .help("Address of the instance"),
                )
                .arg(
                    Arg::new("output")
                        .long("output")
                        .value_parser(["json", "text"])
                        .help("json for scripts, text for people (default: text on a terminal)"),
                );
            // The list of `decuma --help` shows the first sentence; `decuma <name> --help` all of it.
            if let Some((kurz, _)) = e.description.split_once(". ") {
                cmd = cmd.about(format!("{kurz}.")).long_about(e.description);
            }
            if e.kind == Kind::Query {
                cmd = cmd.arg(
                    Arg::new("out")
                        .long("out")
                        .help("With --format csv, xlsx or pdf: write the exported file to this path"),
                );
            }
            if e.kind == Kind::Command {
                cmd = cmd.arg(
                    Arg::new("rationale")
                        .long("rationale")
                        .help("Why you issue this Command; stored in the history (Command-Log)"),
                );
                if e.scope != Scope::Installation && !e.public {
                    cmd = cmd.arg(
                        Arg::new("dry-run")
                            .long("dry-run")
                            .action(clap::ArgAction::SetTrue)
                            .help("Run the checks and the handler, then roll back: nothing is kept, logged or sent"),
                    );
                }
            }
            if e.idempotent {
                cmd = cmd.arg(
                    Arg::new("idempotency-key")
                        .long("idempotency-key")
                        .help("A repeated key runs the Command once"),
                );
            }
            if e.scope == Scope::Mandant {
                cmd = cmd.arg(
                    Arg::new("mandant")
                        .long("mandant")
                        .env("DECUMA_MANDANT")
                        .hide_env_values(true)
                        .help("The Mandant a session acts on (an API-Schlüssel is bound to its own)"),
                );
            }
            for (name, prop) in schema["properties"].as_object().into_iter().flatten() {
                let flag = name.replace('_', "-");
                if RESERVED.contains(&flag.as_str()) {
                    continue;
                }
                let mut help = prop["description"].as_str().unwrap_or_default().to_string();
                if required.contains(&name.as_str()) {
                    help = format!("(required) {help}");
                }
                let form = shape(prop, 0);
                if !values(prop).is_empty() {
                    help = format!("{help} [values: {}]", values(prop).join(", "));
                } else if form.starts_with(['{', '[']) || form.contains(" | ") {
                    help = format!("{help} [shape: {form}]");
                }
                if base64_field(prop) {
                    help = format!("{help} [file: @PATH]");
                }
                let arg = Arg::new(name.clone()).long(flag).help(help.trim().to_string());
                cmd = cmd.arg(if property_type(prop) == "boolean" {
                    arg.value_parser(clap::value_parser!(bool))
                        .num_args(0..=1)
                        .require_equals(true)
                        .default_missing_value("true")
                        .value_name("BOOL")
                } else {
                    arg.value_name(property_type(prop).to_uppercase())
                });
            }
            cmd
        })
        .collect()
}

/// Builds the payload: `--payload` or `--payload-file` first, then the field arguments over it.
pub fn payload(registry: &Registry, name: &str, m: &ArgMatches) -> Result<Value, String> {
    let entry = registry.get(name).ok_or("unknown command")?;
    let mut map = match (m.get_one::<String>("payload"), m.get_one::<String>("payload-file")) {
        (Some(json), _) => serde_json::from_str(json).map_err(|e| format!("--payload: {e}"))?,
        (None, Some(path)) => {
            let text = std::fs::read_to_string(path).map_err(|e| format!("--payload-file: {e}"))?;
            serde_json::from_str(&text).map_err(|e| format!("--payload-file: {e}"))?
        }
        (None, None) => Value::Object(Map::new()),
    };
    let schema = inline_schema(entry.payload_schema);
    let obj = map.as_object_mut().ok_or("the payload must be a JSON object")?;
    for (name, prop) in schema["properties"].as_object().into_iter().flatten() {
        if RESERVED.contains(&name.replace('_', "-").as_str()) {
            continue;
        }
        if property_type(prop) == "boolean" {
            if let Some(b) = m.get_one::<bool>(name) {
                obj.insert(name.clone(), Value::Bool(*b));
            }
        } else if let Some(v) = m.get_one::<String>(name) {
            let gelesen;
            let v = match v.strip_prefix('@') {
                Some(path) => {
                    let bytes =
                        std::fs::read(path).map_err(|e| format!("--{}: {path}: {e}", name.replace('_', "-")))?;
                    if base64_field(prop) {
                        use base64::Engine;
                        let b64 = base64::engine::general_purpose::STANDARD.encode(bytes);
                        obj.insert(name.clone(), Value::String(b64));
                        continue;
                    }
                    gelesen = String::from_utf8(bytes)
                        .map_err(|_| format!("--{}: {path} is not UTF-8 text", name.replace('_', "-")))?;
                    &gelesen
                }
                None => v,
            };
            let value = if property_type(prop) == "string" {
                Value::String(v.to_string())
            } else {
                serde_json::from_str(v).unwrap_or_else(|_| Value::String(v.to_string()))
            };
            obj.insert(name.clone(), value);
        }
    }
    Ok(map)
}

/// Runs a generated subcommand and returns the exit code.
pub async fn run(registry: &Registry, name: &str, m: &ArgMatches, token: Option<String>) -> u8 {
    let entry = registry.get(name).expect("subcommand comes from the registry");
    let json_out = match m.get_one::<String>("output").map(String::as_str) {
        Some("json") => true,
        Some(_) => false,
        None => !std::io::stdout().is_terminal(),
    };
    let payload = match payload(registry, name, m) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("{e}");
            return 2;
        }
    };
    let mandant = if entry.scope == Scope::Mandant {
        m.get_one::<String>("mandant").cloned()
    } else {
        None
    };
    let mut client = Client::new(m.get_one::<String>("url").unwrap(), token, mandant);
    client.sprache = sprache_aus_lang();
    let begruendung = m.try_get_one::<String>("rationale").ok().flatten().cloned();
    let key = m.try_get_one::<String>("idempotency-key").ok().flatten().cloned();
    let dry_run = m.try_get_one::<bool>("dry-run").ok().flatten() == Some(&true);
    match client
        .call_mit_origin(entry.kind, name, payload, begruendung, key, None, dry_run)
        .await
    {
        Ok(mut v) => {
            if let Some(pfad) = m.try_get_one::<String>("out").ok().flatten() {
                use base64::Engine;
                let Some(bytes) = v["file"]["content"]
                    .as_str()
                    .and_then(|b| base64::engine::general_purpose::STANDARD.decode(b).ok())
                else {
                    eprintln!("no file in the result: give --format csv, xlsx or pdf");
                    return 2;
                };
                if let Err(e) = std::fs::write(pfad, bytes) {
                    eprintln!("{pfad}: {e}");
                    return 1;
                }
                if let Some(o) = v.as_object_mut() {
                    o.remove("file");
                    o.remove("csv");
                }
            }
            if json_out {
                println!("{v}");
            } else {
                let warnungen = v.as_object_mut().and_then(|m| m.remove("warnings"));
                println!("{}", text(&v, 0));
                for w in warnungen.as_ref().and_then(Value::as_array).into_iter().flatten() {
                    eprintln!("warnung: {}", w["text"].as_str().unwrap_or_default());
                }
            }
            0
        }
        Err(p) => {
            if json_out {
                println!(
                    "{}",
                    if p.body.is_null() {
                        json!({ "code": p.code, "detail": p.detail })
                    } else {
                        p.body
                    }
                );
            } else {
                eprintln!("{}: {}", p.code.replace('_', " "), p.detail);
                if let Some(next) = p.body["next_step"].as_str() {
                    eprintln!("next: {next}");
                }
            }
            exit_code(&p.code)
        }
    }
}

/// Readable output: one `key: value` per line, nested values indented.
pub fn text(v: &Value, indent: usize) -> String {
    let pad = "  ".repeat(indent);
    match v {
        Value::Object(map) if map.is_empty() => format!("{pad}(empty)"),
        Value::Object(map) => map
            .iter()
            .map(|(k, x)| match x {
                Value::Object(_) | Value::Array(_) => format!("{pad}{k}:\n{}", text(x, indent + 1)),
                _ => format!("{pad}{k}: {}", scalar(x)),
            })
            .collect::<Vec<_>>()
            .join("\n"),
        Value::Array(xs) if xs.is_empty() => format!("{pad}(none)"),
        Value::Array(xs) => xs
            .iter()
            .map(|x| match x {
                Value::Object(_) | Value::Array(_) => format!("{pad}-\n{}", text(x, indent + 1)),
                _ => format!("{pad}- {}", scalar(x)),
            })
            .collect::<Vec<_>>()
            .join("\n"),
        _ => format!("{pad}{}", scalar(v)),
    }
}

fn scalar(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => "-".into(),
        other => other.to_string(),
    }
}

/// `decuma login`: signs in and keeps the session token in the configuration directory (mode 0600).
pub async fn login(url: &str, email: &str, password: &str, code: Option<String>) -> Result<String, Problem> {
    let client = Client::new(url, None, None);
    let out = client
        .call(
            Kind::Command,
            "session.sign_in",
            json!({ "email": email, "password": password, "code": code }),
            None,
            None,
        )
        .await?;
    let token = out["token"].as_str().unwrap_or_default().to_string();
    let dir = config_dir().unwrap_or_else(|| PathBuf::from("~/.config/decuma"));
    // In the container the user has no home directory to keep a session in.
    let local = |e: std::io::Error| Problem {
        code: "internal".into(),
        detail: format!("the session cannot be kept in {}: {e}", dir.display()),
        body: json!({ "next_step": "Use an API-Schlüssel instead: set DECUMA_API_KEY (in the container: docker compose exec -e DECUMA_API_KEY decuma decuma ...), or run the decuma binary on the host with DECUMA_URL." }),
    };
    std::fs::create_dir_all(&dir).map_err(local)?;
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(dir.join("session"))
        .map_err(local)?;
    f.write_all(token.as_bytes()).map_err(local)?;
    Ok(out["account_id"].as_str().unwrap_or_default().to_string())
}

/// `decuma logout`: ends the session on the instance and removes the stored token.
pub async fn logout(url: &str) -> Result<(), Problem> {
    let path = config_dir().map(|d| d.join("session"));
    let token = path.as_ref().and_then(|p| std::fs::read_to_string(p).ok());
    let result = match token {
        Some(t) => Client::new(url, Some(t.trim().to_string()), None)
            .call(Kind::Command, "session.sign_out", json!({}), None, None)
            .await
            .map(|_| ()),
        None => Ok(()),
    };
    if let Some(p) = path {
        let _ = std::fs::remove_file(p);
    }
    result
}

/// The password from standard input (one line) or, on a terminal, from a hidden prompt.
pub fn read_password(from_stdin: bool) -> std::io::Result<String> {
    if from_stdin || !std::io::stdin().is_terminal() {
        let mut line = String::new();
        std::io::stdin().read_line(&mut line)?;
        Ok(line.trim_end_matches(['\n', '\r']).to_string())
    } else {
        rpassword::prompt_password("Passwort: ")
    }
}
