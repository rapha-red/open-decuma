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

use crate::bescheid::{self as bs, Bekanntgabeweg, Einspruchsfrist, Orte, Zeile};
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
    pub abweichungen: Vec<Zeile>,
    /// Every line compared, also where it agrees: the figures behind "no difference".
    pub verglichen: Vec<Zeile>,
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

fn steuer_name(s: &str) -> String {
    match s {
        "koerperschaftsteuer" => "Körperschaftsteuer".into(),
        "gewerbesteuer" => "Gewerbesteuer".into(),
        "umsatzsteuer" => "Umsatzsteuer".into(),
        "einkommensteuer" => "Einkommensteuer".into(),
        "solidaritaetszuschlag" => "Solidaritätszuschlag".into(),
        x => x.into(),
    }
}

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
    let quelle = erklaerung(ctx, &steuerart, jahr, &art).await?;
    let bescheid_wert = |k: &str| angaben.zeilen.get(k).copied();
    let (verglichen, erklaert_herkunft, erklaert_meldung) = match &quelle {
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
        // Without documented lines of the Steuerart: the typed lines compared by their keys.
        None => {
            let z: Vec<(String, String, String)> = angaben
                .erklaert
                .keys()
                .map(|k| (k.clone(), k.clone(), k.clone()))
                .collect();
            (
                bs::vergleich_zeilen(&z, &|k| angaben.erklaert.get(k).copied(), &bescheid_wert),
                "eingegeben".to_string(),
                None,
            )
        }
    };
    let abweichungen: Vec<Zeile> = verglichen.iter().filter(|z| !z.abweichung.is_zero()).cloned().collect();
    // Abschlusszahlungen: one month after the Bekanntgabe (§ 36 Abs. 4 EStG over § 31 KStG).
    let faellig = match (&einspruchsfrist, k, l) {
        (Some(e), Some(k), Some(l)) => Some(bs::ein_monat_nach(
            e.bekanntgabe,
            &Orte {
                kalender: k,
                finanzamt: l,
                empfaenger: l,
            },
        )),
        _ => None,
    };
    let mut zahlungen: Vec<Zahlung> = angaben
        .zeilen
        .iter()
        .filter_map(|(k, b)| {
            k.strip_prefix("abschlusszahlung_").map(|s| Zahlung {
                steuer: s.into(),
                bezeichnung: format!("Abschlusszahlung {}", steuer_name(s)),
                betrag: *b,
                faellig,
            })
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
    let sp = ctx.sprache;
    let naechster_schritt = if bestaetigt {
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
        erklaert_herkunft,
        erklaert_meldung,
        zahlungen,
        wege: bs::WEGE.iter().map(|w| w.to_string()).collect(),
        bestaetigt,
        einspruch_id,
        naechster_schritt,
    })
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
    let meldungsart = match steuerart {
        "koerperschaftsteuer" => "koerperschaftsteuererklaerung",
        "umsatzsteuer" => "umsatzsteuererklaerung",
        "gewerbesteuer" => "gewerbesteuererklaerung",
        _ => return Ok(None),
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
    let v = decuma_regelwerk::gueltig(ctx.db(), "formulardefinition", "ust2a", ende).await?;
    let def = v.and_then(|v| {
        decuma_meldung::formular::Definition::aus_eintraegen("ust2a", v.gueltig_ab, v.inhalt.as_array()?).ok()
    });
    let label = |k: &str| {
        def.as_ref()
            .and_then(|d| d.felder.iter().find(|f| f.schluessel == k))
            .map_or_else(|| k.to_string(), |f| f.label.clone())
    };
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
    pub zeilen: Vec<Zeile>,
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
        });
    }
    Ok(out)
}
