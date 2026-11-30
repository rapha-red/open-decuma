//! Migration 1 (#126): the two artefacts for a tax audit (kb accounting/gobd-verfahrensdokumentation.md,
//! sections "Verfahrensdokumentation" and "Datenzugriff").
//!
//! - `verfahrensdokumentation.export`: the part of the Verfahrensdokumentation the product
//!   vouches for, each statement with the test of the repository that proves it and the version of
//!   the software, and the operator's part as a template; a flat OpenDocument text (.fodt).
//! - `check.export`: the data for the Datenüberlassung of a period, unverdichtet: Journal
//!   (Buchungen and their lines), Konten, Geschäftspartner, Rechnungen, the Belege as a list with
//!   their hashes, and a description of every table and column (kb: the voluntary index.xml
//!   standard is not available, its DTD only on request; IDEA reads CSV with a structure
//!   description, which is what this writes).

use chrono::NaiveDate;
use decuma_buchhaltung::journal::{self, Seite};
use decuma_commands::export::Datei;
use decuma_commands::{Command, Ctx, Error};
use decuma_core::{Betrag, Uuid};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// What the product vouches for, with the test that proves it (the build fails when a named test
/// no longer exists: test `jede_zusicherung_nennt_einen_bestehenden_test`).
pub const ZUSICHERUNGEN: [(&str, &str, &str); 9] = [
    (
        "Unveränderbarkeit",
        "Buchungen, Buchungszeilen, Belege und Einlieferungen werden nur angefügt; die Datenbank weist jede Änderung und jedes Löschen zurück.",
        "database_refuses_changes_to_the_records_of_the_journal_and_the_eingang",
    ),
    (
        "Command-Log",
        "Jede Änderung ist ein Eintrag im Command-Log, je Mandant mit einer Hash-Kette verkettet; ein unabhängiges Skript prüft die Kette.",
        "chains_are_independent_per_mandant_and_account_and_match_the_independent_script",
    ),
    (
        "Belegablage",
        "Jede Datei wird unverändert mit ihrem SHA-256 abgelegt; dieselbe Datei wird nicht doppelt zum Beleg.",
        "the_same_file_twice_follows_the_duplicates_setting_and_the_idempotency_key",
    ),
    (
        "Zugriffskontrolle",
        "Jeder Mandant sieht nur seine Daten (Zeilenschutz in der Datenbank); eine Person im Team arbeitet nur mit ihren Rechten.",
        "isolation_suite_passes_on_the_seeded_schema_and_catches_each_violation",
    ),
    (
        "Rechte im Team",
        "Ein Zugriff gilt mit seinen Rechten, bis er endet.",
        "a_team_member_works_within_the_capabilities_until_the_zugriff_ends",
    ),
    (
        "Korrekturen",
        "Eine Korrektur ist ein Storno und eine neue Buchung; schlägt die neue Buchung fehl, wird nichts geschrieben.",
        "korrektur_with_a_failing_replacement_writes_nothing",
    ),
    (
        "Freigabe",
        "Eine Meldung wird nur nach der Freigabe einer Person übermittelt, gebunden an den Hash genau der gezeigten Werte.",
        "freigabe_is_bound_to_the_hash_and_to_a_human",
    ),
    (
        "Eingang der Belege",
        "Belege kommen über die App, die Schnittstelle oder einen Kanal an und werden mit Herkunft und Zeitpunkt erfasst.",
        "path_of_the_goal_over_rest_and_cli_without_a_reading_port",
    ),
    (
        "Datenexport",
        "Der Export eines Mandanten enthält jede Tabelle, das Command-Log und die Belege und lässt sich aus den Dateien allein prüfen.",
        "export_of_the_seeded_mandant_has_every_table_and_verifies_from_the_files_alone",
    ),
];

/// The operator's part (kb: allgemeine Beschreibung, Anwender- und Betriebsdokumentation, internes
/// Kontrollsystem, Datensicherung), to complete by the Mandant.
const BETREIBER: [(&str, &str); 6] = [
    (
        "Zuständigkeiten",
        "Wer erfasst, wer prüft, wer gibt frei, wer vertritt wen.",
    ),
    (
        "Belegfluss",
        "Wie Belege ankommen, wo die Originale in Papier aufbewahrt werden und wie lange.",
    ),
    (
        "Internes Kontrollsystem",
        "Welche Prüfungen vor einer Freigabe stattfinden (Abstimmung der Bank, offene Posten, Kasse).",
    ),
    (
        "Datensicherung",
        "Wer den Export des Mandanten wie oft zieht und wo er aufbewahrt wird.",
    ),
    (
        "Betrieb",
        "Wo die Installation läuft, wer sie aktualisiert, welche Version eingesetzt ist.",
    ),
    (
        "Frühere Programme",
        "Welche Programme vorher eingesetzt wurden und wo deren Daten für die Aufbewahrungsfrist liegen.",
    ),
];

fn xml(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// The flat OpenDocument text of the Verfahrensdokumentation.
pub fn verfahrensdokumentation(mandant: &str, version: &str, stand: NaiveDate) -> String {
    let mut body = String::new();
    let p = |b: &mut String, style: &str, t: &str| {
        b.push_str(&format!("<text:p text:style-name=\"{style}\">{}</text:p>\n", xml(t)))
    };
    let h = |b: &mut String, level: u8, t: &str| {
        b.push_str(&format!("<text:h text:outline-level=\"{level}\">{}</text:h>\n", xml(t)))
    };
    h(&mut body, 1, &format!("Verfahrensdokumentation {mandant}"));
    p(
        &mut body,
        "P",
        &format!("Software: Decuma {version}. Stand: {}.", stand.format("%d.%m.%Y")),
    );
    h(&mut body, 2, "1. Was die Software zusichert");
    p(
        &mut body,
        "P",
        "Jede Zusicherung nennt den Test des Repositorys dieser Version, der sie belegt.",
    );
    for (titel, satz, test) in ZUSICHERUNGEN {
        h(&mut body, 3, titel);
        p(&mut body, "P", satz);
        p(&mut body, "P", &format!("Nachweis: Test {test}"));
    }
    h(&mut body, 2, "2. Teil des Betreibers (zu ergänzen)");
    for (titel, frage) in BETREIBER {
        h(&mut body, 3, titel);
        p(&mut body, "P", frage);
        p(&mut body, "P", "…");
    }
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<office:document xmlns:office=\"urn:oasis:names:tc:opendocument:xmlns:office:1.0\" xmlns:text=\"urn:oasis:names:tc:opendocument:xmlns:text:1.0\" office:version=\"1.3\" office:mimetype=\"application/vnd.oasis.opendocument.text\">\n<office:body><office:text>\n{body}</office:text></office:body></office:document>\n"
    )
}

pub use decuma_commands::chain::Leer;

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "PruefungDateien")]
pub struct Dateien {
    #[serde(rename = "files")]
    pub dateien: Vec<Datei>,
}

fn datei(name: &str, medientyp: &str, inhalt: &[u8]) -> Datei {
    use base64::Engine;
    Datei {
        dateiname: name.into(),
        medientyp: medientyp.into(),
        inhalt: base64::engine::general_purpose::STANDARD.encode(inhalt),
    }
}

pub struct VerfahrensdokumentationExportieren;

impl Command for VerfahrensdokumentationExportieren {
    const NAME: &'static str = "verfahrensdokumentation.export";
    const NUR_LESEND: bool = true;
    const DESCRIPTION: &'static str = "The Verfahrensdokumentation of the Mandant as an OpenDocument text: what the software vouches for, each statement with the test that proves it and the version, and the operator's part as a template.";
    type Payload = Leer;
    type Output = Dateien;
    async fn handle(_: Leer, ctx: &mut Ctx) -> Result<Dateien, Error> {
        let name: String = sqlx::query_scalar("select anzeigename from mandant")
            .fetch_one(ctx.db())
            .await?;
        let text = verfahrensdokumentation(&name, env!("CARGO_PKG_VERSION"), ctx.heute());
        Ok(Dateien {
            dateien: vec![datei(
                "verfahrensdokumentation.fodt",
                "application/vnd.oasis.opendocument.text",
                text.as_bytes(),
            )],
        })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PruefungPayload {
    #[serde(default)]
    pub betrieb_id: Option<Uuid>,
    pub von: NaiveDate,
    pub bis: NaiveDate,
}

/// One table as CSV (RFC 4180, every column as stored) and its columns with their types.
async fn tabelle(
    ctx: &mut Ctx,
    tabelle: &str,
    sql: &str,
    von: NaiveDate,
    bis: NaiveDate,
    betrieb: Uuid,
) -> Result<(String, Vec<(String, String)>), Error> {
    let mut typen: Vec<(String, String)> = sqlx::query_as(
        "select column_name::text, data_type::text from information_schema.columns where table_name = $1 order by ordinal_position",
    )
    .bind(tabelle)
    .fetch_all(ctx.db())
    .await?
    .into_iter()
    // The Mandant is the one exported; a Rechnung's own file is among the Belege.
    .filter(|(c, _): &(String, String)| c != "mandant_id" && !(tabelle == "rechnung" && c == "datei"))
    .collect();
    let mut rows: Vec<Value> = sqlx::query_scalar(sqlx::AssertSqlSafe(sql.to_string()))
        .bind(von)
        .bind(bis)
        .bind(betrieb)
        .fetch_all(ctx.db())
        .await?;
    // The mark of a Generalumkehr, and for each line its Verkehrszahlen by the one rule of the
    // reports (journal::verkehr): a marked line is a minus on the other side.
    if matches!(tabelle, "buchung" | "buchungszeile") {
        typen.push(("generalumkehr".into(), "boolean".into()));
    }
    if tabelle == "buchungszeile" {
        typen.push(("verkehr_soll".into(), "numeric".into()));
        typen.push(("verkehr_haben".into(), "numeric".into()));
        for r in &mut rows {
            let seite = if r["seite"] == "soll" {
                Seite::Soll
            } else {
                Seite::Haben
            };
            let betrag: Betrag = r["betrag"].to_string().trim_matches('"').parse().unwrap_or_default();
            let (so, ha) = journal::verkehr(seite, betrag, r["generalumkehr"] == Value::Bool(true));
            r["verkehr_soll"] = Value::String(format!("{so:.2}"));
            r["verkehr_haben"] = Value::String(format!("{ha:.2}"));
        }
    }
    let feld = |v: &Value| -> String {
        let t = match v {
            Value::Null => String::new(),
            Value::String(s) => s.clone(),
            x => x.to_string(),
        };
        if t.contains([',', '"', '\n', '\r']) {
            format!("\"{}\"", t.replace('"', "\"\""))
        } else {
            t
        }
    };
    let mut csv = typen.iter().map(|(c, _)| c.clone()).collect::<Vec<_>>().join(",") + "\r\n";
    for r in &rows {
        csv += &typen.iter().map(|(c, _)| feld(&r[c])).collect::<Vec<_>>().join(",");
        csv += "\r\n";
    }
    Ok((csv, typen))
}

pub struct PruefungExportieren;

impl Command for PruefungExportieren {
    const NAME: &'static str = "check.export";
    const NUR_LESEND: bool = true;
    const DESCRIPTION: &'static str = "The data of a period for a tax audit (Datenüberlassung), unverdichtet as CSV: Buchungen and Buchungszeilen, Konten, Geschäftspartner, Rechnungen, the Belege with their hashes, and the description of every table and column. Without the right \"Sieht Lohn\" a period with payroll is refused (never a partial file).";
    type Payload = PruefungPayload;
    type Output = Dateien;
    async fn replayed(out: Value, ctx: &mut Ctx) -> Result<Value, Error> {
        decuma_mandant::richtlinie::export_wiederholt(ctx, out).await
    }
    async fn handle(p: PruefungPayload, ctx: &mut Ctx) -> Result<Dateien, Error> {
        let betrieb = decuma_buchhaltung::betrieb(ctx, p.betrieb_id).await?;
        decuma_mandant::richtlinie::export_ohne_lohn_pruefen(ctx, betrieb, p.von, p.bis).await?;
        let im = "b.betrieb_id = $3 and b.datum between $1 and $2";
        let gu = "exists(select 1 from buchung_generalumkehr g where g.buchung_id = b.id)";
        let tabellen: [(&str, &str, String); 7] = [
            ("buchung", "Buchungen des Zeitraums", format!("select (to_jsonb(b) - 'mandant_id') || jsonb_build_object('generalumkehr', {gu}) from buchung b where {im} order by b.nummer")),
            (
                "buchungszeile",
                "Zeilen der Buchungen",
                format!("select (to_jsonb(z) - 'mandant_id') || jsonb_build_object('generalumkehr', {gu}) from buchungszeile z join buchung b on b.id = z.buchung_id where {im} order by b.nummer, z.pos"),
            ),
            (
                "buchung_beleg",
                "Verknüpfung von Buchung und Beleg",
                format!("select to_jsonb(x) - 'mandant_id' from buchung_beleg x join buchung b on b.id = x.buchung_id where {im} order by b.nummer"),
            ),
            (
                "beleg",
                "Belege der Buchungen (die Dateien selbst: beleg.export_zip)",
                format!("select distinct on (y.nummer) to_jsonb(y) - 'mandant_id' from beleg y join buchung_beleg x on x.beleg_id = y.id join buchung b on b.id = x.buchung_id where {im} order by y.nummer"),
            ),
            ("konto_eigen", "eigene Konten des Betriebs (die übrigen nennt der Kontenrahmen)", "select to_jsonb(k) - 'mandant_id' from konto_eigen k where k.betrieb_id = $3 and $1 <= $2 order by k.nummer".into()),
            ("geschaeftspartner", "Geschäftspartner", "select to_jsonb(g) - 'mandant_id' from geschaeftspartner g where $1 <= $2 and $3 = $3 order by g.id".into()),
            (
                "rechnung",
                "Rechnungen des Zeitraums",
                "select to_jsonb(r) - 'mandant_id' - 'datei' from rechnung r where r.betrieb_id = $3 and r.rechnungsdatum between $1 and $2 order by r.rechnungsdatum, r.id".into(),
            ),
        ];
        let mut dateien = vec![];
        let mut beschreibung = String::from(
            "datei,inhalt,spalte,typ\r\n,\"Diese Beschreibung ist nicht der amtliche Beschreibungsstandard für die Datenträgerüberlassung; sie nennt jede Datei, Spalte und ihren Typ.\",,\r\n",
        );
        for (t, inhalt, sql) in &tabellen {
            let (csv, typen) = tabelle(ctx, t, sql, p.von, p.bis, betrieb).await?;
            for (c, typ) in &typen {
                beschreibung += &format!("{t}.csv,{inhalt},{c},{typ}\r\n");
            }
            dateien.push(datei(&format!("{t}.csv"), "text/csv", csv.as_bytes()));
        }
        dateien.push(datei("beschreibung.csv", "text/csv", beschreibung.as_bytes()));
        Ok(Dateien { dateien })
    }
}

#[cfg(test)]
mod tests {
    /// Every guarantee names a test that exists in the repository (fn <name>).
    #[test]
    fn jede_zusicherung_nennt_einen_bestehenden_test() {
        let wurzel = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let mut quellen = String::new();
        for k in std::fs::read_dir(wurzel.join("crates")).unwrap() {
            for d in ["tests", "src"] {
                let dir = k.as_ref().unwrap().path().join(d);
                for f in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                    if f.path().extension().is_some_and(|e| e == "rs") {
                        quellen += &std::fs::read_to_string(f.path()).unwrap();
                    }
                }
            }
        }
        for (_, _, test) in super::ZUSICHERUNGEN {
            assert!(
                quellen.contains(&format!("fn {test}(")),
                "the Verfahrensdokumentation names test {test}, which does not exist"
            );
        }
    }
}
