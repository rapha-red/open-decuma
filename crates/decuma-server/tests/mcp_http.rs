//! The remote MCP endpoint (ADR 0046): Streamable HTTP with an API-Schlüssel, and apps a person
//! connects over OAuth. Against a local instance. Needs DECUMA_DEV_POSTGRES_URL.

use std::sync::Arc;

use base64::Engine;
use decuma_commands::{Command, Ctx, Error, Freigabeklasse, Registry, entry};
use decuma_core::{Clock, SettableClock, Uuid};
use decuma_server::{App, Mcp};
use decuma_store::DevDatabase;
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::Digest;

const PASSWORT: &str = "Muster-Passwort-4711";

#[derive(Deserialize, schemars::JsonSchema)]
struct Leer {}

macro_rules! sample {
    ($t:ident, $name:literal, $klasse:expr, $inhaber:expr) => {
        struct $t;
        impl Command for $t {
            const NAME: &'static str = $name;
            const DESCRIPTION: &'static str = "Sample.";
            const FREIGABEKLASSE: Option<Freigabeklasse> = Some($klasse);
            const HUMAN_INHABER_ONLY: bool = $inhaber;
            type Payload = Leer;
            type Output = Value;
            async fn handle(_: Leer, _: &mut Ctx) -> Result<Value, Error> {
                Ok(json!({ "ok": true }))
            }
        }
    };
}

sample!(Buchen, "beispiel.buchen", Freigabeklasse::LedgerWrite, false);
sample!(Freigeben, "beispiel.freigeben", Freigabeklasse::Filing, true);

/// Administration (like master_data.set, bank_account.create; ADR 0052).
struct Verwalten;
impl Command for Verwalten {
    const NAME: &'static str = "beispiel.verwalten";
    const DESCRIPTION: &'static str = "Sample.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::Administration);
    type Payload = Leer;
    type Output = Value;
    async fn handle(_: Leer, _: &mut Ctx) -> Result<Value, Error> {
        Ok(json!({ "ok": true }))
    }
}

/// A Command whose statement the database refuses with `errcode`, with the database's own words.
macro_rules! datenbankfehler {
    ($t:ident, $name:literal, $errcode:literal) => {
        struct $t;
        impl Command for $t {
            const NAME: &'static str = $name;
            const DESCRIPTION: &'static str = "Sample.";
            const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
            type Payload = Leer;
            type Output = Value;
            async fn handle(_: Leer, ctx: &mut Ctx) -> Result<Value, Error> {
                sqlx::raw_sql(concat!(
                    "do $$ begin raise exception 'new row for relation \"buchung\" violates check constraint \"buchung_check\"' using errcode = '",
                    $errcode,
                    "'; end $$"
                ))
                .execute(&mut *ctx.tx)
                .await?;
                Ok(json!({ "ok": true }))
            }
        }
    };
}

datenbankfehler!(Pruefung, "beispiel.pruefung_verletzen", "23514");
datenbankfehler!(Sonstiger, "beispiel.datenbank_fehler", "XX000");

struct I {
    db: DevDatabase,
    url: String,
    mcp: String,
    app: App,
    clock: Arc<SettableClock>,
    http: reqwest::Client,
}

async fn start(mcp: Mcp) -> I {
    start_mit(mcp, |a| a).await
}

/// As [`start`], with the app changed by `f` before it serves.
async fn start_mit(mcp: Mcp, f: impl FnOnce(App) -> App) -> I {
    let db = DevDatabase::create(&std::env::var("DECUMA_DEV_POSTGRES_URL").unwrap())
        .await
        .unwrap();
    let pool = decuma_store::connect_with(db.app.clone()).await.unwrap();
    let clock = Arc::new(SettableClock::new("2026-03-02T09:00:00Z".parse().unwrap()));
    let mut e = decuma_server::entries();
    e.extend([
        entry::<Buchen>(),
        entry::<Freigeben>(),
        entry::<Verwalten>(),
        entry::<Pruefung>(),
        entry::<Sonstiger>(),
    ]);
    let registry = Registry::new(e, &decuma_server::declared_flags(), &[]);
    let ablage = decuma_belege::Ablage::new(&format!(
        "file:{}",
        std::env::temp_dir()
            .join(format!("decuma-mcp-{}", Uuid::new_v4().simple()))
            .display()
    ))
    .unwrap();
    let app = f(App::open(pool, clock.clone(), registry, ablage, true)
        .unwrap()
        .mit_mcp(mcp));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    app.listening_on(addr);
    let router = decuma_server::router(app.clone());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    I {
        db,
        url: format!("http://{addr}"),
        mcp: format!("http://{addr}/mcp"),
        app,
        clock,
        http: reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap(),
    }
}

fn form(pairs: &[(&str, &str)]) -> String {
    let mut u = reqwest::Url::parse("http://x/").unwrap();
    u.query_pairs_mut().extend_pairs(pairs);
    u.query().unwrap().to_string()
}

fn query_of(url: &str) -> std::collections::HashMap<String, String> {
    let u = reqwest::Url::parse(&url.replacen("/#/", "/", 1)).unwrap();
    u.query_pairs().into_owned().collect()
}

impl I {
    async fn cmd(&self, kind: &str, name: &str, token: &str, mandant: Option<&str>, payload: Value) -> (u16, Value) {
        let mut r = self
            .http
            .post(format!("{}/v1/{kind}/{name}", self.url))
            .bearer_auth(token)
            .json(&json!({ "payload": payload }));
        if let Some(m) = mandant {
            r = r.header("decuma-mandant", m);
        }
        let r = r.send().await.unwrap();
        (r.status().as_u16(), r.json().await.unwrap_or(Value::Null))
    }
    /// Registers, confirms, signs in; returns the session token.
    async fn account(&self, email: &str) -> String {
        let anon = |name: &str, p: Value| {
            self.http
                .post(format!("{}/v1/commands/{name}", self.url))
                .json(&json!({ "payload": p }))
                .send()
        };
        assert!(
            anon("account.register", json!({ "email": email, "password": PASSWORT }))
                .await
                .unwrap()
                .status()
                .is_success()
        );
        let post = self.app.exec.services.get::<decuma_ports::Sammler>().unwrap().liste();
        let link = post.iter().rev().find(|n| n.an == email).unwrap().link.clone().unwrap();
        let t = link.split("token=").nth(1).unwrap();
        assert!(
            anon("account.confirm_email", json!({ "token": t }))
                .await
                .unwrap()
                .status()
                .is_success()
        );
        let r: Value = anon("session.sign_in", json!({ "email": email, "password": PASSWORT }))
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        r["token"].as_str().unwrap().into()
    }
    async fn gmbh(&self, session: &str, name: &str) -> String {
        let (s, r) = self
            .cmd(
                "commands",
                "mandant.create",
                session,
                None,
                json!({ "display_name": name, "mandantenart": "juristische_person", "rechtsform": "gmbh" }),
            )
            .await;
        assert_eq!(s, 200, "{r}");
        r["mandant_id"].as_str().unwrap().into()
    }
    async fn zweiter_faktor(&self, session: &str) {
        decuma_server::zweiter_faktor_einschalten(&self.app, session, PASSWORT)
            .await
            .unwrap();
    }
    async fn key(&self, session: &str, mandant: &str, klassen: Value) -> (String, String) {
        let (s, r) = self
            .cmd(
                "commands",
                "api_key.create",
                session,
                Some(mandant),
                json!({ "name": "Skript", "approval_classes": klassen }),
            )
            .await;
        assert_eq!(s, 200, "{r}");
        (r["id"].as_str().unwrap().into(), r["token"].as_str().unwrap().into())
    }
    /// One POST to /mcp; `modern` sends revision 2026-07-28 with its headers.
    async fn rpc(
        &self,
        token: Option<&str>,
        method: &str,
        params: Value,
        modern: bool,
    ) -> (u16, Value, reqwest::header::HeaderMap) {
        let mut params = params;
        let mut r = self
            .http
            .post(&self.mcp)
            .header("accept", "application/json, text/event-stream");
        if modern {
            params["_meta"] = json!({ "io.modelcontextprotocol/protocolVersion": "2026-07-28", "io.modelcontextprotocol/clientCapabilities": {} });
            r = r
                .header("mcp-protocol-version", "2026-07-28")
                .header("mcp-method", method);
            if let Some(n) = params["name"].as_str() {
                r = r.header("mcp-name", n);
            }
        } else {
            r = r.header("mcp-protocol-version", "2025-06-18");
        }
        if let Some(t) = token {
            r = r.bearer_auth(t);
        }
        let r = r
            .json(&json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params }))
            .send()
            .await
            .unwrap();
        let (s, h) = (r.status().as_u16(), r.headers().clone());
        (s, r.json().await.unwrap_or(Value::Null), h)
    }
    async fn tool(&self, token: &str, name: &str, args: Value) -> Value {
        let (s, r, _) = self
            .rpc(
                Some(token),
                "tools/call",
                json!({ "name": name, "arguments": args }),
                true,
            )
            .await;
        assert_eq!(s, 200, "{r}");
        r["result"].clone()
    }
    async fn tools(&self, token: &str) -> Vec<String> {
        let (s, r, _) = self.rpc(Some(token), "tools/list", json!({}), true).await;
        assert_eq!(s, 200, "{r}");
        r["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap().to_string())
            .collect()
    }
}

/// A database error reaches no caller with its own words (relation, constraint, SQL): a neutral
/// refusal with a next step over REST (program and web app) and MCP; the detail is in the log.
#[tokio::test]
async fn database_errors_reach_no_caller_in_their_own_words() {
    let i = start(Mcp::An).await;
    let s = i.account("a@example.com").await;
    let m = i.gmbh(&s, "A GmbH").await;
    i.zweiter_faktor(&s).await;
    let (_, k) = i.key(&s, &m, json!(["ledger_write"])).await;
    let roh = |v: &Value| {
        let t = v.to_string().to_lowercase();
        ["relation", "constraint", "violates", "sql", "buchung_check", "raise"]
            .iter()
            .any(|w| t.contains(w))
    };
    for (name, code) in [
        ("beispiel.pruefung_verletzen", "validation"),
        ("beispiel.datenbank_fehler", "internal"),
    ] {
        let (_, rest) = i.cmd("commands", name, &k, Some(&m), json!({})).await;
        let web: Value = i
            .http
            .post(format!("{}/v1/commands/{name}", i.url))
            .bearer_auth(&s)
            .header("decuma-mandant", &m)
            .header("x-decuma-client", "web")
            .json(&json!({ "payload": {} }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let mcp = i
            .tool(
                &k,
                &name.replace('.', "_"),
                json!({ "payload": {}, "rationale": "Test" }),
            )
            .await;
        for v in [&rest, &web, &mcp] {
            assert!(!roh(v), "{name}: {v}");
        }
        assert_eq!(
            (rest["code"].as_str(), mcp["structuredContent"]["code"].as_str()),
            (Some(code), Some(code))
        );
        assert!(!rest["next_step"].as_str().unwrap().is_empty());
    }
    i.db.drop().await.unwrap();
}

/// `/mcp?areas=` only leaves tools out of the list: core stays, nothing the key does not have comes
/// in, and a call outside the set is decided by the policy as before. An unknown name is refused
/// with the valid ones.
#[tokio::test]
async fn areas_filter_the_tool_list_and_no_right() {
    let mut i = start(Mcp::An).await;
    let s = i.account("a@example.com").await;
    let m = i.gmbh(&s, "A GmbH").await;
    i.zweiter_faktor(&s).await;
    let (_, k) = i.key(&s, &m, json!([])).await;
    let (_, writer) = i.key(&s, &m, json!(["ledger_write"])).await;
    let all = i.tools(&k).await;
    let query = |p: Value| i.cmd("queries", "access.commands", &k, Some(&m), p);
    let names = |v: Value| -> Vec<String> {
        let v = v.as_array().unwrap().iter();
        v.map(|n| n.as_str().unwrap().replace('.', "_")).collect()
    };
    let in_set = names(query(json!({ "areas": ["core", "bank", "administration"] })).await.1);
    let (st, r) = query(json!({ "areas": ["banks"] })).await;
    assert!(st == 422 && r["next_step"].as_str().unwrap().contains("`bank`"), "{r}");
    let base = i.url.clone();
    let at = |q: &str| format!("{base}/mcp{q}");

    i.mcp = at("?areas=bank,administration");
    // The client is told that the list is a part.
    let hello =
        json!({ "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "t", "version": "1" } });
    let (_, r, _) = i.rpc(Some(&k), "initialize", hello.clone(), false).await;
    let text = r["result"]["instructions"].as_str().unwrap();
    assert!(text.contains("only the tools of bank, administration, core:"), "{text}");
    let tools = i.tools(&k).await;
    let expected: Vec<String> = all.iter().filter(|t| in_set.contains(t)).cloned().collect();
    assert_eq!(tools, expected);
    let has = |n: &str| tools.contains(&n.to_string());
    assert!(has("bank_transaction_list") && has("search") && has("rule_list") && !has("journal_list"));
    // The set names the areas of rules and writes, this key has none of them.
    assert!(!has("bank_account_create") && !has("api_key_create"), "{tools:?}");
    // Outside the set: the call is the policy's, for the key that has the right and for the one without.
    let r = i.tool(&k, "journal_list", json!({ "payload": {} })).await;
    assert_eq!(r["isError"], false, "{r}");
    let select = json!({ "payload": { "kontenrahmen": "skr04" }, "rationale": "Test" });
    let outside = i.tool(&k, "kontenrahmen_select", select.clone()).await;
    let reached = i.tool(&writer, "kontenrahmen_select", select.clone()).await;
    // The reader is stopped by the policy, the writer by the handler (no Kontenrahmen is loaded here).
    let code = |r: &Value| r["structuredContent"]["code"].as_str().unwrap().to_string();
    assert_ne!(code(&outside), "validation", "{outside}");
    assert_eq!(code(&reached), "validation", "{reached}");
    for q in ["?areas=books&areas=", ""] {
        i.mcp = at(q);
        assert_eq!(i.tool(&k, "kontenrahmen_select", select.clone()).await, outside);
        assert_eq!(i.tool(&writer, "kontenrahmen_select", select.clone()).await, reached);
    }
    // No member without a value in a refusal.
    assert!(
        !outside["structuredContent"]
            .as_object()
            .unwrap()
            .values()
            .any(Value::is_null),
        "{outside}"
    );
    i.mcp = at("?areas=");
    let (_, r, _) = i.rpc(Some(&k), "initialize", hello, false).await;
    assert!(
        !r["result"]["instructions"].as_str().unwrap().contains("lists only"),
        "{r}"
    );
    assert_eq!(i.tools(&k).await, all);

    i.mcp = at("?areas=books,nope");
    for modern in [true, false] {
        let (s, r, _) = i.rpc(Some(&k), "tools/list", json!({}), modern).await;
        let text = r["error"]["message"].as_str().unwrap();
        assert!(
            s == 400 && text.contains("nope") && text.contains("core, belege, bank"),
            "{r}"
        );
    }
    // Without a credential the answer is the challenge, whatever the query says.
    assert_eq!(i.rpc(None, "tools/list", json!({}), true).await.0, 401);
    i.db.drop().await.unwrap();
}

/// Hides `beispiel.buchen`; admits the one key set in it.
#[derive(Default)]
struct NurEiner(std::sync::Mutex<Option<Uuid>>);
impl decuma_commands::Hidden for NurEiner {
    fn hides(&self, name: &str) -> bool {
        name == "beispiel.buchen"
    }
    fn admits<'a>(
        &'a self,
        _: &'a sqlx::PgPool,
        actor: &'a decuma_commands::Actor,
    ) -> decuma_commands::BoxFuture<'a, bool> {
        let ja = matches!(actor, decuma_commands::Actor::ApiSchluessel { id } if Some(*id) == *self.0.lock().unwrap());
        Box::pin(async move { ja })
    }
}

/// Existence-leak guard: to a key the hook does not admit, a hidden tool answers exactly as an
/// unknown one, with and without arguments (before any argument check), and is not listed.
#[tokio::test]
async fn a_hidden_tool_answers_like_an_unknown_one_to_whom_the_hook_does_not_admit() {
    let nur = Arc::new(NurEiner::default());
    let hook = nur.clone();
    let i = start_mit(Mcp::An, move |mut a| {
        let s = (*a.exec.services).clone().with(decuma_commands::HiddenEntries(hook));
        a.exec.services = Arc::new(s);
        a
    })
    .await;
    let s = i.account("a@example.com").await;
    let m = i.gmbh(&s, "A GmbH").await;
    i.zweiter_faktor(&s).await;
    let (_, fremd) = i.key(&s, &m, json!(["ledger_write"])).await;
    let (id, eigen) = i.key(&s, &m, json!(["ledger_write"])).await;
    *nur.0.lock().unwrap() = Some(id.parse().unwrap());
    for args in [
        json!({}),
        json!({ "x": 1 }),
        json!({ "payload": {}, "rationale": "Test" }),
    ] {
        let antwort = async |name: &str| i.tool(&fremd, name, args.clone()).await.to_string().replace(name, "X");
        let unbekannt = antwort("beispiel_nichtda").await;
        assert!(unbekannt.contains("unknown_command"), "{unbekannt}");
        assert_eq!(antwort("beispiel_buchen").await, unbekannt);
    }
    assert!(!i.tools(&fremd).await.contains(&"beispiel_buchen".to_string()));
    // Nor does command.check tell it from an unknown name.
    let pruefung = async |name: &str| {
        let args = json!({ "payload": { "command": name, "payload": {} } });
        i.tool(&fremd, "command_check", args)
            .await
            .to_string()
            .replace(name, "X")
    };
    let unbekannt = pruefung("beispiel.nichtda").await;
    assert!(unbekannt.contains("unknown_command"), "{unbekannt}");
    assert_eq!(pruefung("beispiel.buchen").await, unbekannt);
    // The admitted key uses it as any tool.
    assert!(i.tools(&eigen).await.contains(&"beispiel_buchen".to_string()));
    let r = i
        .tool(&eigen, "beispiel_buchen", json!({ "payload": {}, "rationale": "Test" }))
        .await;
    assert_eq!(r["isError"], false, "{r}");
    i.db.drop().await.unwrap();
}

#[tokio::test]
async fn mcp_over_http_with_an_api_schluessel() {
    // Off unless configured.
    let aus = start(Mcp::Aus).await;
    let r = aus
        .http
        .post(format!("{}/mcp", aus.url))
        .body("{}")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 404);
    aus.db.drop().await.unwrap();

    let i = start(Mcp::An).await;
    let sa = i.account("a@example.com").await;
    let sb = i.account("b@example.com").await;
    let ma = i.gmbh(&sa, "A GmbH").await;
    let mb = i.gmbh(&sb, "B GmbH").await;
    i.zweiter_faktor(&sa).await;
    i.zweiter_faktor(&sb).await;
    let (key_id, ka) = i.key(&sa, &ma, json!(["ledger_write"])).await;
    let (_, kb) = i.key(&sb, &mb, json!([])).await;

    // api-run M2: a refusal over /mcp names the Command of its next step, as REST does.
    let r = i
        .tool(
            &ka,
            "buchung_post",
            json!({ "payload": { "date": "2026-03-01", "text": "x", "rows": [
                { "konto": "9998", "side": "debit", "amount": "1.00" }, { "konto": "1800", "side": "credit", "amount": "1.00" }],
                "eigenbeleg": { "rationale": "Test", "empfaenger": "Muster", "zweck": "Test" } }, "rationale": "Test" }),
        )
        .await;
    let named = r["structuredContent"]["next_command"].as_str().unwrap_or_default();
    let next = r["structuredContent"]["next_step"].as_str().unwrap_or_default();
    assert!(!named.is_empty() && next.contains(named), "{r}");
    // M11: a payload refusal points to the tool's input schema, not to the CLI and OpenAPI.
    let r = i
        .tool(
            &ka,
            "kontenrahmen_select",
            json!({ "payload": {}, "rationale": "Test" }),
        )
        .await;
    let next = r["structuredContent"]["next_step"].as_str().unwrap_or_default();
    assert!(next.contains("inputSchema") && !next.contains("openapi"), "{r}");
    // So does the default next step of a refusal: a list filter the list does not have.
    let r = i
        .tool(
            &ka,
            "beleg_list",
            json!({ "payload": { "filter": { "abgleich": ["offen"] } } }),
        )
        .await;
    let next = r["structuredContent"]["next_step"].as_str().unwrap_or_default();
    assert!(next.contains("inputSchema") && !next.contains("OpenAPI"), "{r}");

    // Wrong or missing credentials: 401 with a challenge. A session is no MCP credential.
    let falsch = format!("{}x", &ka[..ka.len() - 1]);
    for t in [None, Some(falsch.as_str()), Some(sa.as_str())] {
        let (s, _, h) = i.rpc(t, "tools/list", json!({}), true).await;
        assert_eq!(s, 401);
        assert!(h.get("www-authenticate").is_some());
    }

    // Handshake revision and the revision without handshake.
    let (s, r, _) = i.rpc(Some(&ka), "initialize", json!({ "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "t", "version": "1" } }), false).await;
    assert_eq!((s, r["result"]["protocolVersion"].as_str()), (200, Some("2025-06-18")));
    let (s, r, _) = i.rpc(Some(&ka), "server/discover", json!({}), true).await;
    assert_eq!(s, 200);
    assert_eq!(r["result"]["supportedVersions"][0], "2026-07-28");
    let n = i
        .http
        .post(format!("{}/mcp", i.url))
        .bearer_auth(&ka)
        .json(&json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }))
        .send()
        .await
        .unwrap();
    assert_eq!(n.status(), 202);
    assert_eq!(
        i.http
            .get(format!("{}/mcp", i.url))
            .bearer_auth(&ka)
            .send()
            .await
            .unwrap()
            .status(),
        405
    );
    let r = i
        .http
        .post(format!("{}/mcp", i.url))
        .bearer_auth(&ka)
        .header("mcp-protocol-version", "2025-06-18")
        .header("mcp-method", "tools/list")
        .json(&json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": { "_meta": { "io.modelcontextprotocol/protocolVersion": "2026-07-28", "io.modelcontextprotocol/clientCapabilities": {} } } }))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 400);
    assert_eq!(r.json::<Value>().await.unwrap()["error"]["code"], -32020);
    let r = i
        .http
        .post(format!("{}/mcp", i.url))
        .bearer_auth(&ka)
        .header("origin", "https://evil.example")
        .json(&json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" }))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 403);

    // Tools follow the key; human-only and second-factor Commands are never tools.
    let tools = i.tools(&ka).await;
    assert!(
        tools.contains(&"mandant_get".into()) && tools.contains(&"beispiel_buchen".into()),
        "{tools:?}"
    );
    for nie in ["beispiel_freigeben", "api_key_create", "oauth_consent"] {
        assert!(!tools.contains(&nie.to_string()), "{nie}");
    }

    // A read query; a write without Begründung refused; with it, logged with the key as Actor.
    let r = i.tool(&ka, "mandant_get", json!({ "payload": {} })).await;
    assert_eq!(r["structuredContent"]["result"]["display_name"], "A GmbH", "{r}");
    let r = i.tool(&ka, "beispiel_buchen", json!({ "payload": {} })).await;
    assert_eq!(
        (r["isError"].as_bool(), r["structuredContent"]["code"].as_str()),
        (Some(true), Some("validation"))
    );
    let r = i
        .tool(
            &ka,
            "beispiel_buchen",
            json!({ "payload": {}, "rationale": "Test der Schnittstelle" }),
        )
        .await;
    assert_eq!(r["isError"], false, "{r}");
    let mut tx = decuma_store::begin_mandant(&i.app.exec.pool, decuma_core::MandantId(ma.parse().unwrap()))
        .await
        .unwrap();
    let (actor, begruendung): (Value, String) =
        sqlx::query_as("select actor, begruendung from command_log where command = 'beispiel.buchen'")
            .fetch_one(&mut *tx)
            .await
            .unwrap();
    drop(tx);
    assert_eq!(
        (actor["kind"].as_str(), actor["id"].as_str(), begruendung.as_str()),
        (Some("api_schluessel"), Some(key_id.as_str()), "Test der Schnittstelle")
    );

    // Human-only and second factor: needs_human, nothing executed.
    for (tool, payload) in [
        ("beispiel_freigeben", json!({})),
        ("api_key_create", json!({ "name": "x", "approval_classes": [] })),
    ] {
        let r = i
            .tool(&ka, tool, json!({ "payload": payload, "rationale": "Versuch" }))
            .await;
        assert_eq!(r["structuredContent"]["code"], "needs_human", "{tool}: {r}");
        assert!(r["structuredContent"]["next_step"].is_string());
    }

    // A key that may not run a Command hears so before anything about its payload: a wrong
    // field and a missing one alike get not_allowed, never validation.
    for payload in [json!({ "falsch": 1 }), json!({})] {
        let r = i
            .tool(
                &kb,
                "buchung_post",
                json!({ "payload": payload, "rationale": "Versuch" }),
            )
            .await;
        assert_eq!(r["structuredContent"]["code"], "not_allowed", "{r}");
        // The next step names the class as people read it, never its code.
        let next = r["structuredContent"]["next_step"].as_str().unwrap_or_default();
        assert!(next.contains("\"Book\"") && !next.contains("ledger_write"), "{r}");
    }

    // Mandant A's key never reaches B: not with B's header, not with B's id in the token.
    let mut r = i
        .http
        .post(format!("{}/mcp", i.url))
        .bearer_auth(&ka)
        .header("decuma-mandant", &mb);
    r = r.header("mcp-protocol-version", "2025-06-18");
    let r: Value = r
        .json(&json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": "mandant_get", "arguments": { "payload": {} } } }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(r["result"]["structuredContent"]["result"]["display_name"], "A GmbH");
    let teile: Vec<&str> = ka.splitn(4, '.').collect();
    let gemischt = format!("dk.{mb}.{}.{}", teile[2], teile[3]);
    assert_eq!(i.rpc(Some(&gemischt), "tools/list", json!({}), true).await.0, 401);
    assert_eq!(
        i.tool(&kb, "mandant_get", json!({ "payload": {} })).await["structuredContent"]["result"]["display_name"],
        "B GmbH"
    );
    i.db.drop().await.unwrap();
}

fn pkce() -> (String, String) {
    let verifier = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
    let challenge = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(sha2::Sha256::digest(verifier.as_bytes()));
    (verifier, challenge)
}

impl I {
    async fn register(&self, redirect: &str) -> (u16, Value) {
        let r = self
            .http
            .post(format!("{}/oauth/register", self.url))
            .json(&json!({ "client_name": "Muster-App", "redirect_uris": [redirect], "token_endpoint_auth_method": "none" }))
            .send()
            .await
            .unwrap();
        (r.status().as_u16(), r.json().await.unwrap())
    }
    async fn authorize(&self, pairs: &[(&str, &str)]) -> (u16, String) {
        let r = self
            .http
            .get(format!("{}/oauth/authorize?{}", self.url, form(pairs)))
            .send()
            .await
            .unwrap();
        let loc = r
            .headers()
            .get("location")
            .map(|l| l.to_str().unwrap().to_string())
            .unwrap_or_default();
        (r.status().as_u16(), loc)
    }
    async fn token(&self, pairs: &[(&str, &str)]) -> (u16, Value) {
        let r = self
            .http
            .post(format!("{}/oauth/token", self.url))
            .header("content-type", "application/x-www-form-urlencoded")
            .body(form(pairs))
            .send()
            .await
            .unwrap();
        (r.status().as_u16(), r.json().await.unwrap())
    }
    /// The whole flow for `session` on `mandant` with `klassen`; returns the token response.
    async fn verbinden(&self, client: &str, session: &str, mandant: &str, klassen: Value) -> Value {
        let (verifier, challenge) = pkce();
        let redirect = "http://127.0.0.1:41234/callback";
        let (s, loc) = self
            .authorize(&[
                ("response_type", "code"),
                ("client_id", client),
                ("redirect_uri", redirect),
                ("code_challenge", &challenge),
                ("code_challenge_method", "S256"),
                ("state", "zustand-1"),
                // The address an app connects with may choose areas; the resource is the endpoint.
                ("resource", &format!("{}/mcp?areas=bank", self.url)),
            ])
            .await;
        assert_eq!(s, 302);
        assert!(loc.starts_with(&format!("{}/#/verbinden?", self.url)), "{loc}");
        let anfrage: Value = serde_json::to_value(query_of(&loc)).unwrap();
        let (s, info) = self
            .cmd("queries", "oauth.request", session, None, anfrage.clone())
            .await;
        assert_eq!(s, 200, "{info}");
        assert_eq!(
            (info["client_name"].as_str(), info["nur_lokal"].as_bool()),
            (Some("Muster-App"), Some(true))
        );
        // A program that registered itself: nobody vouches for its name.
        assert_eq!(info["client_host"], Value::Null);
        let (s, r) = self
            .cmd(
                "commands",
                "oauth.consent",
                session,
                Some(mandant),
                json!({ "anfrage": anfrage, "approval_classes": klassen }),
            )
            .await;
        assert_eq!(s, 200, "{r}");
        let back = query_of(r["weiterleitung"].as_str().unwrap());
        assert_eq!(
            (back["state"].as_str(), back["iss"].as_str()),
            ("zustand-1", self.url.as_str())
        );
        let code = &back["code"];
        let base = [
            ("grant_type", "authorization_code"),
            ("code", code.as_str()),
            ("client_id", client),
            ("redirect_uri", redirect),
        ];
        // PKCE and the exact redirect are required at the token endpoint too.
        let (s, r) = self.token(&[&base[..], &[("code_verifier", &pkce().0)]].concat()).await;
        assert_eq!((s, r["error"].as_str()), (400, Some("invalid_grant")));
        let (s, _) = self
            .token(
                &[
                    &base[..3],
                    &[
                        ("redirect_uri", "http://127.0.0.1:41234/other"),
                        ("code_verifier", &verifier),
                    ],
                ]
                .concat(),
            )
            .await;
        assert_eq!(s, 400);
        let mit = |resource: &str| {
            let resource = format!("{}/{resource}", self.url);
            let verifier = verifier.clone();
            async move {
                let rest = [("code_verifier", verifier.as_str()), ("resource", resource.as_str())];
                self.token(&[&base[..], &rest].concat()).await
            }
        };
        let (s, r) = mit("other?x=/mcp").await;
        assert_eq!((s, r["error"].as_str()), (400, Some("invalid_target")));
        let (s, r) = mit("mcp?areas=bank,books").await;
        assert_eq!(s, 200, "{r}");
        r
    }
}

#[tokio::test]
async fn oauth_connects_an_app_for_one_mandant() {
    let i = start(Mcp::Oauth).await;
    let base = i.url.clone();

    // Discovery: 401 names the resource metadata, which names this installation.
    let (s, _, h) = i
        .rpc(None, "initialize", json!({ "protocolVersion": "2025-06-18" }), false)
        .await;
    assert_eq!(s, 401);
    let challenge = h["www-authenticate"].to_str().unwrap().to_string();
    assert!(
        challenge.contains(&format!(
            "resource_metadata=\"{base}/.well-known/oauth-protected-resource/mcp\""
        )),
        "{challenge}"
    );
    let prm: Value = i
        .http
        .get(format!("{base}/.well-known/oauth-protected-resource/mcp"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        (prm["resource"].as_str(), prm["authorization_servers"][0].as_str()),
        (Some(format!("{base}/mcp").as_str()), Some(base.as_str()))
    );
    let asm: Value = i
        .http
        .get(format!("{base}/.well-known/oauth-authorization-server"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        (
            asm["issuer"].as_str(),
            asm["code_challenge_methods_supported"][0].as_str()
        ),
        (Some(base.as_str()), Some("S256"))
    );

    // Registration: https or loopback redirects only.
    assert_eq!(i.register("http://evil.example/cb").await.0, 400);
    let (s, c) = i.register("http://127.0.0.1/callback").await;
    assert_eq!(s, 201, "{c}");
    let client = c["client_id"].as_str().unwrap().to_string();

    // An invalid request stays here (never redirected, see the audit case below); so does a
    // foreign redirect.
    let (_, challenge) = pkce();
    let mut p = vec![
        ("response_type", "code"),
        ("client_id", client.as_str()),
        ("redirect_uri", "http://127.0.0.1:5000/callback"),
        ("state", "s"),
    ];
    let (s, loc) = i.authorize(&p).await;
    assert_eq!((s, loc.as_str()), (400, ""));
    p[2] = ("redirect_uri", "https://evil.example/callback");
    p.extend([
        ("code_challenge", challenge.as_str()),
        ("code_challenge_method", "S256"),
    ]);
    let (s, loc) = i.authorize(&p).await;
    assert_eq!((s, loc.as_str()), (400, ""));
    // Neither is a resource of another host; without it the same request goes on to the consent.
    p[2] = ("redirect_uri", "http://127.0.0.1:5000/callback");
    assert_eq!(i.authorize(&p).await.0, 302);
    let nul = format!("{base}/mcp?\0");
    for foreign in ["https://evil.example/mcp", &nul] {
        p.push(("resource", foreign));
        let (s, loc) = i.authorize(&p).await;
        assert_eq!((s, loc.as_str()), (400, ""), "{foreign:?}");
        p.pop();
    }

    // Sign-in includes the second factor; consent needs the second factor set up.
    let sa = i.account("a@example.com").await;
    let ma = i.gmbh(&sa, "A GmbH").await;
    let sb = i.account("b@example.com").await;
    let mb = i.gmbh(&sb, "B GmbH").await;
    let (_, challenge) = pkce();
    let anfrage = json!({ "response_type": "code", "client_id": client, "redirect_uri": "http://127.0.0.1:1/callback", "code_challenge": challenge, "code_challenge_method": "S256" });
    let (s, r) = i
        .cmd(
            "commands",
            "oauth.consent",
            &sa,
            Some(&ma),
            json!({ "anfrage": anfrage, "approval_classes": [] }),
        )
        .await;
    assert_eq!((s, r["code"].as_str()), (403, Some("second_factor_required")), "{r}");
    i.zweiter_faktor(&sa).await;
    i.zweiter_faktor(&sb).await;
    let (s, _) = i
        .cmd(
            "commands",
            "session.sign_in",
            "-",
            None,
            json!({ "email": "a@example.com", "password": PASSWORT }),
        )
        .await;
    assert_ne!(s, 200);

    // Read only: reads its own Mandant, cannot write, never reaches REST or another Mandant.
    let t = i.verbinden(&client, &sa, &ma, json!([])).await;
    assert_eq!(t["scope"], "lesen");
    let access = t["access_token"].as_str().unwrap().to_string();
    let tools = i.tools(&access).await;
    assert!(
        tools.contains(&"mandant_get".into()) && !tools.contains(&"beispiel_buchen".into()),
        "{tools:?}"
    );
    assert_eq!(
        i.tool(&access, "mandant_get", json!({ "payload": {} })).await["structuredContent"]["result"]["display_name"],
        "A GmbH"
    );
    let r = i
        .tool(
            &access,
            "beispiel_buchen",
            json!({ "payload": {}, "rationale": "Versuch" }),
        )
        .await;
    assert_eq!(r["isError"], true, "{r}");
    assert_ne!(r["structuredContent"]["code"], "validation");
    assert_eq!(i.cmd("queries", "mandant.get", &access, None, json!({})).await.0, 401);
    let teile: Vec<&str> = access.splitn(4, '.').collect();
    assert_eq!(
        i.rpc(
            Some(&format!("do.{mb}.{}.{}", teile[2], teile[3])),
            "tools/list",
            json!({}),
            true
        )
        .await
        .0,
        401
    );
    // The connection is a key of the person, visible and revocable under Schnittstellen.
    let (_, keys) = i.cmd("queries", "api_key.list", &sa, Some(&ma), json!({})).await;
    assert_eq!(keys["rows"][0]["app"].as_str(), Some(client.as_str()), "{keys}");

    // Refresh rotates; a refresh token used twice ends the connection.
    let refresh = t["refresh_token"].as_str().unwrap().to_string();
    let (s, neu) = i
        .token(&[
            ("grant_type", "refresh_token"),
            ("refresh_token", &refresh),
            ("client_id", &client),
        ])
        .await;
    assert_eq!(s, 200, "{neu}");
    let neu_access = neu["access_token"].as_str().unwrap().to_string();
    assert_eq!(i.rpc(Some(&neu_access), "tools/list", json!({}), true).await.0, 200);
    let (s, r) = i
        .token(&[
            ("grant_type", "refresh_token"),
            ("refresh_token", &refresh),
            ("client_id", &client),
        ])
        .await;
    assert_eq!((s, r["error"].as_str()), (400, Some("invalid_grant")));
    assert_eq!(i.rpc(Some(&neu_access), "tools/list", json!({}), true).await.0, 401);

    // With ledger_write: writes, logged with the connection as Actor. Expiry and revocation end it.
    let t = i.verbinden(&client, &sa, &ma, json!(["ledger_write"])).await;
    let access = t["access_token"].as_str().unwrap().to_string();
    let r = i
        .tool(
            &access,
            "beispiel_buchen",
            json!({ "payload": {}, "rationale": "Beleg gebucht" }),
        )
        .await;
    assert_eq!(r["isError"], false, "{r}");
    let r = i
        .tool(
            &access,
            "beispiel_freigeben",
            json!({ "payload": {}, "rationale": "Versuch" }),
        )
        .await;
    assert_eq!(r["structuredContent"]["code"], "needs_human");
    i.clock.set(i.clock.now() + chrono::Duration::minutes(61));
    assert_eq!(i.rpc(Some(&access), "tools/list", json!({}), true).await.0, 401);
    let (s, neu) = i
        .token(&[
            ("grant_type", "refresh_token"),
            ("refresh_token", t["refresh_token"].as_str().unwrap()),
            ("client_id", &client),
        ])
        .await;
    assert_eq!(s, 200);
    let access = neu["access_token"].as_str().unwrap().to_string();
    let r = i
        .http
        .post(format!("{base}/oauth/revoke"))
        .header("content-type", "application/x-www-form-urlencoded")
        .body(form(&[("token", &access)]))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    assert_eq!(i.rpc(Some(&access), "tools/list", json!({}), true).await.0, 401);
    i.db.drop().await.unwrap();
}

// ---------- audit (remote MCP security review) ----------

impl I {
    /// Serves the documents of `router` (given its base address) on loopback, which the outbound
    /// network of this instance may then reach; `self.url` becomes a router with that network.
    async fn dokumente(&mut self, router: impl FnOnce(String) -> axum::Router) -> String {
        let netz = decuma_arbeit::webhook::Netz {
            erlaubt: decuma_arbeit::webhook::netze_lesen("127.0.0.1/32").unwrap(),
            ..Default::default()
        };
        self.app.exec.services = Arc::new((*self.app.exec.services).clone().with(netz));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let router = router(base.clone());
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        // The router of `start` holds the old services; serve a second one with the outbound network.
        let l2 = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        self.url = format!("http://{}", l2.local_addr().unwrap());
        let router = decuma_server::router(self.app.clone());
        tokio::spawn(async move { axum::serve(l2, router).await.unwrap() });
        base
    }

    /// The parameters of a valid authorization request of `client` (loopback redirect, PKCE).
    fn anfrage(client: &str) -> Vec<(&'static str, String)> {
        vec![
            ("response_type", "code".into()),
            ("client_id", client.into()),
            ("redirect_uri", "http://127.0.0.1:41234/callback".into()),
            ("code_challenge", pkce().1),
            ("code_challenge_method", "S256".into()),
        ]
    }

    /// A valid authorization request of `client`: status and body.
    async fn anfragen(&self, client: &str) -> (u16, String) {
        let p = Self::anfrage(client);
        let p: Vec<(&str, &str)> = p.iter().map(|(k, v)| (*k, v.as_str())).collect();
        let r = self
            .http
            .get(format!("{}/oauth/authorize?{}", self.url, form(&p)))
            .send()
            .await
            .unwrap();
        (r.status().as_u16(), r.text().await.unwrap())
    }
}

/// Audit finding: an app connected "Nur lesen" ran every Command without a Freigabeklasse
/// (Stammdaten, Bankkonten, Arbeitnehmer, ...). Read only runs no Command; administration needs its
/// own class (ADR 0052), ledger_write alone does not run it.
#[tokio::test]
async fn audit_read_only_app_runs_no_command() {
    let i = start(Mcp::Oauth).await;
    let client = i.register("http://127.0.0.1/callback").await.1["client_id"]
        .as_str()
        .unwrap()
        .to_string();
    let sa = i.account("a@example.com").await;
    let ma = i.gmbh(&sa, "A GmbH").await;
    i.zweiter_faktor(&sa).await;
    let args = json!({ "payload": {}, "rationale": "Stammdaten ergänzt" });
    let lesen = i.verbinden(&client, &sa, &ma, json!([])).await;
    let r = i
        .tool(
            lesen["access_token"].as_str().unwrap(),
            "beispiel_verwalten",
            args.clone(),
        )
        .await;
    assert_eq!(
        (r["isError"].as_bool(), r["structuredContent"]["code"].as_str()),
        (Some(true), Some("not_allowed")),
        "{r}"
    );
    let buchen = i.verbinden(&client, &sa, &ma, json!(["ledger_write"])).await;
    let r = i
        .tool(
            buchen["access_token"].as_str().unwrap(),
            "beispiel_verwalten",
            args.clone(),
        )
        .await;
    assert_eq!(r["isError"], true, "{r}");
    let verwalten = i.verbinden(&client, &sa, &ma, json!(["administration"])).await;
    let r = i
        .tool(verwalten["access_token"].as_str().unwrap(), "beispiel_verwalten", args)
        .await;
    assert_eq!(r["isError"], false, "{r}");
    i.db.drop().await.unwrap();
}

/// Audit finding: redirect addresses of a Client ID Metadata Document were not checked (any
/// scheme, http to any host), unlike registered ones; and a registered one had no length limit.
#[tokio::test]
async fn audit_metadata_document_redirects_follow_the_registration_rule() {
    let mut i = start(Mcp::Oauth).await;
    let schlecht = ["javascript:alert(document.domain)//", "http://evil.example/cb"];
    let base = i
        .dokumente(|base| {
            let doc = json!({ "client_id": format!("{base}/client.json"), "client_name": "Muster-App", "redirect_uris": schlecht });
            axum::Router::new().route(
                "/client.json",
                axum::routing::get(move || async move { axum::Json(doc) }),
            )
        })
        .await;
    let doc_url = format!("{base}/client.json");
    let (_, challenge) = pkce();
    for r in schlecht {
        let (s, loc) = i
            .authorize(&[
                ("response_type", "code"),
                ("client_id", &doc_url),
                ("redirect_uri", r),
                ("code_challenge", &challenge),
                ("code_challenge_method", "S256"),
            ])
            .await;
        assert_eq!((s, loc.as_str()), (400, ""), "{r}");
    }
    let lang = format!("https://app.example/{}", "x".repeat(3000));
    assert_eq!(i.register(&lang).await.0, 400);
    i.db.drop().await.unwrap();
}

/// Audit finding (RFC 9700 section 4.11.2): anyone can register an https redirect, and an
/// invalid request was then redirected there: /oauth/authorize was an open redirector. Errors
/// now stay on a 400 page; only a person's decision on the consent screen goes back.
#[tokio::test]
async fn audit_invalid_request_of_a_registered_client_is_not_redirected() {
    let i = start(Mcp::Oauth).await;
    let client = i.register("https://evil.example/landing").await.1["client_id"]
        .as_str()
        .unwrap()
        .to_string();
    let (s, loc) = i
        .authorize(&[("client_id", &client), ("redirect_uri", "https://evil.example/landing")])
        .await;
    assert_eq!((s, loc.as_str()), (400, ""));
    i.db.drop().await.unwrap();
}

/// Audit finding: a failed fetch of a Client ID Metadata Document told the caller why (refused
/// connections, internal addresses: a probe of the server's network), and every call fetched the
/// document again. The consent screen names the host the document came from.
#[tokio::test]
async fn audit_metadata_documents_fail_generically_and_are_kept() {
    let mut i = start(Mcp::Oauth).await;
    let abrufe = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let zaehler = abrufe.clone();
    let base = i
        .dokumente(move |base| {
            let doc = json!({ "client_id": format!("{base}/client.json"), "client_name": "Muster-App", "redirect_uris": ["http://127.0.0.1/callback"] });
            axum::Router::new().route(
                "/client.json",
                axum::routing::get(move || async move {
                    zaehler.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    axum::Json(doc)
                }),
            )
        })
        .await;
    // Nothing listens on port 1: the refusal says nothing about why.
    assert_eq!(
        i.anfragen("http://127.0.0.1:1/client.json").await,
        (
            400,
            "the app's client metadata could not be loaded or are invalid".to_string()
        )
    );
    let doc_url = format!("{base}/client.json");
    for _ in 0..2 {
        assert_eq!(i.anfragen(&doc_url).await.0, 302);
    }
    let sa = i.account("a@example.com").await;
    let anfrage = Value::Object(
        I::anfrage(&doc_url)
            .into_iter()
            .map(|(k, v)| (k.to_string(), v.into()))
            .collect(),
    );
    let (s, info) = i.cmd("queries", "oauth.request", &sa, None, anfrage).await;
    assert_eq!((s, info["client_host"].as_str()), (200, Some("127.0.0.1")), "{info}");
    assert_eq!(abrufe.load(std::sync::atomic::Ordering::SeqCst), 1);
    i.clock.set(i.clock.now() + chrono::Duration::minutes(11));
    assert_eq!(i.anfragen(&doc_url).await.0, 302);
    assert_eq!(abrufe.load(std::sync::atomic::Ordering::SeqCst), 2);
    i.db.drop().await.unwrap();
}

/// Audit finding: anyone may register a program, and nothing ever removed it or an expired code
/// or token. A program that never connected goes a day after registering (instance clock);
/// expired codes and tokens of a Mandant go when it issues new ones.
#[tokio::test]
async fn audit_unused_clients_and_expired_tokens_are_swept() {
    let i = start(Mcp::Oauth).await;
    let id = |v: Value| v["client_id"].as_str().unwrap().to_string();
    let verbunden = id(i.register("http://127.0.0.1/callback").await.1);
    let ungenutzt = id(i.register("http://127.0.0.1/callback").await.1);
    let sa = i.account("a@example.com").await;
    let ma = i.gmbh(&sa, "A GmbH").await;
    i.zweiter_faktor(&sa).await;
    let t = i.verbinden(&verbunden, &sa, &ma, json!([])).await;
    assert_eq!(arten(&i.db).await, ["access", "code", "refresh"]);
    // An hour later the code and the access token are expired; a refresh removes them.
    i.clock.set(i.clock.now() + chrono::Duration::minutes(61));
    let (s, _) = i
        .token(&[
            ("grant_type", "refresh_token"),
            ("refresh_token", t["refresh_token"].as_str().unwrap()),
            ("client_id", &verbunden),
        ])
        .await;
    assert_eq!(s, 200);
    assert_eq!(arten(&i.db).await, ["access", "refresh", "refresh"]);
    decuma_server::takt(&i.app).await;
    assert_eq!(i.anfragen(&ungenutzt).await.0, 302, "kept for a day");
    i.clock.set(i.clock.now() + chrono::Duration::days(1));
    decuma_server::takt(&i.app).await;
    assert_eq!(i.anfragen(&ungenutzt).await.0, 400);
    assert_eq!(i.anfragen(&verbunden).await.0, 302);
    i.db.drop().await.unwrap();
}

/// The kinds of the stored OAuth codes and tokens of every Mandant (as admin, past RLS).
async fn arten(db: &DevDatabase) -> Vec<String> {
    use sqlx::Connection;
    let mut c = sqlx::PgConnection::connect_with(&db.admin).await.unwrap();
    sqlx::query_scalar("select art from oauth_token order by art")
        .fetch_all(&mut c)
        .await
        .unwrap()
}
