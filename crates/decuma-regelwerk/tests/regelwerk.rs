//! Regelwerk loader against a local instance (DECUMA_DEV_POSTGRES_URL), with the synthetic
//! fixtures in tests/fixtures/regelwerk/.

use std::sync::Arc;

use chrono::{DateTime, Utc};
use decuma_commands::*;
use decuma_core::SettableClock;
use decuma_regelwerk::{Datei, laden, pruefen, verzeichnis};
use decuma_store::DevDatabase;
use serde_json::{Value, json};

const T0: &str = "2026-01-10T09:00:00Z";

fn fixtures(name: &str) -> Vec<Datei> {
    let dir = format!("{}/../../tests/fixtures/regelwerk/{name}", env!("CARGO_MANIFEST_DIR"));
    verzeichnis(std::path::Path::new(&dir)).unwrap()
}

fn now() -> DateTime<Utc> {
    T0.parse().unwrap()
}

async fn instance() -> (DevDatabase, Executor) {
    let db = DevDatabase::create(&std::env::var("DECUMA_DEV_POSTGRES_URL").expect("DECUMA_DEV_POSTGRES_URL"))
        .await
        .unwrap();
    let exec = Executor {
        registry: Arc::new(Registry::new(decuma_regelwerk::commands(), &[], &[])),
        pool: decuma_store::connect_with(db.app.clone()).await.unwrap(),
        clock: Arc::new(SettableClock::new(now())),
        policy: Arc::new(HumansOnly),
        services: Default::default(),
    };
    (db, exec)
}

fn query(name: &str, payload: Value) -> Call {
    Call {
        actor: Actor::Anonymous,
        session: None,
        address: None,
        sprache: Default::default(),
        target: Target::Installation,
        name: name.into(),
        payload,
        idempotency_key: None,
        begruendung: None,
        origin: None,
    }
}

#[test]
fn check_fails_on_an_entry_without_source() {
    assert_eq!(pruefen(&fixtures("beispiel")), Vec::<String>::new());

    let f = pruefen(&fixtures("fehlerhaft"));
    let entry = |what: &str| f.iter().any(|x| x.ends_with(&format!("entry {what}")));
    assert!(entry("ohne_quelle has no source URL"), "{f:?}");
    assert!(entry("ohne_quelle has no retrieval date"), "{f:?}");
    assert!(!f.iter().any(|x| x.contains("mit_quelle")), "{f:?}");
    // A Konto without a position, or outside the ranges of its position, fails the check (#129).
    assert!(f.iter().any(|x| x.ends_with("Konto 0001 has no position")), "{f:?}");
    assert!(
        f.iter()
            .any(|x| x.ends_with("Konto 0002 lies in no range of position beispiel.posten")),
        "{f:?}"
    );
    // Every number of a Kontenrahmen lies in at most one position, and a role names one Konto.
    assert!(
        f.iter()
            .any(|x| x.ends_with("beispiel: the ranges of beispiel.posten and beispiel.zweiter overlap")),
        "{f:?}"
    );
    assert!(f.iter().any(|x| x.ends_with("role bank names 0110 and 0120")), "{f:?}");

    // Data from the E-Bilanz taxonomy keep the notice of XBRL Deutschland e.V.
    let mut files = fixtures("beispiel");
    let url = "https://www.esteuer.de/download/taxonomie_20250618/german-gaap-taxonomy-v6.9-2025-04-01-xbrl.zip";
    files[0].text = files[0].text.replacen("url = \"", &format!("url = \"{url}#"), 1);
    assert!(pruefen(&files).iter().any(|x| x.contains("without the notice")));
    files[0].text = format!("# {}\n{}", decuma_regelwerk::XBRL_VERMERK, files[0].text);
    assert_eq!(pruefen(&files), Vec::<String>::new());

    // Without a valid-from date, and with overlapping ranges of the same rule set.
    let mut files = fixtures("beispiel");
    files[0].text = files[0]
        .text
        .replace("gueltig_bis = 2025-12-31", "gueltig_bis = 2026-01-01");
    let f = pruefen(&files);
    assert_eq!(f.len(), 1, "{f:?}");
    assert!(f[0].starts_with("frist beispiel: the ranges of") && f[0].ends_with("overlap"));
    files[1].text = files[1].text.replace("gueltig_ab = 2026-01-01\n", "");
    assert!(pruefen(&files)[0].ends_with("no valid-from date (gueltig_ab)"));
}

/// A Nachtrag only adds (ADR 0019 amendment): a new entry and an `ergaenzt` that appends to a list
/// pass, a restated entry passes only byte-identical; any other change is a finding.
#[test]
fn a_nachtrag_only_adds() {
    let datei = |kennung: &str, eintraege: &str| Datei {
        name: format!("{kennung}.toml"),
        text: format!(
            "art = \"frist\"\nkennung = \"{kennung}\"\ngueltig_ab = 2026-01-01\n[quelle]\nurl = \"https://example.org\"\nabgerufen_am = 2026-01-01\n[verifikation]\nquelle = true\nzweite_ableitung = false\ngolden_tests = true\n{eintraege}"
        ),
    };
    let mit = |n: &str| {
        vec![
            datei("f", "[[eintrag]]\nschluessel = \"a\"\nwert = 1\nliste = [\"x\"]\n"),
            datei("f_nachtrag_1", n),
        ]
    };
    assert!(pruefen(&mit("[[eintrag]]\nschluessel = \"b\"\nwert = 2\n")).is_empty());
    assert!(pruefen(&mit("[[eintrag]]\nschluessel = \"a\"\nwert = 1\nliste = [\"x\"]\n")).is_empty());
    let f = pruefen(&mit("[[eintrag]]\nschluessel = \"a\"\nwert = 3\nliste = [\"x\"]\n"));
    assert!(f.iter().any(|x| x.contains("entry a redefines an entry of f")), "{f:?}");
    let e = mit("[[eintrag]]\nschluessel = \"a.mehr\"\nergaenzt = \"a\"\nliste = [\"y\"]\n");
    assert!(pruefen(&e).is_empty(), "{:?}", pruefen(&e));
    let inhalt = &decuma_regelwerk::inhalte(&e)[0].3;
    assert_eq!(inhalt, &json!([{ "schluessel": "a", "wert": 1, "liste": ["x", "y"] }]));
    let f = pruefen(&mit(
        "[[eintrag]]\nschluessel = \"a.mehr\"\nergaenzt = \"a\"\nwert = 4\n",
    ));
    assert!(f.iter().any(|x| x.contains("changes wert of a")), "{f:?}");
    // supersedes (amendment fix26): replaces the entry of its schluessel as read, only one that exists.
    let e = mit("[[eintrag]]\nschluessel = \"a\"\nsupersedes = true\nwert = 5\n");
    assert!(pruefen(&e).is_empty(), "{:?}", pruefen(&e));
    assert_eq!(
        &decuma_regelwerk::inhalte(&e)[0].3,
        &json!([{ "schluessel": "a", "wert": 5 }])
    );
    let f = pruefen(&mit("[[eintrag]]\nschluessel = \"z\"\nsupersedes = true\nwert = 5\n"));
    assert!(
        f.iter().any(|x| x.contains("entry z supersedes an entry f has not")),
        "{f:?}"
    );
    // Nachträge in the order of their number: 10 supersedes what 9 added (not the text order).
    let e = vec![
        datei("f", "[[eintrag]]\nschluessel = \"a\"\nwert = 1\n"),
        datei("f_nachtrag_9", "[[eintrag]]\nschluessel = \"b\"\nwert = 2\n"),
        datei(
            "f_nachtrag_10",
            "[[eintrag]]\nschluessel = \"b\"\nsupersedes = true\nwert = 3\n",
        ),
    ];
    assert!(pruefen(&e).is_empty(), "{:?}", pruefen(&e));
    assert_eq!(
        &decuma_regelwerk::inhalte(&e)[0].3,
        &json!([{ "schluessel": "a", "wert": 1 }, { "schluessel": "b", "wert": 3 }])
    );
    let mut base = mit("");
    base[0].text.push_str("supersedes = true\n");
    assert!(pruefen(&base).iter().any(|x| x.contains("only a Nachtrag supersedes")));
}

#[tokio::test]
async fn two_versions_resolve_before_on_and_after_the_boundary() {
    let (db, exec) = instance().await;
    assert_eq!(laden(&exec.pool, &fixtures("beispiel"), now()).await.unwrap(), 2);
    let gueltig = |datum: &str| {
        exec.query(query(
            "rule_data.valid",
            json!({ "art": "frist", "kennung": "beispiel", "datum": datum }),
        ))
    };
    for (datum, ab, tage) in [
        ("2025-12-31", "2025-01-01", 10),
        ("2026-01-01", "2026-01-01", 12),
        ("2027-06-30", "2026-01-01", 12),
    ] {
        let v = gueltig(datum).await.unwrap();
        assert_eq!(
            (v["gueltig_ab"].as_str(), &v["inhalt"][0]["tage_nach_ende"]),
            (Some(ab), &json!(tage)),
            "{datum}"
        );
    }
    assert_eq!(gueltig("2024-12-31").await.unwrap_err().code, Code::NotFound);

    let list = exec
        .query(query("rule_data.versions", json!({ "art": "frist" })))
        .await
        .unwrap();
    assert_eq!(
        list[1],
        json!({
            "art": "frist", "kennung": "beispiel", "gueltig_ab": "2026-01-01", "gueltig_bis": null,
            "quelle_url": "https://example.org/regelwerk/beispiel-2026", "abgerufen_am": "2026-01-05",
            "geladen_am": "2026-01-10T09:00:00Z",
        })
    );
    // The verification state stays inside the installation (ADR 0039).
    assert!(!list.to_string().contains("verifi"));
    db.drop().await.unwrap();
}

/// The one reader of a rule set's content on a day (`gueltig`): never a version whose range has
/// ended (gueltig_bis), every Nachtrag valid that day applied.
#[tokio::test]
async fn a_closed_version_is_not_read_and_a_nachtrag_is_applied() {
    let (db, exec) = instance().await;
    let mut files = fixtures("beispiel");
    let neu = files.pop().unwrap();
    laden(&exec.pool, &files, now()).await.unwrap();
    let mut conn = exec.pool.acquire().await.unwrap();
    let tag = |d: &str| d.parse::<chrono::NaiveDate>().unwrap();
    let r = decuma_regelwerk::gueltig(&mut conn, "frist", "beispiel", tag("2025-12-31"))
        .await
        .unwrap();
    assert_eq!(r.map(|r| r.gueltig_ab), Some(tag("2025-01-01")));
    // Only the 2025 version is loaded and it ends on 2025-12-31: nothing is valid in 2026.
    let r = decuma_regelwerk::gueltig(&mut conn, "frist", "beispiel", tag("2026-03-01"))
        .await
        .unwrap();
    assert!(r.is_none(), "{:?}", r.map(|r| r.gueltig_ab));

    let nachtrag = Datei {
        name: "frist-beispiel_nachtrag_1-2026-01-01.toml".into(),
        text: neu
            .text
            .replace("kennung = \"beispiel\"", "kennung = \"beispiel_nachtrag_1\"")
            .replace("schluessel = \"abgabe\"", "schluessel = \"zusatz\""),
    };
    laden(&exec.pool, &[neu, nachtrag], now()).await.unwrap();
    let r = decuma_regelwerk::gueltig(&mut conn, "frist", "beispiel", tag("2026-03-01"))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (r.gueltig_ab, r.quelle_url.as_str(), &r.inhalt),
        (
            tag("2026-01-01"),
            "https://example.org/regelwerk/beispiel-2026",
            &json!([{ "schluessel": "abgabe", "tage_nach_ende": 12 }, { "schluessel": "zusatz", "tage_nach_ende": 12 }])
        )
    );
    drop(conn);
    db.drop().await.unwrap();
}

#[tokio::test]
async fn changed_file_of_a_loaded_version_stops_the_start() {
    let (db, exec) = instance().await;
    let mut files = fixtures("beispiel");
    assert_eq!(laden(&exec.pool, &files, now()).await.unwrap(), 2);
    // A restart with the same files loads nothing new; a comment (a notice in the header) is no change.
    assert_eq!(laden(&exec.pool, &files, now()).await.unwrap(), 0);
    let mit_vermerk: Vec<Datei> = files
        .iter()
        .map(|d| Datei {
            name: d.name.clone(),
            text: format!("# {}\n{}", decuma_regelwerk::XBRL_VERMERK, d.text),
        })
        .collect();
    assert_eq!(laden(&exec.pool, &mit_vermerk, now()).await.unwrap(), 0);

    files[0].text = files[0].text.replace("tage_nach_ende = 10", "tage_nach_ende = 11");
    let err = laden(&exec.pool, &files, now()).await.unwrap_err().to_string();
    assert!(
        err.contains("frist beispiel valid from 2025-01-01 is already loaded with other content"),
        "{err}"
    );
    let v = exec
        .query(query(
            "rule_data.valid",
            json!({ "art": "frist", "kennung": "beispiel", "datum": "2025-06-30" }),
        ))
        .await
        .unwrap();
    assert_eq!(v["inhalt"][0]["tage_nach_ende"], 10);

    // The operator switch of `decuma migrate` (DECUMA_RULE_DATA_REPLACE=1): the owner replaces a
    // changed pre-release version, unless a Meldung was released (Freigabe) since it was loaded.
    let owner = decuma_store::connect_with(db.owner.clone()).await.unwrap();
    let admin = decuma_store::connect_with(db.admin.clone()).await.unwrap();
    let ersetzt = decuma_regelwerk::ersetzen(&owner, &files, now()).await.unwrap();
    assert_eq!(ersetzt.len(), 1, "{ersetzt:?}");
    assert_eq!(laden(&exec.pool, &files, now()).await.unwrap(), 0);
    sqlx::query("insert into mandant (mandant_id, anzeigename, erstellt_am, mandantenart) values (gen_random_uuid(), 'Muster GmbH', now(), 'juristische_person')")
        .execute(&admin).await.unwrap();
    sqlx::query("insert into meldung_freigabe (mandant_id, id, meldung, version, hash, stand, werte, formular, formular_ab, stammdaten, actor, erstellt_am)
                 select mandant_id, gen_random_uuid(), 'ustva-2025-06', 1, sha256('x'), '{}', '{}', 'beispiel', '2025-01-01', '{}', '{}', now() from mandant")
        .execute(&admin).await.unwrap();
    files[0].text = files[0].text.replace("tage_nach_ende = 11", "tage_nach_ende = 12");
    let err = decuma_regelwerk::ersetzen(&owner, &files, now())
        .await
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("1 Freigabe(n) of a Meldung were given since it was loaded"),
        "{err}"
    );
    // Nothing changed, and the table is insert-only again.
    assert!(laden(&exec.pool, &files, now()).await.is_err());
    assert!(
        sqlx::query("update regelwerk_version set kennung = kennung")
            .execute(&owner)
            .await
            .is_err()
    );
    owner.close().await;
    admin.close().await;
    db.drop().await.unwrap();
}

/// A Nachtrag entry with `supersedes` changes what the reader returns for days a released Meldung
/// may rest on: loading it is refused once a Freigabe was given since the superseded entry's version
/// was loaded (the guard of DECUMA_RULE_DATA_REPLACE); before any Freigabe it loads.
#[tokio::test]
async fn a_superseding_nachtrag_is_refused_after_a_freigabe() {
    let (db, exec) = instance().await;
    laden(&exec.pool, &fixtures("beispiel"), now()).await.unwrap();
    let files = fixtures("beispiel");
    let nachtrag = |n: u8| Datei {
        name: format!("frist-beispiel_nachtrag_{n}-2025-01-01.toml"),
        text: files[0]
            .text
            .replace(
                "kennung = \"beispiel\"",
                &format!("kennung = \"beispiel_nachtrag_{n}\""),
            )
            .replace(
                "schluessel = \"abgabe\"\n",
                "schluessel = \"abgabe\"\nsupersedes = true\n",
            )
            .replace("tage_nach_ende = 10", "tage_nach_ende = 11"),
    };
    let mut mit = fixtures("beispiel");
    mit.push(nachtrag(1));
    assert_eq!(laden(&exec.pool, &mit, now()).await.unwrap(), 1);

    let admin = decuma_store::connect_with(db.admin.clone()).await.unwrap();
    sqlx::query("insert into mandant (mandant_id, anzeigename, erstellt_am, mandantenart) values (gen_random_uuid(), 'Muster GmbH', now(), 'juristische_person')")
        .execute(&admin).await.unwrap();
    sqlx::query("insert into meldung_freigabe (mandant_id, id, meldung, version, hash, stand, werte, formular, formular_ab, stammdaten, actor, erstellt_am)
                 select mandant_id, gen_random_uuid(), 'ustva-2025-06', 1, sha256('x'), '{}', '{}', 'beispiel', '2025-01-01', '{}', '{}', '2026-01-11T09:00:00Z' from mandant")
        .execute(&admin).await.unwrap();
    mit.push(nachtrag(2));
    let err = laden(&exec.pool, &mit, now()).await.unwrap_err().to_string();
    assert!(
        err.contains("supersedes abgabe") && err.contains("1 Freigabe(n)"),
        "{err}"
    );
    let n: i64 = sqlx::query_scalar("select count(*) from regelwerk_version where kennung = 'beispiel_nachtrag_2'")
        .fetch_one(&exec.pool)
        .await
        .unwrap();
    assert_eq!(n, 0);
    admin.close().await;
    db.drop().await.unwrap();
}
