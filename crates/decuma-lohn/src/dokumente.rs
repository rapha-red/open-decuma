//! The documents of payroll (#133 block 5; kb lohn/lohnsteuer-anmeldung-und-bescheinigungen.md,
//! "Lohnkonto" and "Entgeltbescheinigung"): the Entgeltbescheinigung of each person and month with
//! every item of § 1 EBV marked by its number, and the Lohnkonto of each person and calendar year
//! (§ 41 EStG, § 4 LStDV). Both are rendered on the server when the month is settled, stored in the
//! Belegablage with the run and never rendered again; their data come through the same queries.

use chrono::{Datelike, NaiveDate};
use decuma_commands::export::{self, Kopf};
use decuma_commands::{Code, Command, Ctx, Error, Kind, Sprache};
use decuma_core::Uuid;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::befehle::{Stand, internal, monat_parse, monatsende};
use crate::lohnsteuer::{Konfession, Merkmale};
use crate::monat::{Abrechnung, Art};
use crate::sv::{Krankenversicherung, Zweig};

/// One item of a document: the provision that requires it, the label, the value as stored.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[schemars(rename = "PayrollDocumentItem")]
pub struct Item {
    /// The provision, for example "§ 1 Abs. 1 Nr. 7 EBV".
    pub provision: String,
    pub label: String,
    /// Amounts with two places, days as YYYY-MM-DD; empty when the master data lack it.
    pub value: String,
}

/// What the Entgeltbescheinigung of one person reads besides the Abrechnung.
pub struct Kontext<'a> {
    pub arbeitgeber: &'a str,
    pub arbeitgeber_anschrift: &'a str,
    pub name: &'a str,
    pub stand: &'a Stand,
    /// The Einzugsstelle by name.
    pub einzugsstelle: Option<&'a str>,
    pub monat: NaiveDate,
}

fn betrag(x: Decimal) -> String {
    format!("{:.2}", x.round_dp(2))
}

/// Steuertage and Sozialversicherungstage of § 1 Abs. 1 Nr. 6 EBV (kb lohnsteuer-anmeldung-und-
/// bescheinigungen.md, "Was die Verordnung offen lässt", Nr. 1): 30 for a full month (§ 1 Abs. 1
/// BVV, H 39b.5 LStH), else the calendar days of the employment in the month.
pub fn steuertage(monat: NaiveDate, beginn: NaiveDate, ende: Option<NaiveDate>) -> u32 {
    let (erster, letzter) = (monat.with_day(1).unwrap(), monatsende(monat));
    let von = beginn.max(erster);
    let bis = ende.map_or(letzter, |e| e.min(letzter));
    if von == erster && bis == letzter {
        30
    } else {
        (bis - von).num_days().max(-1) as u32 + 1
    }
}

/// The person is under 23 in the month: not after the month of the 23rd birthday (§ 55 Abs. 3
/// Satz 1 SGB XI).
pub fn unter_23(geburtsdatum: NaiveDate, monat: NaiveDate) -> bool {
    let g = geburtsdatum + chrono::Months::new(23 * 12);
    (g.year(), g.month()) >= (monat.year(), monat.month())
}

/// The Kennziffer zur Pflegeversicherung (§ 1 Abs. 1 Nr. 9 EBV; kb, Nr. 2): 0 for the Zuschlag of
/// the childless, 1 to 5 for the children under 25 (at most 5, also under 23); the Verordnung gives
/// no number for a proven Elterneigenschaft without a child under 25 or for the childless under 23:
/// words only, no number.
pub fn pv_kennziffer(kinderlos_ueber_23: bool, kinder_unter_25: u32, unter_23: bool) -> String {
    if kinder_unter_25 > 0 {
        kinder_unter_25.min(5).to_string()
    } else if kinderlos_ueber_23 {
        "0 (Beitragszuschlag für Kinderlose)".into()
    } else if unter_23 {
        "ohne Beitragszuschlag für Kinderlose".into()
    } else {
        "Elterneigenschaft nachgewiesen".into()
    }
}

/// Freibetrag and Hinzurechnungsbetrag of the ELStAM by year and month (§ 1 Abs. 1 Nr. 7 EBV, "nach
/// Jahr und Monat"; kb, Nr. 3), those that are set.
pub fn freibetrag_items(m: &Merkmale) -> Vec<(&'static str, Decimal)> {
    [
        ("Steuerfreibetrag Jahr", m.freibetrag_jahr),
        ("Steuerfreibetrag Monat", m.freibetrag_monat),
        ("Hinzurechnungsbetrag Jahr", m.hinzurechnungsbetrag_jahr),
        ("Hinzurechnungsbetrag Monat", m.hinzurechnungsbetrag_monat),
    ]
    .into_iter()
    .filter(|x| !x.1.is_zero())
    .collect()
}

/// The items of § 1 EBV for one person and month, in the order of the Verordnung; an item that does
/// not apply to the person is absent (Übergangsbereich, Mehrfachbeschäftigung, further Bezüge: not
/// settled by the run).
pub fn entgeltbescheinigung(k: &Kontext, a: &Abrechnung) -> Vec<Item> {
    let s = k.stand;
    let mut out = Vec::new();
    let mut push = |nr: &str, label: &str, value: String| {
        out.push(Item {
            provision: if nr.starts_with('§') {
                nr.into()
            } else {
                format!("§ 1 {nr} EBV")
            },
            label: label.into(),
            value,
        })
    };
    let minijob = s.art == Art::Minijob;
    let keys = (!minijob).then(|| crate::schluessel::keys(s, None)).flatten();
    let sv = minijob || keys.is_some();
    let zweig = |namen: &[Zweig]| -> Option<Decimal> {
        let z: Vec<_> = a.beitraege.zeilen.iter().filter(|z| namen.contains(&z.zweig)).collect();
        (!z.is_empty()).then(|| z.iter().map(|z| z.arbeitnehmer).sum())
    };
    push("Abs. 1 Nr. 1", "Name des Arbeitgebers", k.arbeitgeber.into());
    push(
        "Abs. 1 Nr. 1",
        "Anschrift des Arbeitgebers",
        k.arbeitgeber_anschrift.into(),
    );
    push("Abs. 1 Nr. 2", "Name des Arbeitnehmers", k.name.into());
    push(
        "Abs. 1 Nr. 2",
        "Anschrift des Arbeitnehmers",
        s.postal_address.clone().unwrap_or_default(),
    );
    push(
        "Abs. 1 Nr. 2",
        "Geburtsdatum",
        s.geburtsdatum.map(|d| d.to_string()).unwrap_or_default(),
    );
    if sv {
        push(
            "Abs. 1 Nr. 3",
            "Versicherungsnummer",
            s.versicherungsnummer.clone().unwrap_or_default(),
        );
    }
    push("Abs. 1 Nr. 4", "Beginn der Beschäftigung", s.beginn.to_string());
    if let Some(e) = s.ende.filter(|e| *e <= monatsende(k.monat)) {
        push("Abs. 1 Nr. 5", "Ende der Beschäftigung", e.to_string());
    }
    let ende = monatsende(k.monat);
    push(
        "Abs. 1 Nr. 6",
        "Abrechnungszeitraum",
        format!("{} bis {}", k.monat.format("%d.%m.%Y"), ende.format("%d.%m.%Y")),
    );
    let tage = steuertage(k.monat, s.beginn, s.ende).to_string();
    push("Abs. 1 Nr. 6", "Steuertage", tage.clone());
    if sv {
        push("Abs. 1 Nr. 6", "Sozialversicherungstage", tage);
    }
    if !minijob {
        let m = &s.lohnsteuer;
        push("Abs. 1 Nr. 7", "Steuerklasse", m.steuerklasse.to_string());
        if let Some(f) = m.faktor {
            push("Abs. 1 Nr. 7", "Faktor", f.to_string());
        }
        push(
            "Abs. 1 Nr. 7",
            "Zahl der Kinderfreibeträge",
            m.kinderfreibetraege.normalize().to_string(),
        );
        push(
            "Abs. 1 Nr. 7",
            "Merkmal für den Kirchensteuerabzug",
            match m.konfession {
                Some(Konfession::Ev) => "ev".into(),
                Some(Konfession::Rk) => "rk".into(),
                None => "keines".into(),
            },
        );
        for (label, x) in freibetrag_items(m) {
            push("Abs. 1 Nr. 7", label, betrag(x));
        }
        push(
            "Abs. 1 Nr. 7",
            "Steuer-Identifikationsnummer",
            s.identifikationsnummer.clone().unwrap_or_default(),
        );
    }
    if sv {
        let bgr = a
            .minijob
            .as_ref()
            .map_or(a.beitraege.beitragsgruppe.clone(), |m| m.beitragsgruppe.clone());
        push("Abs. 1 Nr. 8", "Beitragsgruppenschlüssel", bgr);
        push(
            "Abs. 1 Nr. 8",
            "Einzugsstelle",
            k.einzugsstelle.unwrap_or_default().to_string(),
        );
    }
    if !minijob && s.sv.krankenversicherung == Krankenversicherung::Pflicht && keys.is_some() {
        push(
            "Abs. 1 Nr. 9",
            "Kennziffer zur Pflegeversicherung",
            // Neither childless over 23 nor children: without the day of birth it is not known
            // whether the person is under 23, so the item is left empty.
            match (s.sv.kinderlos_ueber_23 || s.sv.kinder_unter_25 > 0, s.geburtsdatum) {
                (true, _) => pv_kennziffer(s.sv.kinderlos_ueber_23, s.sv.kinder_unter_25, false),
                (false, Some(g)) => pv_kennziffer(false, 0, unter_23(g, k.monat)),
                (false, None) => String::new(),
            },
        );
    }
    let wirkung = if minijob {
        "pauschal besteuerte Bezüge, Sozialversicherungsbruttoentgelt, Gesamtbruttoentgelt"
    } else if sv {
        "steuerpflichtiger Arbeitslohn, Sozialversicherungsbruttoentgelt, Gesamtbruttoentgelt"
    } else {
        "steuerpflichtiger Arbeitslohn, Gesamtbruttoentgelt"
    };
    push(
        "Abs. 2 Nr. 1",
        &format!("Gehalt, laufend; wirkt auf: {wirkung}"),
        betrag(a.brutto),
    );
    if minijob {
        push(
            "Abs. 2 Nr. 2",
            "Pauschal besteuerte Bezüge (§ 40a Abs. 2 EStG)",
            betrag(a.brutto),
        );
    } else {
        push(
            "Abs. 2 Nr. 2",
            "Steuerpflichtiger Arbeitslohn, laufend",
            betrag(a.brutto),
        );
        push(
            "Abs. 2 Nr. 2",
            "Steuerpflichtiger Arbeitslohn, sonstige Bezüge",
            betrag(Decimal::ZERO),
        );
    }
    if sv {
        push("Abs. 2 Nr. 2", "Sozialversicherungsbruttoentgelt", betrag(a.brutto));
    }
    push("Abs. 2 Nr. 2", "Gesamtbruttoentgelt", betrag(a.brutto));
    if !minijob {
        push("Abs. 2 Nr. 3", "Lohnsteuer", betrag(a.lohnsteuer));
        if s.lohnsteuer.konfession.is_some() {
            push("Abs. 2 Nr. 3", "Kirchensteuer", betrag(a.kirchensteuer));
        }
        push("Abs. 2 Nr. 3", "Solidaritätszuschlag", betrag(a.solidaritaetszuschlag));
    }
    for (label, z) in [
        (
            "Arbeitnehmerbeitrag Krankenversicherung",
            zweig(&[Zweig::Krankenversicherung, Zweig::Zusatzbeitrag]),
        ),
        (
            "Arbeitnehmerbeitrag Rentenversicherung",
            match &a.minijob {
                Some(m) if !m.rentenversicherung_arbeitnehmer.is_zero() => Some(m.rentenversicherung_arbeitnehmer),
                Some(_) => None,
                None => zweig(&[Zweig::Rentenversicherung]),
            },
        ),
        (
            "Arbeitnehmerbeitrag Pflegeversicherung",
            zweig(&[Zweig::Pflegeversicherung, Zweig::ZuschlagKinderlose]),
        ),
        (
            "Arbeitnehmerbeitrag Arbeitsförderung",
            zweig(&[Zweig::Arbeitslosenversicherung]),
        ),
    ] {
        if let Some(x) = z {
            push("Abs. 2 Nr. 3", label, betrag(x));
        }
    }
    push("Abs. 2 Nr. 4", "Nettoentgelt", betrag(a.nettolohn));
    let mut zuschuss = Decimal::ZERO;
    if let Some(z) = &a.beitraege.zuschuss {
        zuschuss += z.gesamt;
        push(
            "Abs. 2 Nr. 5",
            "Arbeitgeberzuschuss zur Kranken- und Pflegeversicherung",
            betrag(z.gesamt),
        );
    }
    if let Some((z, _)) = a.beitraege.zuschuss_versorgung {
        zuschuss += z;
        push(
            "Abs. 2 Nr. 5",
            "Arbeitgeberanteil berufsständische Versorgungseinrichtung",
            betrag(z),
        );
    }
    push("Abs. 2 Nr. 7", "Auszahlungsbetrag", betrag(a.nettolohn + zuschuss));
    // Not an item of § 1 EBV: the mark of a Lohnsteuer computed under a transition rule.
    for n in &a.notes {
        push("§ 41c Abs. 1 Satz 1 Nr. 2 EStG", "Hinweis", n.text_de.clone());
    }
    out
}

/// The items of § 1 EBV that apply and are empty: the master data lack them.
pub fn fehlend(items: &[Item]) -> Vec<String> {
    items
        .iter()
        .filter(|i| i.value.trim().is_empty())
        .map(|i| i.label.clone())
        .collect()
}

/// The marking § 1 Abs. 4 EBV requires.
pub const KENNZEICHNUNG: &str = "Bescheinigung nach § 108 Abs. 3 Satz 1 der Gewerbeordnung";

fn pdf(kopf: Vec<String>, kopfzeile: &[&str], zeilen: Vec<Vec<String>>) -> Vec<u8> {
    let mut rows = vec![kopfzeile.iter().map(|s| s.to_string()).collect::<Vec<_>>()];
    rows.extend(zeilen);
    export::pdf(&Kopf { zeilen: kopf }, &rows, true)
}

pub fn entgeltbescheinigung_pdf(k: &Kontext, items: &[Item]) -> Vec<u8> {
    pdf(
        vec![
            format!("Entgeltbescheinigung {}", Sprache::De.monat(k.monat)),
            KENNZEICHNUNG.into(),
            format!("{}, {}", k.arbeitgeber, k.name),
        ],
        &["Vorschrift", "Angabe", "Wert"],
        items
            .iter()
            .map(|i| vec![i.provision.clone(), i.label.clone(), i.value.clone()])
            .collect(),
    )
}

// ---------- Lohnkonto ----------

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LohnkontoPayload {
    #[serde(rename = "employee_id")]
    pub arbeitnehmer_id: Uuid,
    #[serde(rename = "year")]
    pub jahr: i32,
}

/// One Lohnzahlung on the Lohnkonto (§ 4 Abs. 2 LStDV): the settled Abrechnung of a month,
/// contributions as the Arbeitnehmer's shares per branch, the Lohnsteuerabzugsmerkmale it used.
#[derive(Serialize, schemars::JsonSchema, Default)]
pub struct LohnkontoZeile {
    /// The Lohnzahlungszeitraum (YYYY-MM).
    #[serde(rename = "month")]
    pub monat: String,
    pub lohnzahlung: Option<NaiveDate>,
    /// Arbeitslohn (Barlohn; the run pays no Sachbezüge).
    pub brutto: Decimal,
    pub lohnsteuer: Decimal,
    pub solidaritaetszuschlag: Decimal,
    pub kirchensteuer: Decimal,
    pub krankenversicherung: Decimal,
    pub rentenversicherung: Decimal,
    pub arbeitslosenversicherung: Decimal,
    pub pflegeversicherung: Decimal,
    pub nettolohn: Decimal,
    /// Pauschal besteuerte Bezüge (§ 40a Abs. 2 EStG, Minijob) and the Pauschsteuer on them.
    pub pauschal_besteuert: Decimal,
    pub pauschsteuer: Decimal,
    /// The Lohnsteuerabzugsmerkmale the month used and the day they were read.
    pub lohnsteuerabzugsmerkmale: Option<Merkmale>,
    pub elstam_read_on: Option<NaiveDate>,
    /// The notes of the Abrechnung (a Lohnsteuer computed under a transition rule).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<crate::lohnsteuer::Note>,
}

/// A stored document by its file in the Belegablage (download at GET /v1/files/{hash}).
#[derive(Clone, Serialize, schemars::JsonSchema)]
#[schemars(rename = "PayrollDocumentFile")]
pub struct Datei {
    pub hash: String,
    pub file_name: String,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Lohnkonto {
    #[serde(rename = "employee_id")]
    pub arbeitnehmer_id: Uuid,
    pub personalnummer: i32,
    pub name: String,
    #[serde(rename = "year")]
    pub jahr: i32,
    /// § 4 Abs. 1 Nr. 1 LStDV: day of birth, residence and the allgemeine Besteuerungsmerkmale of
    /// the newest state.
    #[serde(rename = "date_of_birth")]
    pub geburtsdatum: Option<NaiveDate>,
    pub postal_address: Option<String>,
    pub identifikationsnummer: Option<String>,
    #[serde(rename = "rows")]
    pub zeilen: Vec<LohnkontoZeile>,
    /// The sums of the year (`monat` is the year, no Lohnzahlung).
    #[serde(rename = "total")]
    pub summe: LohnkontoZeile,
    /// End of the retention: the sixth calendar year after the last Lohnzahlung entered (§ 41 Abs. 1
    /// Satz 9 EStG). The records cannot be deleted before.
    pub retain_until: Option<NaiveDate>,
    /// The PDF stored with the newest run of the year that settled this person.
    pub file: Option<Datei>,
}

/// The end of the retention of a Lohnkonto whose last Lohnzahlung lies in `jahr`.
pub fn aufbewahren_bis(letzte_lohnzahlung: NaiveDate) -> NaiveDate {
    NaiveDate::from_ymd_opt(letzte_lohnzahlung.year() + 6, 12, 31).unwrap()
}

pub(crate) async fn lohnkonto(ctx: &mut Ctx, arbeitnehmer_id: Uuid, jahr: i32) -> Result<Lohnkonto, Error> {
    let a: Option<(i32, String, Uuid)> =
        sqlx::query_as("select personalnummer, name, betrieb_id from arbeitnehmer where id = $1")
            .bind(arbeitnehmer_id)
            .fetch_optional(ctx.db())
            .await?;
    let (nr, name, b) =
        a.ok_or_else(|| Error::new(Code::NotFound, "no such Arbeitnehmer").de("Diesen Arbeitnehmer gibt es nicht."))?;
    let laeufe: Vec<(NaiveDate, NaiveDate, Value, Value)> = sqlx::query_as(
        "select l.monat, l.lohnzahlung, l.ergebnis, l.eingaben from lohnlauf l where l.betrieb_id = $1
           and extract(year from l.monat) = $2
           and not exists (select 1 from lohnlauf_korrektur k where k.lohnlauf_id = l.id) order by l.monat",
    )
    .bind(b)
    .bind(jahr as f64)
    .fetch_all(ctx.db())
    .await?;
    let stand: Option<Value> = sqlx::query_scalar(
        "select daten from arbeitnehmer_stand where arbeitnehmer_id = $1 order by gueltig_ab desc, nr desc limit 1",
    )
    .bind(arbeitnehmer_id)
    .fetch_optional(ctx.db())
    .await?;
    let stand: Option<Stand> = stand.map(serde_json::from_value).transpose().map_err(internal)?;
    let d = |v: &Value| -> Decimal { v.as_str().and_then(|x| x.parse().ok()).unwrap_or_default() };
    let mut summe = LohnkontoZeile {
        monat: jahr.to_string(),
        ..Default::default()
    };
    let mut zeilen = Vec::new();
    for (monat, lohnzahlung, e, eingaben) in laeufe {
        let Some(x) = e["abrechnungen"]
            .as_array()
            .and_then(|v| v.iter().find(|x| x["nr"].as_i64() == Some(nr as i64)))
        else {
            continue;
        };
        let st: Option<Stand> = eingaben["personen"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|p| p["arbeitnehmer_id"].as_str() == Some(&arbeitnehmer_id.to_string()))
            .and_then(|p| serde_json::from_value(p["stand"].clone()).ok());
        let zweig = |namen: &[&str]| -> Decimal {
            x["beitraege"]["zeilen"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|z| namen.iter().any(|n| z["zweig"] == *n))
                .map(|z| d(&z["arbeitnehmer"]))
                .sum()
        };
        let minijob = x["minijob"].is_object();
        let z = LohnkontoZeile {
            monat: monat.format("%Y-%m").to_string(),
            lohnzahlung: Some(lohnzahlung),
            brutto: d(&x["brutto"]),
            lohnsteuer: d(&x["lohnsteuer"]),
            solidaritaetszuschlag: d(&x["solidaritaetszuschlag"]),
            kirchensteuer: d(&x["kirchensteuer"]),
            krankenversicherung: zweig(&["Krankenversicherung", "Zusatzbeitrag"]),
            rentenversicherung: if minijob {
                d(&x["minijob"]["rentenversicherung_arbeitnehmer"])
            } else {
                zweig(&["Rentenversicherung"])
            },
            arbeitslosenversicherung: zweig(&["Arbeitslosenversicherung"]),
            pflegeversicherung: zweig(&["Pflegeversicherung", "ZuschlagKinderlose"]),
            nettolohn: d(&x["nettolohn"]),
            pauschal_besteuert: if minijob { d(&x["brutto"]) } else { Decimal::ZERO },
            pauschsteuer: d(&x["minijob"]["pauschsteuer"]),
            lohnsteuerabzugsmerkmale: st
                .as_ref()
                .filter(|s| s.art != Art::Minijob)
                .map(|s| s.lohnsteuer.clone()),
            elstam_read_on: st
                .as_ref()
                .filter(|s| s.art != Art::Minijob)
                .map(|s| s.elstam_abgerufen_am),
            notes: serde_json::from_value(x["notes"].clone()).unwrap_or_default(),
        };
        summe.brutto += z.brutto;
        summe.lohnsteuer += z.lohnsteuer;
        summe.solidaritaetszuschlag += z.solidaritaetszuschlag;
        summe.kirchensteuer += z.kirchensteuer;
        summe.krankenversicherung += z.krankenversicherung;
        summe.rentenversicherung += z.rentenversicherung;
        summe.arbeitslosenversicherung += z.arbeitslosenversicherung;
        summe.pflegeversicherung += z.pflegeversicherung;
        summe.nettolohn += z.nettolohn;
        summe.pauschal_besteuert += z.pauschal_besteuert;
        summe.pauschsteuer += z.pauschsteuer;
        zeilen.push(z);
    }
    let file: Option<(Vec<u8>, String)> = sqlx::query_as(
        "select d.hash, d.dateiname from lohn_dokument d join lohnlauf l on l.id = d.lohnlauf_id
          where d.arbeitnehmer_id = $1 and d.art = 'lohnkonto' and d.zeitraum = $2
            and not exists (select 1 from lohnlauf_korrektur k where k.lohnlauf_id = l.id)
          order by l.monat desc limit 1",
    )
    .bind(arbeitnehmer_id)
    .bind(jahr.to_string())
    .fetch_optional(ctx.db())
    .await?;
    Ok(Lohnkonto {
        arbeitnehmer_id,
        personalnummer: nr,
        name,
        jahr,
        geburtsdatum: stand.as_ref().and_then(|s| s.geburtsdatum),
        postal_address: stand.as_ref().and_then(|s| s.postal_address.clone()),
        identifikationsnummer: stand.as_ref().and_then(|s| s.identifikationsnummer.clone()),
        retain_until: zeilen.iter().filter_map(|z| z.lohnzahlung).max().map(aufbewahren_bis),
        zeilen,
        summe,
        file: file.map(|(h, n)| Datei {
            hash: hex::encode(h),
            file_name: n,
        }),
    })
}

pub fn lohnkonto_pdf(arbeitgeber: &str, k: &Lohnkonto) -> Vec<u8> {
    let tag = |d: Option<NaiveDate>| d.map(|d| d.format("%d.%m.%Y").to_string()).unwrap_or_default();
    let zeile = |z: &LohnkontoZeile| {
        let m = z.lohnsteuerabzugsmerkmale.as_ref();
        vec![
            z.monat.clone(),
            z.lohnzahlung.map(|d| d.to_string()).unwrap_or_default(),
            m.map(|m| {
                format!(
                    "{} / {} / {}",
                    m.steuerklasse,
                    m.kinderfreibetraege.normalize(),
                    match m.konfession {
                        Some(Konfession::Ev) => "ev",
                        Some(Konfession::Rk) => "rk",
                        None => "-",
                    }
                )
            })
            .unwrap_or_default(),
            z.elstam_read_on.map(|d| d.to_string()).unwrap_or_default(),
            betrag(z.brutto),
            betrag(z.lohnsteuer),
            betrag(z.solidaritaetszuschlag),
            betrag(z.kirchensteuer),
            betrag(z.krankenversicherung),
            betrag(z.rentenversicherung),
            betrag(z.arbeitslosenversicherung),
            betrag(z.pflegeversicherung),
            betrag(z.pauschal_besteuert),
            betrag(z.pauschsteuer),
            betrag(z.nettolohn),
        ]
    };
    let mut zeilen: Vec<Vec<String>> = k.zeilen.iter().map(zeile).collect();
    zeilen.push(zeile(&k.summe));
    pdf(
        vec![
            format!("Lohnkonto {} (§ 41 EStG, § 4 LStDV)", k.jahr),
            format!("{arbeitgeber}, Personalnummer {}", k.personalnummer),
            format!(
                "{}, geboren am {}, {}, Steuer-IdNr. {}",
                k.name,
                tag(k.geburtsdatum),
                k.postal_address.clone().unwrap_or_default(),
                k.identifikationsnummer.clone().unwrap_or_default()
            ),
            format!("Aufzubewahren bis {}", tag(k.retain_until)),
        ]
        .into_iter()
        .chain(
            k.zeilen
                .iter()
                .flat_map(|z| z.notes.iter().map(move |n| format!("{}: {}", z.monat, n.text_de))),
        )
        .collect(),
        &[
            "Zeitraum",
            "Lohnzahlung",
            "StKl / Kinderfb. / Konf.",
            "ELStAM abgerufen",
            "Arbeitslohn",
            "Lohnsteuer",
            "SolZ",
            "KiSt",
            "KV",
            "RV",
            "AV",
            "PV",
            "pauschal besteuert",
            "Pauschsteuer",
            "Netto",
        ],
        zeilen,
    )
}

pub struct LohnkontoLesen;

impl Command for LohnkontoLesen {
    const NAME: &'static str = "lohnkonto.get";
    const DESCRIPTION: &'static str = "The Lohnkonto of an Arbeitnehmer for a calendar year (§ 41 EStG, § 4 LStDV): every settled Abrechnung of a run not replaced, by month, with the Lohnsteuerabzugsmerkmale used, the sums of the year, the end of the retention and the PDF stored with the newest run.";
    const KIND: Kind = Kind::Query;
    type Payload = LohnkontoPayload;
    type Output = Lohnkonto;
    async fn handle(p: LohnkontoPayload, ctx: &mut Ctx) -> Result<Lohnkonto, Error> {
        lohnkonto(ctx, p.arbeitnehmer_id, p.jahr).await
    }
}

// ---------- stored with the run ----------

#[allow(clippy::too_many_arguments)]
async fn speichern(
    ctx: &mut Ctx,
    lauf: Uuid,
    arbeitnehmer: Uuid,
    art: &str,
    zeitraum: &str,
    dateiname: &str,
    bytes: Vec<u8>,
    daten: Value,
    aufbewahren: Option<NaiveDate>,
) -> Result<(), Error> {
    let ablage = ctx.services.get::<decuma_belege::Ablage>()?;
    let hash = ablage.ablegen(ctx, bytes, "application/pdf").await?;
    sqlx::query(
        "insert into lohn_dokument (mandant_id, id, lohnlauf_id, arbeitnehmer_id, art, zeitraum, dateiname, hash,
           daten, aufbewahren_bis, angelegt_am) values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)",
    )
    .bind(ctx.target.id())
    .bind(Uuid::new_v4())
    .bind(lauf)
    .bind(arbeitnehmer)
    .bind(art)
    .bind(zeitraum)
    .bind(dateiname)
    .bind(&hash[..])
    .bind(daten)
    .bind(aufbewahren)
    .bind(ctx.now)
    .execute(ctx.db())
    .await?;
    Ok(())
}

/// Renders and stores the documents of a settled run: per person the Entgeltbescheinigung of the
/// month and the Lohnkonto of the year as it stands with this run. An item of § 1 EBV the master
/// data lack is a warning; correcting the master data and the run renders a new document.
pub(crate) async fn ablegen(
    ctx: &mut Ctx,
    lauf: Uuid,
    monat: NaiveDate,
    personen: &[(Uuid, String, Stand, crate::monat::Person)],
    abrechnungen: &[Abrechnung],
) -> Result<(), Error> {
    let (arbeitgeber, strasse, plz, ort): (String, Option<String>, Option<String>, Option<String>) =
        sqlx::query_as("select anzeigename, strasse, plz, ort from mandant")
            .fetch_one(ctx.db())
            .await?;
    let anschrift = [
        strasse,
        [plz, ort].into_iter().flatten().collect::<Vec<_>>().join(" ").into(),
    ]
    .into_iter()
    .flatten()
    .filter(|x| !x.is_empty())
    .collect::<Vec<_>>()
    .join(", ");
    let ym = monat.format("%Y-%m").to_string();
    let mut fehlt = Vec::new();
    for (id, name, stand, person) in personen {
        let Some(a) = abrechnungen.iter().find(|a| a.nr == person.nr) else {
            continue;
        };
        let einzugsstelle = match (stand.art, stand.krankenkasse_id) {
            (Art::Minijob, _) => Some("Minijob-Zentrale".to_string()),
            (_, Some(k)) => {
                sqlx::query_scalar("select name from krankenkasse where id = $1 order by gueltig_ab desc limit 1")
                    .bind(k)
                    .fetch_optional(ctx.db())
                    .await?
            }
            _ => None,
        };
        let k = Kontext {
            arbeitgeber: &arbeitgeber,
            arbeitgeber_anschrift: &anschrift,
            name,
            stand,
            einzugsstelle: einzugsstelle.as_deref(),
            monat,
        };
        let items = entgeltbescheinigung(&k, a);
        let leer = fehlend(&items);
        if !leer.is_empty() {
            fehlt.push(format!("{name}: {}", leer.join(", ")));
        }
        let pdf = entgeltbescheinigung_pdf(&k, &items);
        speichern(
            ctx,
            lauf,
            *id,
            "entgeltbescheinigung",
            &ym,
            &format!("entgeltbescheinigung-{ym}-{}.pdf", person.nr),
            pdf,
            serde_json::to_value(&items).map_err(internal)?,
            None,
        )
        .await?;
        let konto = lohnkonto(ctx, *id, monat.year()).await?;
        let pdf = lohnkonto_pdf(&arbeitgeber, &konto);
        speichern(
            ctx,
            lauf,
            *id,
            "lohnkonto",
            &monat.year().to_string(),
            &format!("lohnkonto-{}-{}-bis-{ym}.pdf", monat.year(), person.nr),
            pdf,
            Value::Null,
            konto.retain_until,
        )
        .await?;
    }
    if !fehlt.is_empty() {
        let x = fehlt.join("; ");
        ctx.warn(
            "entgeltbescheinigung_incomplete",
            &format!("The Entgeltbescheinigung lacks items of § 1 EBV the master data do not hold: {x}. Enter them for the person, then correct the run to issue a complete one."),
            &format!("Der Entgeltbescheinigung fehlen Angaben nach § 1 EBV, die in den Stammdaten nicht stehen: {x}. Trag sie bei der Person ein und korrigiere den Lauf, dann entsteht eine vollständige."),
        );
    }
    Ok(())
}

// ---------- queries ----------

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EntgeltbescheinigungPayload {
    #[serde(rename = "employee_id")]
    pub arbeitnehmer_id: Uuid,
    /// YYYY-MM
    #[serde(rename = "month")]
    pub monat: String,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Entgeltbescheinigung {
    #[serde(rename = "employee_id")]
    pub arbeitnehmer_id: Uuid,
    #[serde(rename = "month")]
    pub monat: String,
    /// The marking § 1 Abs. 4 EBV requires.
    pub marking: String,
    /// Every item of § 1 EBV that applies, in the order of the Verordnung: the data behind the PDF.
    pub items: Vec<Item>,
    pub file: Datei,
}

pub struct EntgeltbescheinigungLesen;

impl Command for EntgeltbescheinigungLesen {
    const NAME: &'static str = "entgeltbescheinigung.get";
    const DESCRIPTION: &'static str = "The Entgeltbescheinigung of an Arbeitnehmer for a settled month (§ 108 Abs. 3 GewO, § 1 EBV) as stored with the run: every item with the provision that requires it, and the PDF (download at GET /v1/files/{hash}), the same file on every download.";
    const KIND: Kind = Kind::Query;
    type Payload = EntgeltbescheinigungPayload;
    type Output = Entgeltbescheinigung;
    async fn handle(p: EntgeltbescheinigungPayload, ctx: &mut Ctx) -> Result<Entgeltbescheinigung, Error> {
        let erster = monat_parse(&p.monat)?;
        let r: Option<(Value, Vec<u8>, String)> = sqlx::query_as(
            "select d.daten, d.hash, d.dateiname from lohn_dokument d
              where d.arbeitnehmer_id = $1 and d.art = 'entgeltbescheinigung' and d.zeitraum = $2
                and not exists (select 1 from lohnlauf_korrektur k where k.lohnlauf_id = d.lohnlauf_id)",
        )
        .bind(p.arbeitnehmer_id)
        .bind(&p.monat)
        .fetch_optional(ctx.db())
        .await?;
        let (daten, hash, file_name) = r.ok_or_else(|| {
            Error::new(
                Code::NotFound,
                format!("no Entgeltbescheinigung of {} for this person", p.monat),
            )
            .de(format!(
                "Für diese Person gibt es keine Entgeltbescheinigung {}.",
                p.monat
            ))
            .next("Settle the month (payroll_run.finalize); its run stores the Entgeltbescheinigung.")
            .next_de("Monat abrechnen")
        })?;
        let items: Vec<Item> = serde_json::from_value(daten).map_err(internal)?;
        // An Entgeltbescheinigung lacking an item of § 1 EBV is not handed out (§ 108 Abs. 3 GewO).
        let leer = fehlend(&items);
        if !leer.is_empty() {
            let x = leer.join(", ");
            return Err(Error::new(
                Code::Validation,
                format!("the Entgeltbescheinigung {} lacks items of § 1 EBV: {x}", p.monat),
            )
            .de(format!(
                "Der Entgeltbescheinigung {} fehlen Angaben nach § 1 EBV: {x}.",
                Sprache::De.monat(erster)
            ))
            .next("Enter them in the master data of the person (employee.update), then correct the run (payroll_run.correct) and settle it again.")
            .next_de("Trag die Angaben bei der Person ein, dann korrigiere den Lauf und rechne ihn neu ab"));
        }
        Ok(Entgeltbescheinigung {
            arbeitnehmer_id: p.arbeitnehmer_id,
            monat: p.monat,
            marking: KENNZEICHNUNG.into(),
            items,
            file: Datei {
                hash: hex::encode(hash),
                file_name,
            },
        })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DokumentePayload {
    #[serde(default)]
    pub betrieb_id: Option<Uuid>,
    #[serde(rename = "year")]
    pub jahr: i32,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "PayrollDocument")]
pub struct Dokument {
    /// entgeltbescheinigung or lohnkonto.
    pub kind: String,
    #[serde(rename = "employee_id")]
    pub arbeitnehmer_id: Uuid,
    pub name: String,
    /// The month (YYYY-MM) or the year.
    pub period: String,
    /// The month of the run that stored it.
    pub run_month: String,
    /// The run was corrected: the document is kept, a new run stores a new one.
    pub replaced: bool,
    /// An Entgeltbescheinigung lacking an item of § 1 EBV: kept as stored, not to be handed out
    /// (entgeltbescheinigung.get refuses it with the next step).
    pub incomplete: bool,
    pub retain_until: Option<NaiveDate>,
    pub file: Datei,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "PayrollDocuments")]
pub struct Dokumente {
    #[serde(rename = "year")]
    pub jahr: i32,
    pub documents: Vec<Dokument>,
}

pub struct DokumenteLesen;

impl Command for DokumenteLesen {
    const NAME: &'static str = "payroll_document.list";
    const DESCRIPTION: &'static str = "Every document the payroll runs of a calendar year stored (Entgeltbescheinigungen, Lohnkonten), newest run first, those of a corrected run marked as replaced; download at GET /v1/files/{hash}.";
    const KIND: Kind = Kind::Query;
    type Payload = DokumentePayload;
    type Output = Dokumente;
    async fn handle(p: DokumentePayload, ctx: &mut Ctx) -> Result<Dokumente, Error> {
        let b = crate::befehle::betrieb(ctx, p.betrieb_id).await?;
        type Row = (
            String,
            Uuid,
            String,
            String,
            NaiveDate,
            bool,
            Option<NaiveDate>,
            Vec<u8>,
            String,
            Value,
        );
        let rows: Vec<Row> = sqlx::query_as(
            "select d.art, d.arbeitnehmer_id, a.name, d.zeitraum, l.monat,
                    exists(select 1 from lohnlauf_korrektur k where k.lohnlauf_id = l.id), d.aufbewahren_bis, d.hash, d.dateiname, d.daten
               from lohn_dokument d join lohnlauf l on l.id = d.lohnlauf_id join arbeitnehmer a on a.id = d.arbeitnehmer_id
              where l.betrieb_id = $1 and extract(year from l.monat) = $2
              order by l.monat desc, l.angelegt_am desc, a.personalnummer, d.art",
        )
        .bind(b)
        .bind(p.jahr as f64)
        .fetch_all(ctx.db())
        .await?;
        Ok(Dokumente {
            jahr: p.jahr,
            documents: rows
                .into_iter()
                .map(
                    |(kind, id, name, period, m, replaced, retain_until, hash, file_name, daten)| Dokument {
                        incomplete: kind == "entgeltbescheinigung"
                            && serde_json::from_value::<Vec<Item>>(daten).is_ok_and(|i| !fehlend(&i).is_empty()),
                        kind,
                        arbeitnehmer_id: id,
                        name,
                        period,
                        run_month: m.format("%Y-%m").to_string(),
                        replaced,
                        retain_until,
                        file: Datei {
                            hash: hex::encode(hash),
                            file_name,
                        },
                    },
                )
                .collect(),
        })
    }
}
