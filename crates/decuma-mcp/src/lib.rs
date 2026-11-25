//! `decuma mcp`: an MCP server on standard input and output (newline-delimited JSON-RPC 2.0).
//! Its tools are the Commands and queries of the registry, nothing else, filtered by what the
//! caller's API-Schlüssel may use; every call goes to the REST API of the instance.

use decuma_cli::{Client, inline_schema};
use decuma_commands::{KONTO_MIT_SCHLUESSEL, Kind, Registry, Scope};
use serde_json::{Value, json};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWrite, AsyncWriteExt};

/// MCP clients accept `[A-Za-z0-9_-]`; a dot becomes an underscore.
pub fn tool_name(command: &str) -> String {
    command.replace('.', "_")
}

/// The tools for the Commands and queries of the registry in Mandant scope, restricted to
/// `visible` when given.
pub fn tools(registry: &Registry, visible: Option<&[String]>) -> Vec<Value> {
    registry
        .iter()
        .filter(|e| e.scope == Scope::Mandant || KONTO_MIT_SCHLUESSEL.contains(&e.name))
        .filter(|e| visible.is_none_or(|v| v.iter().any(|n| n == e.name)))
        .map(|e| {
            let mut properties = json!({ "payload": inline_schema(e.payload_schema) });
            let mut required = json!(["payload"]);
            if e.kind == Kind::Command {
                properties["begruendung"] =
                    json!({ "type": "string", "minLength": 1, "description": "Why you issue this Command; stored in the Verlauf." });
                required = json!(["payload", "begruendung"]);
            }
            json!({
                "name": tool_name(e.name),
                "title": e.name,
                "description": e.description,
                "inputSchema": { "type": "object", "properties": properties, "required": required },
                "annotations": { "readOnlyHint": e.kind == Kind::Query },
                "_meta": { "freigabeklasse": e.freigabeklasse, "nur_mensch": e.human_inhaber_only },
            })
        })
        .collect()
}

async fn visible(client: &Client) -> Result<Vec<String>, String> {
    match client.call(Kind::Query, "zugang.befehle", json!({}), None, None).await {
        Ok(v) => Ok(serde_json::from_value(v).map_err(|e| e.to_string())?),
        Err(p) => Err(format!("{}: {}", p.code, p.detail)),
    }
}

/// Answers one JSON-RPC message; None for notifications.
pub async fn handle(registry: &Registry, client: &Client, msg: &Value) -> Option<Value> {
    let id = msg.get("id")?.clone();
    let params = &msg["params"];
    let result = match msg["method"].as_str().unwrap_or_default() {
        "initialize" => Ok(json!({
            "protocolVersion": params["protocolVersion"].as_str().unwrap_or("2025-06-18"),
            "capabilities": { "tools": { "listChanged": false } },
            "serverInfo": { "name": "decuma", "version": env!("CARGO_PKG_VERSION") },
            "instructions": "Decuma's Commands and queries. A Command that needs a human returns code needs_human and is not executed."
        })),
        "ping" => Ok(json!({})),
        "tools/list" => visible(client)
            .await
            .map(|v| json!({ "tools": tools(registry, Some(&v)) }))
            .map_err(|e| (-32000, e)),
        "tools/call" => Ok(call(registry, client, params).await),
        other => Err((-32601, format!("method not found: {other}"))),
    };
    Some(match result {
        Ok(r) => json!({ "jsonrpc": "2.0", "id": id, "result": r }),
        Err((code, e)) => json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": e } }),
    })
}

async fn call(registry: &Registry, client: &Client, params: &Value) -> Value {
    let name = params["name"].as_str().unwrap_or_default();
    let Some(entry) = registry
        .iter()
        .find(|e| tool_name(e.name) == name && (e.scope == Scope::Mandant || KONTO_MIT_SCHLUESSEL.contains(&e.name)))
    else {
        return tool_error(json!({ "code": "unknown_command", "detail": format!("unknown tool {name}") }));
    };
    let args = &params["arguments"];
    let payload = args.get("payload").cloned().unwrap_or(json!({}));
    let begruendung = args["begruendung"]
        .as_str()
        .map(str::trim)
        .filter(|b| !b.is_empty())
        .map(String::from);
    // An agent's write always says why (GoBD evidence in the Verlauf).
    if entry.kind == Kind::Command && begruendung.is_none() {
        return tool_error(json!({
            "code": "validation",
            "detail": format!("{} needs a begruendung", entry.name),
            "next_step": "Say in begruendung why you issue this Command; it is stored in the Verlauf."
        }));
    }
    match client.call(entry.kind, entry.name, payload, begruendung, None).await {
        Ok(v) => json!({
            "content": [{ "type": "text", "text": v.to_string() }],
            "structuredContent": { "result": v },
            "isError": false
        }),
        Err(p) => tool_error(
            json!({ "code": p.code, "detail": p.detail, "next_step": p.body["next_step"], "next_command": p.body["next_command"] }),
        ),
    }
}

fn tool_error(problem: Value) -> Value {
    json!({ "content": [{ "type": "text", "text": problem.to_string() }], "structuredContent": problem, "isError": true })
}

/// Serves until the input ends.
pub async fn serve(
    registry: &Registry,
    client: &Client,
    input: impl AsyncBufRead + Unpin,
    mut output: impl AsyncWrite + Unpin,
) -> std::io::Result<()> {
    let mut lines = input.lines();
    while let Some(line) = lines.next_line().await? {
        if line.trim().is_empty() {
            continue;
        }
        let reply = match serde_json::from_str::<Value>(&line) {
            Ok(msg) => handle(registry, client, &msg).await,
            Err(e) => {
                Some(json!({ "jsonrpc": "2.0", "id": null, "error": { "code": -32700, "message": e.to_string() } }))
            }
        };
        if let Some(r) = reply {
            output.write_all(format!("{r}\n").as_bytes()).await?;
            output.flush().await?;
        }
    }
    Ok(())
}
