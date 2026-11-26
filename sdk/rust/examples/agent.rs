// SPDX-License-Identifier: Apache-2.0
//! An agent loop on the command layer, against a local instance started with
//! `decuma dev --seed muster-gmbh` (it prints `address` and `api-key`):
//!
//!     DECUMA_URL=http://127.0.0.1:<port> DECUMA_API_KEY=<api-key> cargo run -p decuma-sdk --example agent
//!
//! The loop lists its tools (access.tools), asks the instance whether a proposed Command would
//! execute (command.check), executes it with a Begründung and an idempotency key, and stops where a
//! human has to decide (needs_human). Where the proposals come from (a model, a script) is not the
//! point: here they are a fixed list.

use decuma_sdk::{Client, Opts, types};
use serde_json::{Value, json};

fn umbuchung(betrag: &str) -> Value {
    json!({
        "date": "2026-01-20",
        "text": "Wechselgeld in die Kasse",
        "rows": [
            { "konto": "1600", "seite": "soll", "amount": betrag },
            { "konto": "1800", "seite": "haben", "amount": betrag },
        ],
        "eigenbeleg": { "rationale": "Umbuchung zwischen eigenen Konten, kein fremder Beleg", "empfaenger": "Kasse", "zweck": "Wechselgeld" },
    })
}

#[tokio::main]
async fn main() -> Result<(), decuma_sdk::Error> {
    let url = std::env::var("DECUMA_URL").unwrap_or_else(|_| "http://127.0.0.1:8080".into());
    if std::env::var("DECUMA_API_KEY").is_err() {
        panic!("DECUMA_API_KEY: the api-key line of `decuma dev --seed muster-gmbh`");
    }

    // The Inhaber (a person, signed in) decides what the key may do alone: bookings up to 1000.00.
    let inhaber = Client::new(&url)
        .anmelden("erika.muster@example.com", "muster-passwort-2026", None) // leakguard: allow (password of the synthetic seed)
        .await?;
    let mandant = inhaber.mandant_list(&Default::default()).await?.zeilen[0].mandant_id;
    inhaber
        .mandant(mandant)
        .approval_policy_set_cell(
            &types::FreigaberichtlinieZelleSetzenPayload {
                freigabeklasse: types::Freigabeklasse::LedgerWrite,
                spalte: types::Spalte::ApiSchluessel,
                entscheidung: types::Entscheidung::DarfAllein,
                bis_betrag: Some("1000.00".parse().unwrap()),
            },
            &Opts::default(),
        )
        .await?;

    // What a model would propose: Command, payload, why.
    let vorschlaege = [
        (
            "buchung.post",
            json!({ "text": "ohne Zeilen" }),
            "Ein Fehler im Vorschlag",
        ),
        ("buchung.post", umbuchung("200.00"), "Wechselgeld fuer die Kasse"),
        ("buchung.post", umbuchung("5000.00"), "Grosse Umbuchung"),
        ("buchung.post", umbuchung("50.00"), "Wird nicht mehr erreicht"),
    ];

    let agent = Client::from_env(); // the API-Schluessel is bound to one Mandant; no Decuma-Mandant needed
    let werkzeuge = agent.access_tools(&Default::default()).await?;
    let buchen = werkzeuge
        .iter()
        .find(|w| w.name == "buchung.post")
        .expect("tool buchung.post");
    println!(
        "{} tools; buchung.post: {:?}, Begruendung required: {}",
        werkzeuge.len(),
        buchen.freigabeklasse,
        buchen.begruendung_pflicht
    );

    let mut ausgang = Vec::new();
    for (befehl, payload, begruendung) in vorschlaege {
        if !werkzeuge.iter().any(|w| w.name == befehl) {
            ausgang.push("kein_werkzeug".to_string());
            continue;
        }
        let pruefung = agent
            .command_check(&types::BefehlPruefenPayload {
                befehl: befehl.into(),
                payload: payload.clone(),
                begruendung: Some(begruendung.into()),
            })
            .await?;
        match pruefung.ergebnis {
            types::BefehlPruefenErgebnis::BrauchtMenschen => {
                println!(
                    "stop: {befehl} needs a human: {}",
                    pruefung.next_step.unwrap_or_default()
                );
                ausgang.push("braucht_menschen".into());
                break; // hand over; do not retry, do not look for another way
            }
            types::BefehlPruefenErgebnis::Abgelehnt => {
                // A model reads this and proposes again.
                println!(
                    "refused: {}: {} ({})",
                    pruefung.code.unwrap_or_default(),
                    pruefung.detail.unwrap_or_default(),
                    pruefung.next_step.unwrap_or_default()
                );
                ausgang.push("abgelehnt".into());
                continue;
            }
            types::BefehlPruefenErgebnis::Ausfuehrbar => {}
        }
        // The same key repeats safely: a retry after a lost answer returns this result, books nothing twice.
        let opts = Opts {
            begruendung: Some(begruendung.into()),
            idempotency_key: Some(format!(
                "agent-beispiel-{}",
                payload["rows"][0]["amount"].as_str().unwrap()
            )),
        };
        match agent.command::<_, Value>(befehl, &payload, &opts).await {
            Ok(e) => {
                println!("done: {befehl} -> Buchung {}", e.wert["number"]);
                ausgang.push("ausgefuehrt".into());
            }
            // The handler's own refusals show only on execution.
            Err(e) if e.needs_human() => {
                ausgang.push("braucht_menschen".into());
                break;
            }
            Err(e) => match e.problem() {
                Some(p) => ausgang.push(p.code.clone()),
                None => return Err(e),
            },
        }
    }

    assert_eq!(ausgang, ["abgelehnt", "ausgefuehrt", "braucht_menschen"]);
    // The Journal is the independent witness: exactly one such Buchung, also after a second run.
    let abfrage = types::Listenabfrage {
        text: Some("Wechselgeld in die Kasse".into()),
        ..Default::default()
    };
    let buchungen: Vec<types::Buchung> = agent.zeilen("journal.list", &abfrage).await?;
    let gleiche = buchungen.iter().filter(|b| b.datum.to_string() == "2026-01-20").count();
    assert_eq!(gleiche, 1, "{buchungen:?}");
    println!("agent example: ok");
    Ok(())
}
