//! The payroll cases the product does not settle yet, in one list: the app shows it, the query
//! `payroll.unsupported_cases` returns it, and `https://decuma.de/en/docs/reference/coverage` (the documentation
//! for agents) is generated from it with the Kennzahlen of the Lohnsteuer-Anmeldung left empty
//! (`regelwerk/formulardefinition-lsta-*.toml`, `typ = "nicht_unterstuetzt"`). Each case is refused
//! where it would be settled, with a neutral next step.

use decuma_commands::{Command, Ctx, Error, Kind, Sprache};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// (key, English, German).
pub const FAELLE: &[(&str, &str, &str)] = &[
    (
        "teilmonat",
        "Entry or exit inside a month",
        "Eintritt oder Austritt im Lauf eines Monats",
    ),
    (
        "sonstige_bezuege",
        "One-off payments and other sonstige Bezüge",
        "Einmalzahlungen und andere sonstige Bezüge",
    ),
    ("sachbezuege", "Sachbezüge", "Sachbezüge"),
    (
        "stundenlohn",
        "Hourly wages and a pay that changes from month to month",
        "Stundenlohn und von Monat zu Monat schwankendes Entgelt",
    ),
    ("versorgungsbezuege", "Versorgungsbezüge", "Versorgungsbezüge"),
    (
        "mehrere_beschaeftigungen",
        "Several employments of one person (also in the Übergangsbereich)",
        "Mehrere Beschäftigungen einer Person (auch im Übergangsbereich)",
    ),
    (
        "freiwillig_privat_versichert",
        "An Angestellte who is voluntarily or privately insured",
        "Eine freiwillig oder privat versicherte Angestellte",
    ),
    (
        "auszubildende",
        "Auszubildende, working students, Praktikanten",
        "Auszubildende, Werkstudenten, Praktikanten",
    ),
    (
        "rentner",
        "Pensioners (Altersrentner) and Altersteilzeit",
        "Altersrentner und Altersteilzeit",
    ),
    (
        "kurzfristig",
        "Kurzfristige Beschäftigung",
        "Kurzfristige Beschäftigung",
    ),
    (
        "privathaushalt",
        "A Minijob in a private household",
        "Minijob im Privathaushalt",
    ),
    (
        "minijob_ueberschreitung",
        "A Minijob month above the Geringfügigkeitsgrenze",
        "Ein Minijob-Monat über der Geringfügigkeitsgrenze",
    ),
    (
        "minijob_besteuerung",
        "A Minijob taxed by the Lohnsteuerabzugsmerkmale or at 20 percent, or a Pauschsteuer passed on to the employee",
        "Ein Minijob mit Besteuerung nach den Lohnsteuerabzugsmerkmalen oder mit 20 Prozent, oder eine auf den Arbeitnehmer abgewälzte Pauschsteuer",
    ),
    (
        "midijob_teilversichert",
        "A pay in the Übergangsbereich without every branch of insurance, in Sachsen, or with Beitragsabschläge for children",
        "Ein Entgelt im Übergangsbereich ohne alle Versicherungszweige, in Sachsen oder mit Beitragsabschlägen für Kinder",
    ),
    (
        "geschaeftsfuehrer_beschaeftigt",
        "The Umlagen of a Geschäftsführer who is a Beschäftigter",
        "Die Umlagen eines Geschäftsführers, der Beschäftigter ist",
    ),
    (
        "kirchensteuer_sonder",
        "Another denomination than ev and rk, a Kappung or a Mindestkirchensteuer",
        "Eine andere Konfession als ev und rk, eine Kappung oder eine Mindestkirchensteuer",
    ),
    (
        "lohnzahlung_ausserhalb",
        "A Lohnzahlung on a day outside the month it settles",
        "Eine Lohnzahlung an einem Tag außerhalb des abgerechneten Monats",
    ),
    (
        "korrektur_vorjahr",
        "A correction in a closed calendar year",
        "Eine Korrektur in einem abgeschlossenen Kalenderjahr",
    ),
    (
        "aag_erstattung",
        "The reimbursement application of the Umlagen (AAG)",
        "Der Erstattungsantrag nach dem Aufwendungsausgleichsgesetz",
    ),
    (
        "uebermittlung_sv",
        "Any transmission to the Sozialversicherung: the person types the prepared reports into the SV-Meldeportal",
        "Jede Übermittlung an die Sozialversicherung: die vorbereiteten Meldungen tippt die Person in das SV-Meldeportal",
    ),
    (
        "elstam_abruf",
        "The retrieval of the ELStAM by program: the person reads them in the official portal and records them",
        "Der Abruf der ELStAM per Programm: die Person liest sie im amtlichen Portal und trägt sie ein",
    ),
];

#[derive(Serialize, schemars::JsonSchema)]
pub struct UnsupportedCase {
    /// `case` (refused when it occurs) or `kennzahl` (a Kennzahl of the Lohnsteuer-Anmeldung left empty).
    pub kind: String,
    pub key: String,
    pub text: String,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct UnsupportedCases {
    pub cases: Vec<UnsupportedCase>,
}

/// The list from the cases above and the entries of the Formulardefinition (its `eintrag` array).
pub fn liste(formular: &[Value], sp: Sprache) -> Vec<UnsupportedCase> {
    let mut out: Vec<UnsupportedCase> = FAELLE
        .iter()
        .map(|(k, en, de)| UnsupportedCase {
            kind: "case".into(),
            key: (*k).into(),
            text: sp.pick(en, de).into(),
        })
        .collect();
    for e in formular.iter().filter(|e| e["typ"] == "nicht_unterstuetzt") {
        out.push(UnsupportedCase {
            kind: "kennzahl".into(),
            key: e["schluessel"].as_str().unwrap_or_default().into(),
            text: format!(
                "{}: {}",
                e["bezeichnung"].as_str().unwrap_or_default(),
                e["grund"].as_str().unwrap_or_default()
            ),
        });
    }
    out
}

/// The generated documentation (German, as the kb and the forms are).
pub fn markdown(formular: &[Value]) -> String {
    let mut s = String::from("### Fälle\n\n| Schlüssel | Fall |\n|---|---|\n");
    for x in liste(formular, Sprache::De).iter().filter(|x| x.kind == "case") {
        s.push_str(&format!("| {} | {} |\n", x.key, x.text));
    }
    s.push_str(
        "\n### Lohnsteuer-Anmeldung 2026: Kennzahlen, die leer bleiben\n\n| Kennzahl | Zeile und Grund |\n|---|---|\n",
    );
    for x in liste(formular, Sprache::De).iter().filter(|x| x.kind == "kennzahl") {
        s.push_str(&format!("| {} | {} |\n", x.key, x.text));
    }
    s
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UnsupportedPayload {}

pub struct UnsupportedQuery;

impl Command for UnsupportedQuery {
    const NAME: &'static str = "payroll.unsupported_cases";
    const DESCRIPTION: &'static str = "The payroll cases the product does not settle yet (each is refused where it occurs) and the Kennzahlen of the Lohnsteuer-Anmeldung that stay empty. Settle these outside the product.";
    const KIND: Kind = Kind::Query;
    type Payload = UnsupportedPayload;
    type Output = UnsupportedCases;
    async fn handle(_: UnsupportedPayload, ctx: &mut Ctx) -> Result<UnsupportedCases, Error> {
        let v: Option<Value> = sqlx::query_scalar(
            "select inhalt from regelwerk_version where art = 'formulardefinition' and kennung = $1 order by gueltig_ab desc limit 1",
        )
        .bind(crate::anmeldung::FORMULAR)
        .fetch_optional(ctx.db())
        .await?;
        let formular = v.and_then(|v| v.as_array().cloned()).unwrap_or_default();
        Ok(UnsupportedCases {
            cases: liste(&formular, ctx.sprache),
        })
    }
}

#[test]
fn docs_sind_aus_der_liste_erzeugt() {
    let alle = decuma_regelwerk::inhalte(&decuma_regelwerk::eingebaut());
    let f = alle
        .iter()
        .find(|v| v.1 == crate::anmeldung::FORMULAR)
        .expect("Formulardefinition LStA");
    let md = markdown(f.3.as_array().unwrap());
    assert!(md.contains("| 41 |"), "an empty Kennzahl is listed: {md}");
    abschnitt_pruefen("lohn", &md);
}

/// The section `name` of the Abdeckung page between its markers, in both languages (the tables
/// stay German in the English page): compared with `text`, or rewritten with it under
/// UPDATE_SNAPSHOTS=1.
#[cfg(test)]
fn abschnitt_pruefen(name: &str, text: &str) {
    for lang in ["de", "en"] {
        let pfad = format!(
            "{}/../../docs/src/content/docs/{lang}/referenz/abdeckung.md",
            env!("CARGO_MANIFEST_DIR")
        );
        let doc = std::fs::read_to_string(&pfad).unwrap_or_default();
        let (start, ende) = (
            format!("<!-- generated:{name} -->\n"),
            format!("<!-- /generated:{name} -->"),
        );
        let a = doc.find(&start).expect("start marker") + start.len();
        let e = doc.find(&ende).expect("end marker");
        if std::env::var("UPDATE_SNAPSHOTS").is_ok() {
            std::fs::write(&pfad, format!("{}{text}{}", &doc[..a], &doc[e..])).unwrap();
        } else {
            assert_eq!(
                &doc[a..e],
                text,
                "UPDATE_SNAPSHOTS=1 rewrites the section {name} of {pfad}"
            );
        }
    }
}
