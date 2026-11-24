// SPDX-License-Identifier: Apache-2.0
//! Against a running instance with the Muster GmbH seed (`scripts/sdk.sh test` starts one):
//! `DECUMA_URL=... cargo test -p decuma-sdk -- --ignored`.

use decuma_sdk::{Client, Error, types};

#[tokio::test]
#[ignore = "needs DECUMA_URL of an instance started with decuma dev --seed muster-gmbh"]
async fn anmelden_lesen_und_problem() {
    let url = std::env::var("DECUMA_URL").expect("DECUMA_URL");
    let anon = Client::new(&url);
    // A refusal arrives as a Problem with its stable code.
    match anon.mandant_liste(&Default::default()).await {
        Err(Error::Problem(p)) => assert_eq!((p.code.as_str(), p.status), ("not_authenticated", 401)),
        other => panic!("expected not_authenticated, got {other:?}"),
    }
    let anmeldung = types::AnmeldenPayload {
        email: "erika.muster@example.com".into(),
        passwort: "muster-passwort-2026".into(), // leakguard: allow (password of the synthetic seed)
        code: None,
    };
    let sitzung = anon.sitzung_anmelden(&anmeldung, &Default::default()).await.unwrap();
    let client = anon.token(sitzung.wert.token);
    let mandanten = client.mandant_liste(&Default::default()).await.unwrap();
    let muster = mandanten
        .zeilen
        .iter()
        .find(|m| m.anzeigename == "Muster GmbH")
        .expect("Muster GmbH");
    // Every row of the Journal deserializes into the generated types; the seed books a balanced Journal.
    let journal = client
        .mandant(muster.mandant_id)
        .journal_liste(&Default::default())
        .await
        .unwrap();
    assert!(journal.gesamt > 0);
    assert_eq!(journal.soll, journal.haben);
}
