//! Bescheide as Commands (Verwaltung 1, block 2): recorded by hand or from the document, read with
//! the Bekanntgabe and the Einspruchsfrist step by step and the comparison with the declared
//! values, confirmed ("Passt"), and the Einspruch prepared as an Einreichung whose Umfang,
//! Begründung and Beweismittel the open layer never fills. kb verwaltung/steuerbescheid-pruefen-und-einspruch.md.

use std::collections::BTreeMap;

use chrono::NaiveDate;
use decuma_commands::{Code, Command, Ctx, Error, Kind, Sprache};
use decuma_core::{Betrag, Uuid};
use decuma_mandant::fristen::{self, Land};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::bescheid::{self as bs, Bekanntgabeweg, Einspruchsfrist, Line, Orte};
use crate::einreichung::{self, Inhalt};
use crate::{internal, validation};

const ARTEN: [&str; 5] = [
    "jahresbescheid",
    "vorauszahlungsbescheid",
    "geaendert",
    "gemeinde",
    "zinsbescheid",
];

#[derive(Clone, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Vorauszahlung {
    pub termin: NaiveDate,
    #[serde(rename = "amount")]
    pub betrag: Betrag,
    /// The Solidaritätszuschlag of the Termin beside a Körperschaftsteuer or Einkommensteuer
    /// amount; the row pays both.
    #[serde(default)]
    pub solidaritaetszuschlag: Option<Betrag>,
    /// The Kirchensteuer of the Termin beside an Einkommensteuer amount, as the Bescheid sets it
    /// (never computed from the Einkommensteuer: § 51a EStG, Landesrecht).
    #[serde(default)]
    pub kirchensteuer: Option<Betrag>,
}

/// What is recorded of a Bescheid besides its head.
#[derive(Clone, Default, Deserialize, Serialize, schemars::JsonSchema)]
#[schemars(rename = "BescheideAngaben")]
#[serde(deny_unknown_fields)]
pub struct Angaben {
    /// The day of posting when it differs from the date of the Bescheid.
    #[serde(default)]
    pub aufgabe_am: Option<NaiveDate>,
    /// A later actual receipt the person records.
    #[serde(default)]
    pub zugang_am: Option<NaiveDate>,
    /// The lines with their amounts (keys of the Bescheidzeilen: zu_versteuerndes_einkommen,
    /// koerperschaftsteuer, solidaritaetszuschlag, angerechnete_vorauszahlungen_..., abschlusszahlung_...).
    #[serde(default)]
    #[serde(rename = "rows")]
    pub zeilen: BTreeMap<String, Betrag>,
    /// The declared values where no transmitted Meldung of the product holds them (typed).
    #[serde(default)]
    pub erklaert: BTreeMap<String, Betrag>,
    #[serde(default)]
    pub vorbehalt_der_nachpruefung: bool,
    /// The extent of a Vorläufigkeit as quoted.
    #[serde(default)]
    pub vorlaeufig: Option<String>,
    #[serde(default)]
    pub neue_vorauszahlungen: Vec<Vorauszahlung>,
    #[serde(default)]
    pub erlaeuterungen: Option<String>,
    /// Separate determinations joined to it, each with a deadline of its own.
    #[serde(default)]
    pub verbunden: Vec<String>,
    /// A Bescheid of a Gemeinde: the remedy and its last day from the Rechtsbehelfsbelehrung.
    #[serde(default)]
    pub rechtsbehelf: Option<String>,
    #[serde(default)]
    pub rechtsbehelf_bis: Option<NaiveDate>,
    /// An Einkommensteuerbescheid of one spouse under Einzelveranlagung: a or b, the Person whose
    /// Erklärung it is compared with.
    #[serde(default)]
    pub person: Option<String>,
    // Internal: catalog vw-zahl-019.
    /// The due day of the Abschlusszahlung as the Bescheid states it; it wins over the day computed from
    /// the Bekanntgabe.
    #[serde(default)]
    pub payment_due: Option<NaiveDate>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ErfassenPayload {
    /// koerperschaftsteuer, gewerbesteuer, umsatzsteuer, ...
    pub steuerart: String,
    #[serde(rename = "year")]
    pub jahr: i32,
    /// jahresbescheid, vorauszahlungsbescheid, geaendert, gemeinde or zinsbescheid.
    #[serde(rename = "kind")]
    pub art: String,
    #[serde(rename = "date")]
    pub datum: NaiveDate,
    pub bekanntgabeweg: Bekanntgabeweg,
    /// The document in the Belegablage.
    #[serde(default)]
    pub beleg_id: Option<Uuid>,
    #[serde(default)]
    pub angaben: Angaben,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "BescheideZahlung")]
pub struct Zahlung {
    /// The Steuerart of the payment (a Körperschaftsteuerbescheid also sets the Solidaritätszuschlag).
    pub steuer: String,
    #[serde(rename = "name")]
    pub bezeichnung: String,
    #[serde(rename = "amount")]
    pub betrag: Betrag,
    #[serde(rename = "due")]
    pub faellig: Option<NaiveDate>,
}

#[derive(Clone, Serialize, schemars::JsonSchema)]
pub struct NurImBescheid {
    pub name: String,
    pub bescheid: Betrag,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Bescheid {
    pub id: Uuid,
    pub steuerart: String,
    #[serde(rename = "year")]
    pub jahr: i32,
    #[serde(rename = "kind")]
    pub art: String,
    #[serde(rename = "date")]
    pub datum: NaiveDate,
    pub bekanntgabeweg: Bekanntgabeweg,
    pub beleg_id: Option<Uuid>,
    pub angaben: Angaben,
    /// The chain of the Einspruchsfrist; none for a Bescheid of a Gemeinde (its typed day).
    pub einspruchsfrist: Option<Einspruchsfrist>,
    /// The last day of the remedy: computed, or typed for a Gemeinde.
    pub frist_bis: Option<NaiveDate>,
    /// Lines that differ from the declared values.
    #[serde(rename = "deviations")]
    pub abweichungen: Vec<Line>,
    /// Every line compared, also where it agrees: the figures behind "no difference".
    pub verglichen: Vec<Line>,
    /// Lines the Bescheid states without a declared value: shown as stated, not recomputed.
    pub shown_only: Vec<NurImBescheid>,
    /// Where the declared side comes from: uebermittelt (the snapshot of the released and
    /// transmitted Meldung), extern_abgegeben (the values recorded as filed elsewhere) or
    /// eingegeben (typed with the Bescheid).
    pub erklaert_herkunft: String,
    /// The Meldung of the declared side, where one exists.
    pub erklaert_meldung: Option<String>,
    /// The payments it asks for, into the payment plan once confirmed.
    #[serde(rename = "payments")]
    pub zahlungen: Vec<Zahlung>,
    /// Einspruch, schlichte Änderung, request under the Vorbehalt: named, none chosen.
    pub wege: Vec<String>,
    pub bestaetigt: bool,
    pub einspruch_id: Option<Uuid>,
    #[serde(rename = "next_step")]
    pub naechster_schritt: String,
}

use bs::steuer_name;

async fn land(ctx: &mut Ctx, d: NaiveDate) -> Result<Option<Land>, Error> {
    let w: Option<Value> = sqlx::query_scalar(
        "select wert from stammdaten_stand where feld = 'finanzamt_land' and gueltig_ab <= $1 order by gueltig_ab desc limit 1",
    )
    .bind(d)
    .fetch_optional(ctx.db())
    .await?;
    Ok(w.and_then(|w| serde_json::from_value(w).ok()))
}

pub async fn laden(ctx: &mut Ctx, id: Uuid) -> Result<Bescheid, Error> {
    type Row = (String, i32, String, NaiveDate, String, Value, Option<Uuid>, bool);
    let r: Option<Row> = sqlx::query_as(
        "select steuerart, jahr, art, datum, bekanntgabeweg, angaben, beleg_id,
                exists(select 1 from bescheid_bestaetigung where bescheid_id = b.id)
           from bescheid b where id = $1",
    )
    .bind(id)
    .fetch_optional(ctx.db())
    .await?;
    let (steuerart, jahr, art, datum, weg, angaben, beleg_id, bestaetigt) =
        r.ok_or_else(|| Error::new(Code::NotFound, "no such Bescheid").de("Diesen Bescheid gibt es nicht."))?;
    let angaben: Angaben = serde_json::from_value(angaben).map_err(internal)?;
    let bekanntgabeweg: Bekanntgabeweg = serde_json::from_value(json!(weg)).map_err(internal)?;
    let kalender = fristen::kalender(ctx).await?;
    let l = land(ctx, datum).await?;
    let k = kalender.iter().find(|k| k.ab <= datum && datum <= k.bis);
    let einspruchsfrist = match (art.as_str(), k, l) {
        ("gemeinde", _, _) => None,
        (_, Some(k), Some(l)) => {
            let o = Orte {
                kalender: k,
                finanzamt: l,
                empfaenger: l,
            };
            bs::einspruchsfrist(
                angaben.aufgabe_am.unwrap_or(datum),
                angaben.aufgabe_am.is_none(),
                angaben.zugang_am,
                &o,
            )
            .ok()
        }
        _ => None,
    };
    let frist_bis = if art == "gemeinde" {
        angaben.rechtsbehelf_bis
    } else {
        einspruchsfrist.as_ref().map(|e| e.fristende)
    };
    let bescheid_wert = |k: &str| angaben.zeilen.get(k).copied();
    let mut shown_only = vec![];
    let quelle = if steuerart == EST {
        None
    } else {
        erklaerung(ctx, &steuerart, jahr, &art).await?
    };
    let est = if steuerart == EST {
        Some(est_vergleich(ctx, jahr, &angaben).await?)
    } else {
        None
    };
    let (verglichen, erklaert_herkunft, erklaert_meldung) = match (&quelle, est) {
        (_, Some(None)) => (vec![], "keine".to_string(), None),
        (_, Some(Some((x, herkunft, meldung)))) => {
            shown_only = x
                .nur_im_bescheid
                .into_iter()
                .map(|(name, bescheid)| NurImBescheid { name, bescheid })
                .collect();
            (x.zeilen, herkunft, meldung)
        }
        (q, None) => match q {
            Some(q) => {
                let mut v = bs::vergleich_zeilen(&q.zeilen, &|k| q.werte.get(k).copied(), &bescheid_wert);
                bs::markieren(&mut v, &q.formeln, &bescheid_wert, &|k| q.werte.get(k).copied());
                // The Messbetrag of a Gemeinde is the one of the Messbescheid: compared there, here only
                // the source of the mark.
                if art == "gemeinde" {
                    v.retain(|z| z.bescheid_schluessel != "steuermessbetrag");
                }
                (v, q.herkunft.clone(), Some(q.meldung.clone()))
            }
            None if steuerart == "koerperschaftsteuer" => (
                bs::vergleich_alle(&|k| angaben.erklaert.get(k).copied(), &bescheid_wert),
                "eingegeben".to_string(),
                None,
            ),
            // Without a filed Meldung: the typed lines compared by their keys, labelled as the form.
            None => {
                let z: Vec<(String, String, String)> = angaben
                    .erklaert
                    .keys()
                    .map(|k| {
                        (
                            bs::zeile_de(Some(&steuerart), Some(jahr), k).unwrap_or_else(|| k.clone()),
                            k.clone(),
                            k.clone(),
                        )
                    })
                    .collect();
                (
                    bs::vergleich_zeilen(&z, &|k| angaben.erklaert.get(k).copied(), &bescheid_wert),
                    "eingegeben".to_string(),
                    None,
                )
            }
        },
    };
    // The labels in the caller's language, the marks "folgt aus" with them (#69).
    let sp = ctx.sprache;
    let mut verglichen = verglichen;
    for z in &mut verglichen {
        z.bezeichnung = bs::zeile_lokal(&z.bezeichnung, sp);
        for f in &mut z.folgt_aus {
            *f = bs::zeile_lokal(f, sp);
        }
    }
    for z in &mut shown_only {
        z.name = bs::zeile_lokal(&z.name, sp);
    }
    // The rows in the order of the form, from the lines the labels come from; others after them.
    verglichen.sort_by_cached_key(|z| {
        let rang = bs::zeile_rang(Some(&steuerart), Some(jahr), &z.bescheid_schluessel);
        (rang.unwrap_or(usize::MAX), z.bescheid_schluessel.clone())
    });
    let abweichungen: Vec<Line> = verglichen.iter().filter(|z| !z.abweichung.is_zero()).cloned().collect();
    // Abschlusszahlungen: one month after the Bekanntgabe (§ 36 Abs. 4 EStG over § 31 KStG).
    let faellig = match (k, l) {
        (Some(k), Some(l)) => bs::abschluss_faellig(
            angaben.payment_due,
            einspruchsfrist.as_ref().map(|e| e.bekanntgabe),
            &Orte {
                kalender: k,
                finanzamt: l,
                empfaenger: l,
            },
        ),
        _ => angaben.payment_due,
    };
    let mut zahlungen: Vec<Zahlung> = bs::abrechnungen(&angaben.zeilen)
        .into_iter()
        .map(|(steuer, bezeichnung, betrag)| Zahlung {
            // An Erstattung is paid by the Finanzamt: no date for the person to keep.
            faellig: faellig.filter(|_| !bezeichnung.starts_with("Erstattung")),
            steuer,
            bezeichnung,
            betrag,
        })
        .collect();
    zahlungen.extend(angaben.neue_vorauszahlungen.iter().map(|v| Zahlung {
        steuer: steuerart.clone(),
        bezeichnung: format!("Vorauszahlung {}", steuer_name(&steuerart)),
        betrag: v.betrag,
        faellig: Some(v.termin),
    }));
    let einspruch_id: Option<Uuid> = sqlx::query_scalar(
        "select id from einreichung where art = 'einspruch' and bezug ->> 'bescheid_id' = $1 order by erstellt_am desc limit 1",
    )
    .bind(id.to_string())
    .fetch_optional(ctx.db())
    .await?;
    let naechster_schritt = if erklaert_herkunft == "keine" {
        let e = bs::ohne_erklaerung(jahr, frist_bis);
        match sp {
            Sprache::De => format!(
                "{} {}",
                e.message_de.unwrap_or_default(),
                e.next_step_de.unwrap_or_default()
            ),
            Sprache::En => format!("{} {}", e.message, e.next_step.unwrap_or_default()),
        }
    } else if art != "gemeinde" && l.is_none() && !bestaetigt {
        // Without the Land of the Finanzamt neither holidays nor the Einspruchsfrist can be counted.
        sp.pick(
            "Set the Land of the Finanzamt in the master data (finanzamt_land, master_data.set_from); then the Einspruchsfrist is computed.",
            "Land des Finanzamts in den Stammdaten angeben; dann wird die Einspruchsfrist berechnet",
        )
        .into()
    } else if bestaetigt {
        sp.pick("Checked.", "Geprüft").into()
    } else if einspruch_id.is_some() {
        sp.pick(
            "Complete the Einspruch (Umfang, Begründung), release it and file it before the Einspruchsfrist ends.",
            "Einspruch ergänzen (Umfang, Begründung), freigeben und vor Ende der Einspruchsfrist einreichen",
        )
        .into()
    } else if !abweichungen.is_empty() {
        sp.pick(
            "Check the deviations; confirm, or prepare an Einspruch.",
            "Abweichungen prüfen; bestätigen oder Einspruch vorbereiten",
        )
        .into()
    } else {
        sp.pick("Confirm the Bescheid.", "Bescheid bestätigen").into()
    };
    Ok(Bescheid {
        id,
        steuerart,
        jahr,
        art,
        datum,
        bekanntgabeweg,
        beleg_id,
        angaben,
        einspruchsfrist,
        frist_bis,
        abweichungen,
        verglichen,
        shown_only,
        erklaert_herkunft,
        erklaert_meldung,
        zahlungen,
        wege: bs::WEGE.iter().map(|w| w.to_string()).collect(),
        bestaetigt,
        einspruch_id,
        naechster_schritt,
    })
}

pub const EST: &str = "einkommensteuer";

/// The comparison of an Einkommensteuerbescheid (kb einkommensteuer/einkommensteuerbescheid-vergleich.md):
/// the declared side is the snapshot of the transmitted Einkommensteuererklärung of the year (its
/// computation, kept with the Freigabe) with the typed values over it, or the typed values alone.
/// None without either: no comparison against an empty Erklärung.
#[allow(clippy::type_complexity)]
async fn est_vergleich(
    ctx: &mut Ctx,
    jahr: i32,
    angaben: &Angaben,
) -> Result<Option<(bs::EstVergleich, String, Option<String>)>, Error> {
    let rows: Vec<(String, Value)> = sqlx::query_as(
        "select t.meldung, u.stammdaten from uebermittelt t join uebermittlung u on u.id = t.uebermittlung_id
          where u.meldungsart = $1 and extract(year from u.von) = $2 order by t.version desc",
    )
    .bind(EST)
    .bind(f64::from(jahr))
    .fetch_all(ctx.db())
    .await?;
    let gesucht = angaben.person.as_ref().map(|p| format!("est-{jahr}-{p}"));
    let mut kandidaten: Vec<&(String, Value)> = rows
        .iter()
        .filter(|(m, _)| gesucht.as_ref().is_none_or(|g| g == m))
        .collect();
    kandidaten.dedup_by(|a, b| a.0 == b.0);
    // Two Erklärungen of spouses: which one is named by angaben.person; none is guessed.
    let snapshot: Option<(&String, &Value)> = match kandidaten.as_slice() {
        [(m, st)] => Some((m, &st["bescheidvergleich"])),
        _ => None,
    };
    let mut werte: BTreeMap<String, Betrag> = snapshot
        .and_then(|(_, s)| serde_json::from_value(s["werte"].clone()).ok())
        .unwrap_or_default();
    if werte.is_empty() && angaben.erklaert.is_empty() {
        return Ok(None);
    }
    let herkunft = if werte.is_empty() { "eingegeben" } else { "uebermittelt" };
    // The Vorauszahlungen paid for the year: the paid Termine of the payment plan (10.03., 10.06.,
    // 10.09., 10.12., § 37 Abs. 1 EStG; #206), Solidaritätszuschlag and Kirchensteuer apart (kb
    // einkommensteuerbescheid-vergleich.md, "angerechnete Vorauszahlungen ... laut Bank"); a typed
    // value wins. ponytail: one Person per Mandant, as the plan of a natürliche Person.
    // A plan that cannot be read (master data missing) leaves the typed values only.
    let plan = Box::pin(crate::zahlungsplan::plan_lesen(ctx, jahr))
        .await
        .map(|p| p.zeilen)
        .unwrap_or_default();
    let bezahlt: Vec<_> = plan
        .iter()
        .filter(|z| z.steuerart == EST && z.art == "vorauszahlung" && z.jahr == jahr && z.zustand == "bezahlt")
        .collect();
    if !bezahlt.is_empty() {
        let soli: Betrag = bezahlt.iter().filter_map(|z| z.solidaritaetszuschlag).sum();
        let kist: Betrag = bezahlt.iter().filter_map(|z| z.kirchensteuer).sum();
        let alle: Betrag = bezahlt.iter().filter_map(|z| z.betrag).sum();
        for (k, v) in [
            ("angerechnete_vorauszahlungen_einkommensteuer", alle - soli - kist),
            ("angerechnete_vorauszahlungen_solidaritaetszuschlag", soli),
            ("angerechnete_vorauszahlungen_kirchensteuer", kist),
        ] {
            werte.insert(k.into(), v);
        }
    }
    werte.extend(angaben.erklaert.iter().map(|(k, v)| (k.clone(), *v)));
    let ende = NaiveDate::from_ymd_opt(jahr, 12, 31).unwrap_or(NaiveDate::MAX);
    let est = decuma_regelwerk::gueltig_lesen(ctx, EST, "bescheidvergleich", ende)
        .await?
        .and_then(|v| bs::Est::aus(&v.inhalt))
        .ok_or_else(|| internal("rule data einkommensteuer bescheidvergleich"))?;
    let parameter = decuma_regelwerk::gueltig_lesen(ctx, EST, "veranlagung", ende)
        .await?
        .map(|v| decuma_einkommensteuer::Parameter::aus_inhalt(jahr, &v.inhalt))
        .unwrap_or_default();
    let k = bs::EstKontext {
        parameter: &parameter,
        splitting: snapshot.is_some_and(|(_, s)| s["splitting"] == true)
            || angaben.zeilen.keys().any(|k| k.ends_with("_person_b")),
        land: snapshot.and_then(|(_, s)| s["land"].as_str().map(String::from)),
    };
    let x = bs::est_vergleich(&est, &k, &werte, &angaben.zeilen);
    Ok(Some((x, herkunft.into(), snapshot.map(|(m, _)| m.clone()))))
}

/// The declared side of a comparison from a Meldung of the product: its lines (label, key of the
/// Bescheid, key of the declared value), the values and the formulas of its Formulardefinition.
struct Erklaerung {
    herkunft: String,
    meldung: String,
    zeilen: Vec<(String, String, String)>,
    werte: BTreeMap<String, Betrag>,
    formeln: Vec<bs::Formel>,
}

/// The newest transmitted or externally filed Meldung of the year for the Steuerart: the
/// Körperschaftsteuererklärung by the lines of the kb checklist, the Umsatzsteuererklärung by the
/// fields of its Formulardefinition (the Bescheid lines typed by their keys) with its formulas.
async fn erklaerung(ctx: &mut Ctx, steuerart: &str, jahr: i32, art: &str) -> Result<Option<Erklaerung>, Error> {
    let Some(meldungsart) = bs::meldungsart(steuerart).filter(|_| steuerart != EST) else {
        return Ok(None);
    };
    let r: Option<(String, String, Value)> = sqlx::query_as(
        "select t.meldung, u.weg, u.stand from uebermittelt t join uebermittlung u on u.id = t.uebermittlung_id
          where u.meldungsart = $1 and extract(year from u.von) = $2 order by t.version desc limit 1",
    )
    .bind(meldungsart)
    .bind(f64::from(jahr))
    .fetch_optional(ctx.db())
    .await?;
    let Some((meldung, weg, stand)) = r else {
        return Ok(None);
    };
    let betrag = |v: &Value| match v {
        Value::String(s) => s.parse::<Betrag>().ok(),
        Value::Number(n) => n.to_string().parse().ok(),
        _ => None,
    };
    let mut werte: BTreeMap<String, Betrag> = stand["werte"]
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(k, v)| Some((k.clone(), betrag(v)?)))
        .collect();
    let herkunft = if weg == "extern" {
        "extern_abgegeben"
    } else {
        "uebermittelt"
    }
    .to_string();
    if steuerart == "koerperschaftsteuer" {
        // The lines of the return that the checklist compares (the Vorauszahlungen are Angaben).
        for (zu, von) in [
            ("koerperschaftsteuer", "festzusetzende_koerperschaftsteuer"),
            ("solidaritaetszuschlag", "festzusetzender_solidaritaetszuschlag"),
        ] {
            if let Some(b) = werte.get(von).copied() {
                werte.insert(zu.into(), b);
            }
        }
        for (zu, von) in [
            ("vorauszahlungen_koerperschaftsteuer", "vorauszahlungen_kst"),
            ("vorauszahlungen_solidaritaetszuschlag", "vorauszahlungen_soli"),
        ] {
            if let Some(b) = stand["angaben"].get(von).and_then(betrag) {
                werte.insert(zu.into(), b);
            }
        }
        for s in ["koerperschaftsteuer", "solidaritaetszuschlag"] {
            if let (Some(st), Some(vz)) = (werte.get(s), werte.get(&format!("vorauszahlungen_{s}"))) {
                werte.insert(format!("abschlusszahlung_{s}"), *st - *vz);
            }
        }
        // The formulas read Bescheid keys; the declared Vorauszahlungen stand under their own keys.
        for (b, e) in [
            (
                "angerechnete_vorauszahlungen_koerperschaftsteuer",
                "vorauszahlungen_koerperschaftsteuer",
            ),
            (
                "angerechnete_vorauszahlungen_solidaritaetszuschlag",
                "vorauszahlungen_solidaritaetszuschlag",
            ),
        ] {
            if let Some(v) = werte.get(e).copied() {
                werte.insert(b.into(), v);
            }
        }
        let zeilen = bs::KST_ZEILEN
            .iter()
            .map(|(l, b, e)| ((*l).into(), (*b).into(), (*e).into()))
            .collect();
        let formeln = saetze(ctx, jahr)
            .await?
            .map(|s| bs::kst_formeln(&s))
            .unwrap_or_default();
        return Ok(Some(Erklaerung {
            herkunft,
            meldung,
            zeilen,
            werte,
            formeln,
        }));
    }
    if steuerart == "gewerbesteuer" {
        let summe = |w: &BTreeMap<String, Betrag>, p: &str| {
            w.iter()
                .filter(|(k, _)| k.starts_with(p))
                .map(|(_, v)| *v)
                .sum::<Betrag>()
        };
        let mut g = BTreeMap::new();
        for (zu, von) in [
            ("gewinn_aus_gewerbebetrieb", "gewinn"),
            ("gewerbeertrag_abgerundet", "gewerbeertrag"),
            ("steuermessbetrag", "steuermessbetrag"),
            ("gewerbesteuer", "gewerbesteuer"),
        ] {
            if let Some(b) = werte.get(von) {
                g.insert(zu.to_string(), *b);
            }
        }
        g.insert("hinzurechnungen".into(), summe(&werte, "hinzurechnung_8_"));
        // The Meldung writes Kürzungen and the Gewerbeverlust as negative lines.
        g.insert("kuerzungen".into(), -summe(&werte, "kuerzung_"));
        g.insert(
            "gewerbeverlust".into(),
            -werte.get("gewerbeverlust").copied().unwrap_or_default(),
        );
        if let Some(h) = stand["angaben"].get("hebesatz").and_then(betrag) {
            g.insert("hebesatz_prozent".into(), h);
        }
        let liste: &[(&str, &str)] = if art == "gemeinde" {
            &bs::GEWST_GEMEINDE_ZEILEN
        } else {
            &bs::GEWST_MESS_ZEILEN
        };
        let zeilen = liste
            .iter()
            .map(|(l, k)| ((*l).into(), (*k).into(), (*k).into()))
            .collect();
        let formeln = saetze(ctx, jahr)
            .await?
            .map(|s| bs::gewst_formeln(&s))
            .unwrap_or_default();
        return Ok(Some(Erklaerung {
            herkunft,
            meldung,
            zeilen,
            werte: g,
            formeln,
        }));
    }
    let ende = NaiveDate::from_ymd_opt(jahr, 12, 31).unwrap_or(NaiveDate::MAX);
    let v = decuma_regelwerk::gueltig_lesen(ctx, "formulardefinition", "ust2a", ende).await?;
    let def = v.and_then(|v| {
        decuma_meldung::formular::Definition::aus_eintraegen("ust2a", v.gueltig_ab, v.inhalt.as_array()?).ok()
    });
    // The wording of the form (#69); German here, in the caller's language in `laden`.
    let label = |k: &str| bs::zeile_de(Some(steuerart), Some(jahr), k).unwrap_or_else(|| k.to_string());
    let zeilen = werte.keys().map(|k| (label(k), k.clone(), k.clone())).collect();
    let formeln = def
        .iter()
        .flat_map(|d| &d.felder)
        .filter(|f| !f.plus.is_empty() || !f.minus.is_empty())
        .map(|f| bs::Formel {
            schluessel: f.schluessel.clone(),
            plus: f.plus.clone(),
            minus: f.minus.clone(),
            faktor: bs::Faktor::Eins,
            rundung: bs::Rundung::Keine,
        })
        .collect();
    Ok(Some(Erklaerung {
        herkunft,
        meldung,
        zeilen,
        werte,
        formeln,
    }))
}

/// The rates of the income taxes of the year (rule data `abschluss ertragsteuern`); None without a
/// version: then no formula marks the lines and every difference stands on its own.
async fn saetze(ctx: &mut Ctx, jahr: i32) -> Result<Option<decuma_abschluss::steuern::Saetze>, Error> {
    let tag = NaiveDate::from_ymd_opt(jahr, 12, 31).unwrap_or(NaiveDate::MAX);
    Ok(
        decuma_buchhaltung::regeln::version(ctx, "abschluss", "ertragsteuern", tag)
            .await
            .ok()
            .and_then(|v| decuma_abschluss::steuern::Saetze::aus(&v.inhalt)),
    )
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Vergleich {
    pub bescheid_id: Uuid,
    /// uebermittelt, extern_abgegeben or eingegeben.
    pub erklaert_herkunft: String,
    pub erklaert_meldung: Option<String>,
    /// One row per line: erklärt, Bescheid, Abweichung, and "folgt aus" where a formula explains it.
    #[serde(rename = "rows")]
    pub zeilen: Vec<Line>,
    /// Differences of their own.
    pub eigene: usize,
    /// Differences that follow from another line.
    pub folgende: usize,
    /// The Erläuterungen of the Finanzamt as quoted.
    pub erlaeuterungen: Option<String>,
}

pub struct VergleichLesen;

impl Command for VergleichLesen {
    const NAME: &'static str = "bescheid.comparison";
    const DESCRIPTION: &'static str = "The comparison of a Bescheid with the declared values, one row per line (erklärt, Bescheid, Abweichung): the declared side is the snapshot of the transmitted Meldung of the period, the values of a Meldung filed elsewhere, or the typed values, and says which. Where the Formulardefinition carries formulas a difference is marked as own or as following from another line.";
    const KIND: Kind = Kind::Query;
    type Payload = IdPayload;
    type Output = Vergleich;
    async fn handle(p: IdPayload, ctx: &mut Ctx) -> Result<Vergleich, Error> {
        let b = laden(ctx, p.id).await?;
        if b.erklaert_herkunft == "keine" {
            return Err(bs::ohne_erklaerung(b.jahr, b.frist_bis));
        }
        let abw = b.verglichen.iter().filter(|z| !z.abweichung.is_zero());
        let folgende = abw.clone().filter(|z| !z.folgt_aus.is_empty()).count();
        Ok(Vergleich {
            bescheid_id: b.id,
            eigene: abw.count() - folgende,
            folgende,
            erklaert_herkunft: b.erklaert_herkunft,
            erklaert_meldung: b.erklaert_meldung,
            zeilen: b.verglichen,
            erlaeuterungen: b.angaben.erlaeuterungen,
        })
    }
}

fn warnungen(ctx: &mut Ctx, b: &Bescheid) {
    let sp = ctx.sprache;
    if b.erklaert_herkunft == "keine" {
        let e = bs::ohne_erklaerung(b.jahr, b.frist_bis);
        ctx.warn("comparison_not_possible", &e.message, &e.message_de.unwrap_or_default());
    }
    if let Some(e) = &b.einspruchsfrist {
        if e.aufgabedatum_angenommen {
            ctx.warn(
                "aufgabedatum_angenommen",
                "The date of the Bescheid stands for the day of posting; enter another day if it was posted later.",
                "Das Datum des Bescheids gilt als Tag der Aufgabe zur Post; trag einen anderen Tag ein, wenn er später aufgegeben wurde.",
            );
        }
        if ctx.heute() > e.fristende {
            let de = format!(
                "Die Einspruchsfrist endete am {}. Ob eine Wiedereinsetzung in Betracht kommt, hängt von deinem Fall ab.",
                sp.tag(e.fristende)
            );
            ctx.warn(
                "einspruchsfrist_expired",
                "The Einspruchsfrist has passed. Whether Wiedereinsetzung applies depends on your case.",
                &de,
            );
        }
    }
}

pub struct Erfassen;

impl Command for Erfassen {
    const NAME: &'static str = "bescheid.record";
    const FREIGABEKLASSE: Option<decuma_commands::Freigabeklasse> = Some(decuma_commands::Freigabeklasse::LedgerWrite);
    const DESCRIPTION: &'static str = "Records a Bescheid typed or from its document: Steuerart, year, kind, date, way of Bekanntgabe, the lines, credited amounts, Nebenbestimmungen, payments and new Vorauszahlungen. Returns the Einspruchsfrist step by step and the comparison with the declared values.";
    type Payload = ErfassenPayload;
    type Output = Bescheid;
    async fn handle(p: ErfassenPayload, ctx: &mut Ctx) -> Result<Bescheid, Error> {
        if !ARTEN.contains(&p.art.as_str()) {
            return Err(validation(
                "art is jahresbescheid, vorauszahlungsbescheid, geaendert, gemeinde or zinsbescheid",
                "Die Art ist Jahresbescheid, Vorauszahlungsbescheid, geänderter Bescheid, Bescheid einer Gemeinde oder Zinsbescheid.",
            ));
        }
        // The remedy against a Bescheid of a Gemeinde and its deadline differ by Land: typed.
        if p.art == "gemeinde" && p.angaben.rechtsbehelf_bis.is_none() {
            return Err(Error::new(
                Code::Validation,
                "a Bescheid of a Gemeinde: enter the remedy and its last day from the Rechtsbehelfsbelehrung",
            )
            .de("Bescheid einer Gemeinde: Trag den Rechtsbehelf und den letzten Tag aus der Rechtsbehelfsbelehrung ein.")
            .next("Repeat with angaben.rechtsbehelf and angaben.rechtsbehelf_bis.")
            .next_de("Rechtsbehelf und letzten Tag eintragen"));
        }
        let id = Uuid::new_v4();
        let actor = serde_json::to_value(&ctx.actor).map_err(internal)?;
        sqlx::query(
            "insert into bescheid (mandant_id, id, steuerart, jahr, art, datum, bekanntgabeweg, angaben, beleg_id, actor, erfasst_am)
             values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)",
        )
        .bind(ctx.target.id())
        .bind(id)
        .bind(&p.steuerart)
        .bind(p.jahr)
        .bind(&p.art)
        .bind(p.datum)
        .bind(serde_json::to_value(p.bekanntgabeweg).map_err(internal)?.as_str().unwrap_or("post"))
        .bind(serde_json::to_value(&p.angaben).map_err(internal)?)
        .bind(p.beleg_id)
        .bind(actor)
        .bind(ctx.now)
        .execute(ctx.db())
        .await?;
        let b = laden(ctx, id).await?;
        warnungen(ctx, &b);
        Ok(b)
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[schemars(rename = "BescheidReadPayload")]
#[serde(deny_unknown_fields)]
pub struct ReadPayload {
    /// The SHA-256 of the stored files (`file.store`), in page order: a PDF, a scan, or several
    /// photos of one Bescheid.
    pub pages: Vec<String>,
    /// Store pictures below the quality limits anyway: the Bescheid is not read, its values are typed.
    #[serde(default)]
    pub skip_quality_check: bool,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct BescheidRead {
    /// The document in the Belegablage, one Beleg with its pages (`bescheid.record` `beleg_id`).
    pub beleg_id: Uuid,
    pub pages: usize,
    /// What the installation's Bescheid reader read; None without one or when it failed: the
    /// values are typed. Nothing read is recorded before `bescheid.record`.
    pub reading: Option<decuma_ports::bescheid::BescheidReading>,
    /// The label of each read line by its key.
    pub row_names: BTreeMap<String, String>,
    /// The filed Meldung the reading belongs to; None without a read Steuerart and year.
    pub assignment: Option<bs::Assigned>,
    /// Every filed Meldung, newest year first: the choice when the proposal is not the right one.
    pub filed: Vec<bs::Filed>,
}

/// Every transmitted or externally filed Meldung a Bescheid can answer, newest year first.
async fn filed(ctx: &mut Ctx) -> Result<Vec<bs::Filed>, Error> {
    let arten: Vec<&str> = ["koerperschaftsteuer", "umsatzsteuer", "gewerbesteuer", EST]
        .iter()
        .filter_map(|s| bs::meldungsart(s))
        .collect();
    let rows: Vec<(String, String, i32, Option<String>)> = sqlx::query_as(
        "select distinct on (t.meldung) t.meldung, u.meldungsart, extract(year from u.von)::int,
                coalesce(u.stand ->> 'steuernummer', (select steuernummer from mandant))
           from uebermittelt t join uebermittlung u on u.id = t.uebermittlung_id
          where u.meldungsart = any($1) order by t.meldung, t.version desc",
    )
    .bind(&arten)
    .fetch_all(ctx.db())
    .await?;
    let mut v: Vec<bs::Filed> = rows
        .into_iter()
        .filter_map(|(meldung, art, year, steuernummer)| {
            let steuerart = ["koerperschaftsteuer", "umsatzsteuer", "gewerbesteuer", EST]
                .into_iter()
                .find(|s| bs::meldungsart(s) == Some(art.as_str()))?;
            let person = meldung
                .strip_prefix(&format!("est-{year}-"))
                .filter(|p| matches!(*p, "a" | "b"))
                .map(String::from);
            Some(bs::Filed {
                meldung,
                steuerart: steuerart.into(),
                year,
                steuernummer,
                person,
            })
        })
        .collect();
    v.sort_by(|a, b| b.year.cmp(&a.year).then(a.meldung.cmp(&b.meldung)));
    Ok(v)
}

pub struct BescheidLesen;

impl Command for BescheidLesen {
    const NAME: &'static str = "bescheid.read";
    const FREIGABEKLASSE: Option<decuma_commands::Freigabeklasse> = Some(decuma_commands::Freigabeklasse::LedgerWrite);
    const DESCRIPTION: &'static str = "Step 2 of capturing a Bescheid: stores the uploaded files (file.store; a PDF, a scan or several photos) as one document with pages, has the installation's Bescheid reader read it if one is configured, and proposes the filed Meldung it belongs to by Steuerart, year and Steuernummer. Records nothing: the read values are taken over with bescheid.record (beleg_id, the chosen Meldung's steuerart and year, angaben.rows). Without a reader the values are typed.";
    type Payload = ReadPayload;
    type Output = BescheidRead;
    async fn handle(p: ReadPayload, ctx: &mut Ctx) -> Result<BescheidRead, Error> {
        use sha2::Digest;
        let seiten = decuma_buchhaltung::eingang::checked_pages(ctx, &p.pages, p.skip_quality_check).await?;
        let identitaet = sha2::Sha256::digest(seiten.concat()).to_vec();
        let da: Option<Uuid> = sqlx::query_scalar(
            "select id from beleg where identitaet = $1 and dublette_von is null order by nummer limit 1",
        )
        .bind(&identitaet)
        .fetch_optional(ctx.db())
        .await?;
        let beleg_id = match da {
            Some(id) => id,
            None => decuma_buchhaltung::journal::neuer_beleg(ctx, &seiten, None, None, None, &[], None).await?,
        };
        let mut reading = None;
        // Pictures below the quality limits stored anyway are never read (ADR 0053).
        if let (Ok(port), false) = (
            ctx.services.get::<decuma_ports::bescheid::BescheidReader>(),
            p.skip_quality_check,
        ) {
            let ablage = ctx.services.get::<decuma_belege::Ablage>()?;
            let decuma_commands::Target::Mandant(m) = ctx.target else {
                return Err(internal("a Bescheid belongs to a Mandant"));
            };
            let mut pages = vec![];
            for h in &seiten {
                // A picture is read as its prepared copy (deskewed, cropped, contrast).
                let prepared: Option<Vec<u8>> = sqlx::query_scalar("select prepared_hash from datei where hash = $1")
                    .bind(h)
                    .fetch_one(ctx.db())
                    .await?;
                let l = prepared.unwrap_or_else(|| h.clone());
                let hash: [u8; 32] = l.as_slice().try_into().map_err(internal)?;
                let (d, inhalt) = ablage.lesen(ctx.db(), m, &hash).await?;
                pages.push(decuma_ports::Seite {
                    hash: hex::encode(&l),
                    stored_hash: hex::encode(h),
                    medientyp: d.medientyp,
                    inhalt,
                });
            }
            // ponytail: the provider is asked inside the Command's transaction, as the Hinweis port is.
            match port.0.read_bescheid(&pages).await {
                Ok(r) => {
                    if let Some(v) = &r.verbrauch {
                        ctx.emit(
                            "reading.usage",
                            json!({ "beleg_id": beleg_id, "einheiten": v.einheiten, "kosten": v.kosten, "modell": v.modell }),
                        );
                    }
                    reading = Some(r);
                }
                Err(_) => {
                    ctx.warn(
                        "not_read",
                        "The Bescheid could not be read; enter its values.",
                        "Der Bescheid ließ sich nicht lesen; trag seine Werte ein.",
                    );
                }
            }
        }
        let filed = filed(ctx).await?;
        let assignment = reading.as_ref().and_then(|r| {
            let (s, y) = (r.steuerart.as_ref()?, r.year.as_ref()?);
            Some(bs::assign(
                &s.value,
                y.value,
                r.steuernummer.as_ref().map(|n| n.value.as_str()),
                &filed,
            ))
        });
        let sp = ctx.sprache;
        let row_names = reading
            .iter()
            .flat_map(|r| {
                let steuerart = r.steuerart.as_ref().map(|s| s.value.as_str());
                let jahr = r.year.as_ref().map(|y| y.value);
                r.rows
                    .iter()
                    .map(move |z| (z.key.clone(), bs::zeile_name(steuerart, jahr, &z.key, sp)))
            })
            .collect();
        Ok(BescheidRead {
            beleg_id,
            pages: seiten.len(),
            reading,
            row_names,
            assignment,
            filed,
        })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[schemars(rename = "BescheideIdPayload")]
#[serde(deny_unknown_fields)]
pub struct IdPayload {
    pub id: Uuid,
}

pub struct Lesen;

impl Command for Lesen {
    const NAME: &'static str = "bescheid.get";
    const DESCRIPTION: &'static str = "One Bescheid with its Einspruchsfrist, the comparison with the declared values, the payments and the three ways (named, none chosen).";
    const KIND: Kind = Kind::Query;
    type Payload = IdPayload;
    type Output = Bescheid;
    async fn handle(p: IdPayload, ctx: &mut Ctx) -> Result<Bescheid, Error> {
        let b = laden(ctx, p.id).await?;
        warnungen(ctx, &b);
        Ok(b)
    }
}

pub use decuma_commands::chain::Leer;

pub struct Liste;

impl Command for Liste {
    const NAME: &'static str = "bescheid.list";
    const DESCRIPTION: &'static str = "Every recorded Bescheid, newest first.";
    const KIND: Kind = Kind::Query;
    type Payload = Leer;
    type Output = Vec<Bescheid>;
    async fn handle(_: Leer, ctx: &mut Ctx) -> Result<Vec<Bescheid>, Error> {
        let ids: Vec<Uuid> = sqlx::query_scalar("select id from bescheid order by datum desc, erfasst_am desc")
            .fetch_all(ctx.db())
            .await?;
        let mut v = vec![];
        for id in ids {
            v.push(laden(ctx, id).await?);
        }
        Ok(v)
    }
}

pub struct Bestaetigen;

impl Command for Bestaetigen {
    const NAME: &'static str = "bescheid.confirm";
    const FREIGABEKLASSE: Option<decuma_commands::Freigabeklasse> = Some(decuma_commands::Freigabeklasse::LedgerWrite);
    const DESCRIPTION: &'static str = "Confirms a Bescheid (\"Passt\"): closes the check and puts its payments and new Vorauszahlungen into the payment plan. Allowed with open deviations, which the warning names.";
    type Payload = IdPayload;
    type Output = Bescheid;
    async fn handle(p: IdPayload, ctx: &mut Ctx) -> Result<Bescheid, Error> {
        let b = laden(ctx, p.id).await?;
        if b.bestaetigt {
            return Err(
                Error::new(Code::Conflict, "the Bescheid is confirmed already").de("Der Bescheid ist schon bestätigt.")
            );
        }
        let actor = serde_json::to_value(&ctx.actor).map_err(internal)?;
        sqlx::query("insert into bescheid_bestaetigung (mandant_id, bescheid_id, actor, am) values ($1, $2, $3, $4)")
            .bind(ctx.target.id())
            .bind(p.id)
            .bind(actor)
            .bind(ctx.now)
            .execute(ctx.db())
            .await?;
        if !b.abweichungen.is_empty() {
            let namen: Vec<&str> = b.abweichungen.iter().map(|z| z.bezeichnung.as_str()).collect();
            let de = format!("Bestätigt mit offenen Abweichungen: {}.", namen.join(", "));
            ctx.warn(
                "deviations_open",
                &format!("Confirmed with open deviations: {}.", namen.join(", ")),
                &de,
            );
        }
        laden(ctx, p.id).await
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EinspruchPayload {
    pub bescheid_id: Uuid,
    /// The amount whose Aussetzung der Vollziehung is requested, if any.
    #[serde(default)]
    pub aussetzung_betrag: Option<Betrag>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Einspruch {
    pub einreichung: einreichung::Einreichung,
    /// An Einspruch does not postpone the payment (§ 361 Abs. 1 Satz 1 AO).
    #[serde(rename = "notice")]
    pub hinweis: String,
}

fn bezeichnung(b: &Bescheid, sp: Sprache) -> String {
    let n = steuer_name(&b.steuerart);
    let art = match b.art.as_str() {
        "vorauszahlungsbescheid" => format!("{n}-Vorauszahlungsbescheid"),
        "geaendert" => format!("geänderter {n}bescheid"),
        "zinsbescheid" => format!("Zinsbescheid zur {n}"),
        _ => format!("{n}bescheid"),
    };
    format!("{art} {} vom {}", b.jahr, sp.tag(b.datum))
}

pub struct EinspruchVorbereiten;

impl Command for EinspruchVorbereiten {
    const NAME: &'static str = "einspruch.prepare";
    const FREIGABEKLASSE: Option<decuma_commands::Freigabeklasse> = Some(decuma_commands::Freigabeklasse::Einreichung);
    const DESCRIPTION: &'static str = "Prepares an Einspruch against a Bescheid as an Einreichung: the formal parts from the master data and the Bescheid, and three fields the open layer never fills (Umfang, Begründung, Beweismittel), optionally the request for Aussetzung der Vollziehung with an amount. Whether to object depends on the case; the product decides nothing.";
    type Payload = EinspruchPayload;
    type Output = Einspruch;
    async fn handle(p: EinspruchPayload, ctx: &mut Ctx) -> Result<Einspruch, Error> {
        let b = laden(ctx, p.bescheid_id).await?;
        let sp = ctx.sprache;
        let steuernummer: Option<String> = sqlx::query_scalar("select steuernummer from mandant")
            .fetch_one(ctx.db())
            .await?;
        let name = bezeichnung(&b, sp);
        let mut felder = vec![
            ("Steuernummer".to_string(), steuernummer.unwrap_or_default()),
            ("Bescheid".into(), name.clone()),
            ("Umfang".into(), String::new()),
            ("Begründung".into(), String::new()),
            ("Beweismittel".into(), String::new()),
        ];
        if let Some(a) = p.aussetzung_betrag {
            felder.push(("Antrag auf Aussetzung der Vollziehung".into(), sp.eur(a)));
        }
        let inhalt = Inhalt {
            text: einreichung::einspruch_text(&felder),
            felder,
            anlagen: b.beleg_id.into_iter().collect(),
        };
        let id = einreichung::anlegen(ctx, "einspruch", "einspruch", json!({ "bescheid_id": b.id }), &inhalt).await?;
        Ok(Einspruch {
            einreichung: einreichung::laden(ctx, id).await?,
            hinweis: sp
                .pick(
                    "An Einspruch does not postpone the payment; it stays due on its day.",
                    "Ein Einspruch schiebt die Zahlung nicht auf; sie bleibt zu ihrem Tag fällig.",
                )
                .into(),
        })
    }
}

/// The Einspruchsfristen of open Bescheide for `frist.list`: until confirmed or an Einspruch is
/// filed; a passed day stays with its consequence.
pub async fn fristen(ctx: &mut Ctx, jahr: i32) -> Result<Vec<fristen::Frist>, Error> {
    let ids: Vec<Uuid> = sqlx::query_scalar(
        "select id from bescheid b where not exists(select 1 from bescheid_bestaetigung where bescheid_id = b.id)",
    )
    .fetch_all(ctx.db())
    .await?;
    let mut out = vec![];
    for id in ids {
        let b = laden(ctx, id).await?;
        let eingereicht = match b.einspruch_id {
            Some(e) => einreichung::laden(ctx, e).await?.eingereicht_am.is_some(),
            None => false,
        };
        let Some(bis) = b
            .frist_bis
            .filter(|d| chrono::Datelike::year(d) == jahr && !eingereicht)
        else {
            continue;
        };
        let heute = ctx.heute();
        let lage = fristen::lage_am(heute, bis);
        out.push(fristen::Frist {
            meldungsart: "einspruchsfrist".into(),
            zeitraum: fristen::ZeitraumInfo {
                von: b.datum,
                bis,
                kennung: bezeichnung(&b, ctx.sprache),
            },
            dauerfristverlaengerung: false,
            abgabe_bis: bis,
            zahlung_bis: None,
            schonfrist_bis: None,
            verschoben: vec![],
            feiertagspruefung: fristen::Feiertagspruefung::Landesfeiertage,
            hinweis: String::new(),
            lage,
            tage: (bis - heute).num_days(),
            folge: (lage == fristen::Lage::Abgelaufen).then(|| {
                ctx.sprache
                    .pick(
                        "Whether Wiedereinsetzung applies depends on your case.",
                        "Ob eine Wiedereinsetzung in Betracht kommt, hängt von deinem Fall ab.",
                    )
                    .into()
            }),
            folge_ohne_zahllast: None,
            norm: if b.art == "gemeinde" {
                "Rechtsbehelfsbelehrung".into()
            } else {
                "§ 355 Abs. 1 AO".into()
            },
            quelle_url: "https://www.gesetze-im-internet.de/ao_1977/__355.html".into(),
            antrag_id: None,
            bescheid_id: Some(id),
            anlagen: vec![],
            conditional: false,
            amount: None,
            voluntary: false,
            remind_on: None,
        });
    }
    Ok(out)
}
