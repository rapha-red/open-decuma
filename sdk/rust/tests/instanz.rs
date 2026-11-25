// SPDX-License-Identifier: Apache-2.0
//! Against a running instance with the Muster GmbH seed (`scripts/sdk.sh test` starts one):
//! `DECUMA_URL=... cargo test -p decuma-sdk -- --include-ignored`.

use decuma_sdk::{Client, Error, types, webhook_pruefen};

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

#[tokio::test]
#[ignore = "needs DECUMA_URL of an instance started with decuma dev --seed muster-gmbh"]
async fn seiten_und_datei_per_pfad() {
    let url = std::env::var("DECUMA_URL").expect("DECUMA_URL");
    let client = Client::new(&url)
        .anmelden("erika.muster@example.com", "muster-passwort-2026", None) // leakguard: allow (password of the synthetic seed)
        .await
        .unwrap();
    let mandant = client.mandant_liste(&Default::default()).await.unwrap().zeilen[0].mandant_id;
    let client = client.mandant(mandant);
    // Small pages give every row once, in the order of one big page.
    let alle = client
        .journal_liste(&types::Listenabfrage {
            pro_seite: Some(500),
            ..Default::default()
        })
        .await
        .unwrap();
    let klein: Vec<types::Buchung> = client
        .zeilen(
            "journal.liste",
            &types::Listenabfrage {
                pro_seite: Some(7),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(klein.len() as u64, alle.gesamt);
    assert_eq!(
        klein.iter().map(|b| b.nummer).collect::<Vec<_>>(),
        alle.zeilen.iter().map(|b| b.nummer).collect::<Vec<_>>()
    );
    // A file by its path: stored unchanged, the media type from the extension.
    let ordner = std::env::temp_dir().join(format!("decuma-sdk-{}", std::process::id()));
    std::fs::create_dir_all(&ordner).unwrap();
    let datei = ordner.join("beleg.pdf");
    std::fs::write(&datei, b"%PDF-1.4\nsynthetic\n").unwrap();
    let hash = client.hochladen_pfad(&datei, None).await.unwrap().hash;
    assert_eq!(client.datei(&hash).await.unwrap(), b"%PDF-1.4\nsynthetic\n");
    assert!(matches!(
        client.hochladen_pfad(ordner.join("beleg.xyz"), None).await,
        Err(Error::Local(_))
    ));
    std::fs::remove_dir_all(&ordner).unwrap();
}

#[test]
fn webhook_lieferung_pruefen() {
    // t=1700000000 and the HMAC-SHA256 of "<t>.<body>" under the secret, computed with openssl.
    let body = br#"{"id":"6f1c2f0e-3f0a-4a5e-9d56-0a1a2b3c4d5e","typ":"lesung.verbrauch","at":"2026-01-20T10:00:00Z","daten":{"seiten":3}}"#;
    let kopf = "t=1700000000,v1=d3dce255bccbe67fb18c15621146ae58d854d91b4a822c6f9c7fd843819e2037";
    let e = webhook_pruefen("whsec_test", kopf, body, 1_700_000_100).unwrap();
    assert_eq!(
        (e.typ.as_str(), e.daten["seiten"].as_i64()),
        ("lesung.verbrauch", Some(3))
    );
    for (geheimnis, kopf, body, jetzt) in [
        ("whsec_anders", kopf, &body[..], 1_700_000_100),  // wrong secret
        ("whsec_test", kopf, &body[1..], 1_700_000_100),   // body changed
        ("whsec_test", kopf, &body[..], 1_700_000_301),    // replay: older than 5 minutes
        ("whsec_test", "v1=00", &body[..], 1_700_000_100), // unreadable header
    ] {
        assert!(webhook_pruefen(geheimnis, kopf, body, jetzt).is_err());
    }
}
