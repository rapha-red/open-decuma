//! The Feststellungserklärung of a Personengesellschaft as a yearly return (issue #182; kb
//! jahresabschluss/feststellung-gewinnverteilung-personengesellschaft.md): reads the Rechtsform,
//! the Einkunftsart (`betrieb.set_activity`), the Gewinnermittlung (`master_data.set_from`), the
//! profit of the Gesamthand (the Einnahmenüberschussrechnung or the stored Jahresabschluss), the
//! Gesellschafter (`gesellschafter.create`, numbered in the order they were added), the Angaben of
//! the year (`filing.set_input`: key with origin and Vorab, the classification of each payment to a
//! Gesellschafter, Schuldzinsen, Ergänzungsbilanz, change of Gesellschafter), the Sonderbereich per
//! Gesellschafter (`sonderbereich.*`) and the recorded Gewerbesteuer Bescheide, and computes the
//! pure module `feststellung`.

use std::collections::BTreeMap;

use chrono::NaiveDate;
use decuma_commands::{Code, Command, Ctx, Error, Freigabeklasse, Kind, Sprache};
use decuma_core::{Betrag, Rechtsform, Uuid};
use decuma_mandant::mandant::Gewinnermittlung;
use decuma_meldung::tx;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::feststellung::{self as fe, Anlage, Beteiligter, Eingabe, Einordnung, Gewerbe, Herkunft, Zahlung};
use crate::jahr_meldung::{Berechnung, Frage, Zeile, zwei};

pub const FESTSTELLUNG: &str = "feststellungserklaerung";

/// The Angaben of the Feststellungserklärung (`filing.set_input`); `zahlung.<Buchung>` and
/// `ergaenzung.<Gesellschafter>` besides.
pub const ANGABEN: &[&str] = &[
    "gewinnverteilung",
    "gesellschafterwechsel",
    "schuldzinsen",
    "schuldzinsen_anlagevermoegen",
    "ergaenzungsbilanz",
    // § 35 EStG without a recorded Bescheid (kb, Regel 12).
    "messbetrag",
    "gewerbesteuer",
    "gewerbeertrag",
    "fehlbetraege_vorjahr",
    "gewerbesteuererklaerung_verlangt",
    "gewerbesteuererklaerung",
];

/// Angabe `gewinnverteilung`: the general key per Gesellschafter with its origin and the
/// Vorabvergütungen of the Gesellschaftsvertrag.
#[derive(Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Gewinnverteilung {
    pub origin: Herkunft,
    /// Weight per gesellschafter_id (60 and 40, or 2 and 1).
    pub shares: BTreeMap<Uuid, Betrag>,
    #[serde(default)]
    pub vorab: BTreeMap<Uuid, Betrag>,
}

/// Angabe `zahlung.<buchung_id>`: whom a payment booked as expense went to and what it is.
#[derive(Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ZahlungEinordnung {
    pub gesellschafter_id: Uuid,
    pub classification: Einordnung,
}

/// Checks the shape of an Angabe of the Feststellungserklärung (called by `filing.set_input`).
pub fn angabe_pruefen(zeile: &str, wert: &Value) -> Result<(), Error> {
    let falsch = |en: &str, de: &str| Err(Error::new(Code::Validation, en.to_string()).de(de.to_string()));
    match zeile {
        "gewinnverteilung" => match serde_json::from_value::<Gewinnverteilung>(wert.clone()) {
            Ok(g) if g.shares.values().all(|w| *w >= Betrag::ZERO) && g.shares.values().any(|w| *w > Betrag::ZERO) => {
                Ok(())
            }
            _ => falsch(
                "state { origin: gesellschaftsvertrag | beitragswerte | gleiche_anteile_bestaetigt, shares: { gesellschafter_id: weight }, vorab: { gesellschafter_id: amount } }",
                "Gib den Schlüssel je Gesellschafter mit seiner Herkunft an.",
            ),
        },
        "gesellschafterwechsel"
        | "ergaenzungsbilanz"
        | "fehlbetraege_vorjahr"
        | "gewerbesteuererklaerung_verlangt"
        | "gewerbesteuererklaerung"
            if !wert.is_boolean() =>
        {
            falsch("answer with true or false", "Antworte mit ja oder nein.")
        }
        z if z.starts_with("zahlung.") => match serde_json::from_value::<ZahlungEinordnung>(wert.clone()) {
            Ok(_) => Ok(()),
            Err(_) => falsch(
                "state { gesellschafter_id, classification: sonderverguetung | vorabverguetung | entnahme }",
                "Gib an, an welchen Gesellschafter die Zahlung ging und wie sie einzuordnen ist.",
            ),
        },
        "schuldzinsen" | "schuldzinsen_anlagevermoegen" | "messbetrag" | "gewerbesteuer" | "gewerbeertrag" => {
            match wert.as_str().map(str::parse::<Betrag>) {
                Some(Ok(b)) if b >= Betrag::ZERO => Ok(()),
                _ => falsch("state an amount", "Gib einen Betrag an."),
            }
        }
        z if z.starts_with("ergaenzung.") && wert.as_str().map(str::parse::<Betrag>).is_none_or(|b| b.is_err()) => {
            falsch("state an amount", "Gib einen Betrag an.")
        }
        _ => Ok(()),
    }
}

fn betrag(v: Option<&Value>) -> Option<Betrag> {
    v?.as_str()?.parse().ok()
}

/// The question of an open point (de, en, norm).
fn frage(k: &str, namen: &BTreeMap<String, String>, sp: Sprache) -> (String, String) {
    let name = |p: &str| namen.get(k.trim_start_matches(p)).cloned().unwrap_or_default();
    let (en, de, norm): (String, String, &str) = match k {
        "gewinnverteilung" => (
            "How is the profit distributed? State the agreed shares per Gesellschafter (origin gesellschaftsvertrag); without them the agreed values of the contributions (beitragswerte); only if neither is agreed, equal shares you confirm (gleiche_anteile_bestaetigt). Add Vorabvergütungen of the Gesellschaftsvertrag.".into(),
            "Wie wird der Gewinn verteilt? Gib die vereinbarten Anteile je Gesellschafter an; ohne sie das Verhältnis der vereinbarten Werte der Beiträge; nur wenn beides nicht vereinbart ist, gleiche Anteile, die du bestätigst. Vorabvergütungen aus dem Gesellschaftsvertrag dazu.".into(),
            "§ 709 Abs. 3 BGB",
        ),
        "gesellschafterwechsel" => (
            "Did a Gesellschafter join or leave during the year?".into(),
            "Ist im Jahr ein Gesellschafter ein- oder ausgetreten?".into(),
            "Anlage FB",
        ),
        "schuldzinsen" => (
            "How much interest on debts (Schuldzinsen) did the company pay in the year?".into(),
            "Wie hoch waren die Schuldzinsen der Gesellschaft im Jahr?".into(),
            "§ 4 Abs. 4a EStG",
        ),
        "schuldzinsen_anlagevermoegen" => (
            "How much of it is interest on loans financing Anlagevermögen?".into(),
            "Wie viel davon sind Zinsen für Darlehen zur Finanzierung von Anlagevermögen?".into(),
            "§ 4 Abs. 4a Satz 5 EStG",
        ),
        "ergaenzungsbilanz" => (
            "Is there an Ergänzungsbilanz (or Anlage ER) for a Gesellschafter?".into(),
            "Gibt es für einen Gesellschafter eine Ergänzungsbilanz (oder Anlage ER)?".into(),
            "Anlage FE-G, Zeile 104",
        ),
        "messbetrag" => (
            "Record the Gewerbesteuermessbescheid of the year (bescheid.record, steuerart gewerbesteuer), or state the Messbetrag of the Gewerbesteuererklärung of the same year (messbetrag). If the Gewerbeertrag rounded down to full 100 Euro does not exceed the Freibetrag of 24,500 Euro, state the Gewerbeertrag instead (gewerbeertrag): the Messbetrag is then zero. The shares in percent are shown already.".into(),
            "Erfasse den Gewerbesteuermessbescheid des Jahres oder gib den Messbetrag aus der Gewerbesteuererklärung desselben Jahres an. Liegt der auf volle 100 Euro abgerundete Gewerbeertrag nicht über dem Freibetrag von 24.500 Euro, gib stattdessen den Gewerbeertrag an: dann ist der Messbetrag null. Die Anteile in Prozent stehen schon fest.".into(),
            "§ 35 Abs. 2 und 3 EStG; § 11 Abs. 1 Satz 3 Nr. 1 GewStG",
        ),
        "fehlbetraege_vorjahr" => (
            "Were vortragsfähige Fehlbeträge of the Gewerbesteuer gesondert festgestellt at the end of the prior year?".into(),
            "Sind zum Schluss des Vorjahrs vortragsfähige Fehlbeträge der Gewerbesteuer gesondert festgestellt worden?".into(),
            "§ 25 Abs. 1 Nr. 6 GewStDV",
        ),
        "gewerbesteuererklaerung_verlangt" => (
            "Did the Finanzamt ask for a Gewerbesteuererklärung of the year?".into(),
            "Hat das Finanzamt eine Gewerbesteuererklärung für das Jahr verlangt?".into(),
            "§ 25 Abs. 1 Nr. 7 GewStDV",
        ),
        "gewerbesteuererklaerung.gewerbeertrag" => (
            "The Gewerbeertrag exceeds 24,500 Euro; then a Gewerbesteuererklärung is due, even though the Messbetrag is zero. If it is filed, record it (true); otherwise it still has to be prepared.".into(),
            "Der Gewerbeertrag liegt über 24.500 Euro; dann ist eine Gewerbesteuererklärung abzugeben, auch wenn der Messbetrag null ist. Ist sie abgegeben, erfasse sie; sonst ist sie noch zu erstellen.".into(),
            "§ 25 Abs. 1 Nr. 1 GewStDV",
        ),
        "gewerbesteuererklaerung.fehlbetraege" => (
            "Vortragsfähige Fehlbeträge were festgestellt at the end of the prior year; then a Gewerbesteuererklärung is due, even though the Gewerbeertrag does not exceed 24,500 Euro and the Messbetrag is zero. If it is filed, record it (true); otherwise it still has to be prepared.".into(),
            "Zum Schluss des Vorjahrs sind vortragsfähige Fehlbeträge festgestellt; dann ist eine Gewerbesteuererklärung abzugeben, auch wenn der Gewerbeertrag 24.500 Euro nicht übersteigt und der Messbetrag null ist. Ist sie abgegeben, erfasse sie; sonst ist sie noch zu erstellen.".into(),
            "§ 25 Abs. 1 Nr. 6 GewStDV",
        ),
        "gewerbesteuererklaerung.verlangt" => (
            "The Finanzamt asked for a Gewerbesteuererklärung; it is due even though the Messbetrag is zero. If it is filed, record it (true); otherwise it still has to be prepared.".into(),
            "Das Finanzamt hat eine Gewerbesteuererklärung verlangt; sie ist abzugeben, auch wenn der Messbetrag null ist. Ist sie abgegeben, erfasse sie; sonst ist sie noch zu erstellen.".into(),
            "§ 25 Abs. 1 Nr. 7 GewStDV",
        ),
        "gewerbesteuerbescheid" => (
            "Record the Gewerbesteuerbescheid of the Gemeinde for the year (bescheid.record, kind gemeinde), or state the Gewerbesteuer of the Gewerbesteuererklärung of the same year (gewerbesteuer): the Gewerbesteuer actually to pay comes from it.".into(),
            "Erfasse den Gewerbesteuerbescheid der Gemeinde für das Jahr oder gib die Gewerbesteuer aus der Gewerbesteuererklärung desselben Jahres an: die tatsächlich zu zahlende Gewerbesteuer stammt daraus.".into(),
            "§ 35 Abs. 4 EStG",
        ),
        z if z.starts_with("ergaenzung.") => (
            format!("What is the result of the Ergänzungsbilanz of {} (0 if there is none)?", name("ergaenzung.")),
            format!("Wie hoch ist das Ergebnis der Ergänzungsbilanz von {} (0, wenn es keine gibt)?", name("ergaenzung.")),
            "Anlage FE-G, Zeile 104",
        ),
        z if z.starts_with("zahlung.") => (
            format!("{}: which Gesellschafter received it, and is it a Sondervergütung (no basis in the Gesellschaftsvertrag), a Vorabvergütung or an Entnahme?", name("zahlung.")),
            format!("{}: An welchen Gesellschafter ging die Zahlung, und ist sie eine Sondervergütung (ohne Grundlage im Gesellschaftsvertrag), eine Vorabvergütung oder eine Entnahme?", name("zahlung.")),
            "§ 15 Abs. 1 Satz 1 Nr. 2 EStG",
        ),
        _ => (k.into(), k.into(), ""),
    };
    (sp.pick(&en, &de).to_string(), norm.to_string())
}

/// The neutral refusal of a limit of the core path, with its next step.
fn grenze(k: &str, namen: &BTreeMap<String, String>, rf: Rechtsform) -> Error {
    let anders = "That depends on your case. Decuma does not compute it; file the return by hand and record it as filed elsewhere (record_external).";
    let anders_de = "Das hängt von deinem Fall ab. Decuma rechnet es nicht; gib die Erklärung von Hand ab und vermerke sie als extern abgegeben.";
    let e = |en: String, de: String| Error::new(Code::NotAllowed, en).de(de);
    match k {
        "rechtsform" => e(
            format!("the Feststellungserklärung is computed for a GbR, PartG, OHG or KG, not for a {}", rf.bezeichnung()),
            format!("Die Feststellungserklärung wird für eine GbR, PartG, OHG oder KG berechnet, nicht für eine {}.", rf.bezeichnung()),
        )
        .next(anders)
        .next_de(anders_de),
        "euer_handelsgesellschaft" => e(
            "an OHG or KG is a Handelsgesellschaft and keeps books with a balance sheet; the Feststellung is not computed from an Einnahmenüberschussrechnung".into(),
            "Eine OHG oder KG ist Handelsgesellschaft und muss Bücher führen und bilanzieren; die Feststellung wird aus einer Einnahmenüberschussrechnung nicht gerechnet.".into(),
        )
        .next("Check the Rechtsform or the Gewinnermittlung in the master data.")
        .next_de("Rechtsform oder Gewinnermittlung in den Stammdaten prüfen"),
        "einkunftsart" => e(
            "whether the company is gewerblich or freiberuflich is not stated".into(),
            "Ob die Gesellschaft gewerblich oder freiberuflich tätig ist, ist nicht angegeben.".into(),
        )
        .next("State taetigkeitsart with betrieb.set_activity.")
        .next_de("Unter Konto > Unternehmen angeben, ob die Tätigkeit gewerblich oder freiberuflich ist"),
        "beteiligte" => e(
            "the Feststellungserklärung needs at least two Gesellschafter".into(),
            "Die Feststellungserklärung braucht mindestens zwei Gesellschafter.".into(),
        )
        .next("Add the Gesellschafter (gesellschafter.create).")
        .next_de("Gesellschafter anlegen"),
        "gesellschafterwechsel" => e(
            "a Gesellschafter joined or left in the year; splitting the income over the periods is not part of the core path".into(),
            "Ein Gesellschafter ist im Jahr ein- oder ausgetreten; die Aufteilung der Einkünfte auf die Zeiträume rechnet Decuma nicht.".into(),
        )
        .next(anders)
        .next_de(anders_de),
        "schuldzinsen" => e(
            "the Schuldzinsen exceed 2,050 Euro; whether and how much is added back under § 4 Abs. 4a EStG is not computed for a Personengesellschaft".into(),
            "Die Schuldzinsen übersteigen 2.050 Euro; ob und in welcher Höhe sie nach § 4 Abs. 4a EStG hinzuzurechnen sind, rechnet Decuma für eine Personengesellschaft nicht.".into(),
        )
        .next(anders)
        .next_de(anders_de),
        z if z.starts_with("kommanditist_verlust.") => {
            let n = namen.get(&z["kommanditist_verlust.".len()..]).cloned().unwrap_or_default();
            e(
                format!("Kommanditist {n} has a loss share; whether it can be offset (§ 15a EStG) is not decided by Decuma"),
                format!("Auf Kommanditist {n} entfällt ein Verlust; ob er ausgleichsfähig ist (§ 15a EStG), entscheidet Decuma nicht."),
            )
            .next(anders)
            .next_de(anders_de)
        }
        z if z.starts_with("zahlung.") => {
            let n = namen.get(&z["zahlung.".len()..]).cloned().unwrap_or_default();
            e(
                format!("{n} is booked as expense of the company but classified as Entnahme; that is not part of the core path"),
                format!("{n} ist als Aufwand der Gesellschaft gebucht, aber als Entnahme eingeordnet; das rechnet Decuma nicht."),
            )
            .next("Correct the Buchung (Storno, then book the Entnahme on the Privatkonto of the Gesellschafter).")
            .next_de("Buchung korrigieren (Storno, dann die Entnahme auf dem Privatkonto des Gesellschafters buchen)")
        }
        _ => e(k.into(), k.into()),
    }
}

/// A payment of the year booked as expense with a Geschäftspartner who is Gesellschafter.
struct Gezahlt {
    buchung: Uuid,
    text: String,
    betrag: Betrag,
}

async fn zahlungen(ctx: &mut Ctx, betrieb: Uuid, jahr: i32, aufwand: &[String]) -> Result<Vec<Gezahlt>, Error> {
    let verborgen: Vec<Uuid> = decuma_mandant::richtlinie::lohn_verborgen(ctx)
        .await?
        .into_keys()
        .collect();
    let rows: Vec<(Uuid, i64, NaiveDate, String, String, Betrag)> = sqlx::query_as(
        "select b.id, b.nummer, b.datum, case when b.id = any($4) then 'Lohn' else b.text end, g.name,
                sum(case when l.seite = 'soll' then l.betrag else -l.betrag end)
           from buchung b join buchung_partner p on p.buchung_id = b.id
           join geschaeftspartner g on g.id = p.geschaeftspartner_id
           join buchungszeile l on l.buchung_id = b.id
          where b.betrieb_id = $1 and b.datum between make_date($2, 1, 1) and make_date($2, 12, 31) and g.beziehung = 'gesellschafter'
            and l.konto = any($3) and b.storno_von is null
            and not exists(select 1 from buchung s where s.storno_von = b.id)
          group by b.id, b.nummer, b.datum, b.text, g.name order by b.nummer",
    )
    .bind(betrieb)
    .bind(jahr)
    .bind(aufwand)
    .bind(&verborgen)
    .fetch_all(ctx.db())
    .await?;
    let sp = ctx.sprache;
    Ok(rows
        .into_iter()
        .filter(|r| !r.5.is_zero())
        .map(|(id, nr, d, text, name, betrag)| Gezahlt {
            buchung: id,
            text: tx(
                sp,
                format!("Buchung {nr} of {d} to {name}, {} ({text})", sp.eur(betrag)),
                format!(
                    "Buchung {nr} vom {} an {name}, {} ({text})",
                    Sprache::De.tag(d),
                    Sprache::De.eur(betrag)
                ),
            ),
            betrag,
        })
        .collect())
}

/// The newest row per key of the Sonderbereich: (id, entry).
async fn sonder_eintraege(ctx: &mut Ctx) -> Result<Vec<(Uuid, Eintrag)>, Error> {
    let rows: Vec<(String, Value)> = sqlx::query_as(
        "select distinct on (schluessel) schluessel, wert from pflicht_angabe where schluessel like 'sonderbereich:%'
          order by schluessel, nr desc",
    )
    .fetch_all(ctx.db())
    .await?;
    Ok(rows
        .into_iter()
        .filter_map(|(k, v)| {
            Some((
                k["sonderbereich:".len()..].parse().ok()?,
                serde_json::from_value(v).ok()?,
            ))
        })
        .collect())
}

async fn messbescheid(ctx: &mut Ctx, jahr: i32, gemeinde: bool, zeile: &str) -> Result<Option<Betrag>, Error> {
    let v: Option<Option<String>> = sqlx::query_scalar(
        "select angaben->'rows'->>$3 from bescheid where steuerart = 'gewerbesteuer' and jahr = $1
            and (art = 'gemeinde') = $2 and art in ('jahresbescheid', 'geaendert', 'gemeinde')
          order by datum desc, erfasst_am desc limit 1",
    )
    .bind(jahr)
    .bind(gemeinde)
    .bind(zeile)
    .fetch_optional(ctx.db())
    .await?;
    Ok(v.flatten().and_then(|x| x.parse().ok()))
}

fn wartet_euer(jahr: i32) -> Error {
    Error::new(
        Code::Conflict,
        format!("the Einnahmenüberschussrechnung {jahr} has open questions; the Feststellung starts from its profit"),
    )
    .de(format!(
        "Die Einnahmenüberschussrechnung {jahr} hat offene Rückfragen; die Feststellung beginnt bei ihrem Gewinn."
    ))
    .next(format!(
        "Answer the questions of the Einnahmenüberschussrechnung (#/steuern/euer-{jahr})."
    ))
    .next_de("Rückfragen der Einnahmenüberschussrechnung beantworten")
}

pub async fn als_meldung(ctx: &mut Ctx, jahr: i32) -> Result<Berechnung, Error> {
    let sp = ctx.sprache;
    let art: String = sqlx::query_scalar("select mandantenart from mandant")
        .fetch_one(ctx.db())
        .await?;
    if art != "personengesellschaft" {
        return Err(Error::new(
            Code::NotAllowed,
            "the Feststellungserklärung is the return of a Personengesellschaft",
        )
        .de("Die Feststellungserklärung gibt eine Personengesellschaft ab.")
        // Without it the default next step of not_allowed speaks of access rights.
        .next("This Mandant files the other returns listed under Steuern.")
        .next_de("Dieser Mandant gibt die anderen Erklärungen unter Steuern ab."));
    }
    let bis = NaiveDate::from_ymd_opt(jahr, 12, 31)
        .ok_or_else(|| Error::new(Code::Validation, "no such year").de("Dieses Jahr gibt es nicht."))?;
    let rf = decuma_mandant::mandant::rechtsform(ctx)
        .await?
        .unwrap_or(Rechtsform::Gbr);
    let betrieb = decuma_buchhaltung::betrieb(ctx, None).await?;
    let taetigkeit: Option<String> = sqlx::query_scalar("select taetigkeitsart from betrieb where id = $1")
        .bind(betrieb)
        .fetch_one(ctx.db())
        .await?;
    let gewinnermittlung = decuma_mandant::mandant::gewinnermittlung(ctx, bis).await?;
    let mut b = Berechnung::default();
    let Some(gewinnermittlung) = gewinnermittlung else {
        b.nicht_unterstuetzt = Some(decuma_mandant::mandant::gewinnermittlung_fehlt(ctx).await?);
        return Ok(b);
    };
    let bilanz = gewinnermittlung == Gewinnermittlung::Bilanz;
    // The profit of the Gesamthand: line 98 of the Anlage EÜR, or the result of the stored Jahresabschluss.
    let gesamthand = if bilanz || matches!(rf, Rechtsform::Ohg | Rechtsform::Kg) {
        let w: Option<Value> = sqlx::query_scalar(
            "select werte from jahresabschluss where betrieb_id = $1 and jahr = $2 order by version desc limit 1",
        )
        .bind(betrieb)
        .bind(jahr)
        .fetch_optional(ctx.db())
        .await?;
        w.and_then(|w| betrag(w.get("jahresergebnis")))
    } else {
        let x = crate::euer_befehle::rechnen(ctx, jahr, None).await?;
        if !x.rueckfragen.is_empty() || x.unsupported.is_some() {
            return Ok(Berechnung::leer(wartet_euer(jahr)));
        }
        Some(x.e.zeilen.get(&x.formular.gewinn).copied().unwrap_or_default())
    };
    let angaben = crate::jahr_meldung::angaben_lesen(ctx, FESTSTELLUNG, jahr).await?;
    let gesellschafter: Vec<(Uuid, String)> =
        sqlx::query_as("select id, name from gesellschafter where betrieb_id = $1 order by angelegt_am, name")
            .bind(betrieb)
            .fetch_all(ctx.db())
            .await?;
    let mut namen: BTreeMap<String, String> = gesellschafter.iter().map(|(i, n)| (i.to_string(), n.clone())).collect();
    let verteilung: Option<Gewinnverteilung> = angaben
        .get("gewinnverteilung")
        .and_then(|v| serde_json::from_value(v.clone()).ok());
    let ergaenzung = angaben.get("ergaenzungsbilanz").and_then(Value::as_bool);
    let von = NaiveDate::from_ymd_opt(jahr, 1, 1).unwrap_or(bis);
    let mut sonder: BTreeMap<Uuid, Betrag> = BTreeMap::new();
    for (_, e) in sonder_eintraege(ctx).await? {
        if !e.cancelled && e.date >= von && e.date <= bis {
            *sonder.entry(e.gesellschafter_id).or_default() += e.betrag();
        }
    }
    let beteiligte: Vec<Beteiligter> = gesellschafter
        .iter()
        .map(|(id, _)| Beteiligter {
            id: id.to_string(),
            schluessel: verteilung
                .as_ref()
                .and_then(|v| v.shares.get(id).copied())
                .unwrap_or_default(),
            vorab: verteilung
                .as_ref()
                .and_then(|v| v.vorab.get(id).copied())
                .unwrap_or_default(),
            sonder: sonder.get(id).copied().unwrap_or_default(),
            ergaenzung: (ergaenzung == Some(true)).then(|| betrag(angaben.get(&format!("ergaenzung.{id}")))),
            kommanditist: false,
        })
        .collect();
    let plan = decuma_buchhaltung::journal::plan(ctx, betrieb, bis, false).await?;
    let aufwand: Vec<String> = plan
        .konten
        .values()
        .filter(|k| k.art == "aufwand")
        .map(|k| k.nummer.clone())
        .collect();
    let mut liste = vec![];
    for z in zahlungen(ctx, betrieb, jahr, &aufwand).await? {
        let key = z.buchung.to_string();
        let e: Option<ZahlungEinordnung> = angaben
            .get(&format!("zahlung.{key}"))
            .and_then(|v| serde_json::from_value(v.clone()).ok());
        let an = e
            .as_ref()
            .and_then(|e| gesellschafter.iter().position(|g| g.0 == e.gesellschafter_id));
        namen.insert(key.clone(), z.text);
        liste.push(Zahlung {
            id: key,
            an: an.unwrap_or(0),
            betrag: z.betrag,
            einordnung: e.filter(|_| an.is_some()).map(|e| e.classification),
        });
    }
    let schuldzinsen = betrag(angaben.get("schuldzinsen"));
    let av = betrag(angaben.get("schuldzinsen_anlagevermoegen")).or(schuldzinsen.filter(|s| s.is_zero()));
    // § 35 EStG (kb, Regel 12): the Bescheide first, else the Gewerbesteuererklärung of the year.
    let erklaerung_mb = betrag(angaben.get("messbetrag"));
    let messbetrag = messbescheid(ctx, jahr, false, "steuermessbetrag")
        .await?
        .or(erklaerung_mb);
    let gewerbesteuer = messbescheid(ctx, jahr, true, "gewerbesteuer")
        .await?
        .or(betrag(angaben.get("gewerbesteuer")));
    // Freibetrag and the limit of § 25 Abs. 1 Nr. 1 GewStDV from the rule data of the year; without
    // them the zero Messbetrag is not derived and the Messbetrag is asked for.
    let grenzen = match decuma_buchhaltung::regeln::version(ctx, "einkommensteuer", "veranlagung", bis).await {
        Ok(v) => {
            let p = decuma_einkommensteuer::Parameter::aus_inhalt(jahr, &Value::Array(v.inhalt));
            p.d("gewerbe", "freibetrag")
                .ok()
                .zip(p.d("gewerbesteuererklaerung", "gewerbeertrag_ueber").ok())
        }
        Err(_) => None,
    };
    let bool_angabe = |k: &str| angaben.get(k).and_then(Value::as_bool);
    let eingabe = Eingabe {
        rechtsform: rf,
        gewerblich: taetigkeit.as_deref().map(|t| t != "freiberuflich"),
        bilanz,
        gesamthand: gesamthand.unwrap_or_default(),
        herkunft: verteilung.as_ref().map(|v| v.origin),
        beteiligte,
        zahlungen: liste,
        schuldzinsen: schuldzinsen.zip(av),
        wechsel: angaben.get("gesellschafterwechsel").and_then(Value::as_bool),
        gewerbe: Gewerbe {
            messbetrag,
            gewerbesteuer,
            gewerbeertrag: betrag(angaben.get("gewerbeertrag")).filter(|_| grenzen.is_some()),
            erklaerung_erfasst: erklaerung_mb.is_some() || bool_angabe("gewerbesteuererklaerung") == Some(true),
            fehlbetraege_vorjahr: bool_angabe("fehlbetraege_vorjahr"),
            erklaerung_verlangt: bool_angabe("gewerbesteuererklaerung_verlangt"),
            freibetrag: grenzen.map(|g| g.0).unwrap_or_default(),
            erklaerung_grenze: grenzen.map(|g| g.1).unwrap_or_default(),
        },
    };
    let (r, offen) = fe::rechnen(&eingabe);
    if let Some(o) = offen.iter().find(|o| o.grenze) {
        b.nicht_unterstuetzt = Some(grenze(&o.schluessel, &namen, rf));
    }
    if gesamthand.is_none() && b.nicht_unterstuetzt.is_none() {
        return Ok(Berechnung::leer(crate::ertrag_befehle::wartet(jahr)));
    }
    if ergaenzung.is_none() {
        let (f, norm) = frage("ergaenzungsbilanz", &namen, sp);
        b.rueckfragen.push(Frage {
            schluessel: "ergaenzungsbilanz".into(),
            frage: f,
            norm,
        });
    }
    for o in offen.iter().filter(|o| !o.grenze) {
        // The total is stated; the part for Anlagevermögen is asked next.
        let k = if o.schluessel == "schuldzinsen" && schuldzinsen.is_some() {
            "schuldzinsen_anlagevermoegen"
        } else {
            &o.schluessel
        };
        let (f, norm) = frage(k, &namen, sp);
        b.rueckfragen.push(Frage {
            // The reasons of § 25 GewStDV are answered by the one Angabe.
            schluessel: k
                .split('.')
                .next()
                .filter(|x| *x == "gewerbesteuererklaerung")
                .unwrap_or(k)
                .into(),
            frage: f,
            norm,
        });
    }
    if let Some(r) = &r {
        b.zeilen = zeilen(r, &gesellschafter, &angaben, jahr, sp);
    }
    b.bericht = json!({
        "rechnung": r,
        "gesellschafter": gesellschafter.iter().enumerate().map(|(i, (id, n))| json!({ "nr": i + 1, "gesellschafter_id": id, "name": n })).collect::<Vec<_>>(),
        "zahlungen": eingabe.zahlungen.iter().map(|z| json!({ "buchung_id": z.id, "text": namen.get(&z.id), "amount": z.betrag, "classification": z.einordnung })).collect::<Vec<_>>(),
    });
    b.zusatz = json!({ "gesellschafter": gesellschafter.iter().map(|g| g.0).collect::<Vec<_>>() });
    Ok(b)
}

/// The form lines are those of the ELSTER Anleitung 2025 (kb, "Rechtsgrundlagen"); for another
/// year the rows carry no line.
fn zeilen(
    r: &fe::Rechnung,
    ges: &[(Uuid, String)],
    angaben: &BTreeMap<String, Value>,
    jahr: i32,
    sp: Sprache,
) -> Vec<Zeile> {
    let anlage = r.anlage;
    let linie = |z: u32, nr: Option<u32>, w: Betrag| -> Vec<(String, Betrag)> {
        if jahr != 2025 {
            return vec![];
        }
        vec![(
            match nr {
                Some(n) => format!("{}, Zeile {z} (Beteiligter {n})", anlage.name()),
                None => format!("{}, Zeile {z}", anlage.name()),
            },
            w,
        )]
    };
    let zeile = |k: String,
                 nr: Option<u32>,
                 en: String,
                 de: String,
                 herkunft: &str,
                 w: Option<Betrag>,
                 f: Vec<(String, Betrag)>| Zeile {
        formularzeile: f.first().map(|x| x.0.clone()),
        schluessel: k,
        // The line number only where the form lines of the year are known.
        nr: nr.filter(|_| !f.is_empty()),
        bezeichnung: tx(sp, en, de),
        formular: f,
        herkunft: herkunft.into(),
        wert: w.map(zwei),
    };
    let mut v = vec![];
    for (z, en, de, w) in [
        (
            3,
            "Laufende Einkünfte of the Gesamthand",
            "Laufende Einkünfte der Gesamthand",
            r.laufend,
        ),
        (
            5,
            "Einkünfte from Ergänzungsbilanzen",
            "Einkünfte aus Ergänzungsbilanzen",
            r.ergaenzung,
        ),
        (6, "Vorabvergütungen", "Vorabvergütungen", r.vorab),
        (
            7,
            "Saldo of Sonderbetriebseinnahmen and -ausgaben",
            "Saldo Sonderbetriebseinnahmen und -ausgaben",
            r.sonder,
        ),
    ] {
        v.push(zeile(
            format!("gesellschaft.zeile_{z}"),
            Some(z),
            en.into(),
            de.into(),
            "berechnet",
            Some(w),
            linie(z, None, w),
        ));
    }
    v.push(zeile(
        "gesellschaft.einkuenfte".into(),
        None,
        "Einkünfte of the company".into(),
        "Einkünfte der Gesellschaft".into(),
        "rechenschritt",
        Some(r.summe),
        vec![],
    ));
    // A zero Messbetrag (Gewerbeertrag up to the Freibetrag) leaves the lines of § 35 empty.
    let null = r.messbetrag.is_some_and(|m| m.is_zero());
    if anlage == Anlage::FeG {
        v.push(zeile(
            "gesellschaft.messbetrag".into(),
            Some(27),
            "Gewerbesteuer-Messbetrag".into(),
            "Gewerbesteuer-Messbetrag".into(),
            "bescheid",
            r.messbetrag,
            r.messbetrag
                .filter(|_| !null)
                .map(|w| linie(27, None, w))
                .unwrap_or_default(),
        ));
        v.push(zeile(
            "gesellschaft.gewerbesteuer".into(),
            None,
            "Gewerbesteuer actually to pay".into(),
            "Tatsächlich zu zahlende Gewerbesteuer".into(),
            "bescheid",
            r.gewerbesteuer,
            vec![],
        ));
    }
    let [z1, z2, z3, z4] = anlage.zeilen();
    for (a, (id, name)) in r.anteile.iter().zip(ges) {
        let n = a.nr;
        let k = |x: &str| format!("beteiligter_{n}.{x}");
        let ergaenzt = angaben.contains_key(&format!("ergaenzung.{id}"));
        let vorab = angaben
            .get("gewinnverteilung")
            .is_some_and(|g| g["vorab"].get(id.to_string()).is_some());
        for (x, z, en, de, herkunft, w) in [
            (
                "laufend",
                z1,
                "laufende Einkünfte",
                "laufende Einkünfte",
                "berechnet",
                a.laufend,
            ),
            (
                "ergaenzung",
                z2,
                "Ergänzungsbilanz",
                "Ergänzungsbilanz",
                if ergaenzt { "angabe" } else { "berechnet" },
                a.ergaenzung,
            ),
            (
                "vorab",
                z3,
                "Vorabvergütung",
                "Vorabvergütung",
                if vorab { "angabe" } else { "berechnet" },
                a.vorab,
            ),
            ("sonder", z4, "Sonderbereich", "Sonderbereich", "berechnet", a.sonder),
        ] {
            v.push(zeile(
                k(x),
                Some(z),
                format!("{name}: {en}"),
                format!("{name}: {de}"),
                herkunft,
                Some(w),
                linie(z, Some(n), w),
            ));
        }
        v.push(zeile(
            k("einkuenfte"),
            None,
            format!("{name}: Einkünfte"),
            format!("{name}: Einkünfte"),
            "rechenschritt",
            Some(a.einkuenfte),
            vec![],
        ));
        if let Some(p) = a.prozent.filter(|_| !null) {
            v.push(zeile(
                k("prozent"),
                Some(124),
                format!("{name}: share of the Messbetrag in percent"),
                format!("{name}: Anteil am Messbetrag in Prozent"),
                "berechnet",
                Some(p),
                linie(124, Some(n), p),
            ));
        }
        if let Some(w) = a.messbetrag_anteil {
            v.push(zeile(
                k("messbetrag"),
                Some(124),
                format!("{name}: share of the Messbetrag"),
                format!("{name}: Anteil am Messbetrag"),
                "berechnet",
                Some(w),
                linie(124, Some(n), w),
            ));
        }
    }
    v
}

/// One entry of the Sonderbereich of a Gesellschafter.
#[derive(Clone, Deserialize, Serialize, schemars::JsonSchema)]
#[schemars(rename = "SonderbereichEintrag")]
pub struct Eintrag {
    pub gesellschafter_id: Uuid,
    pub date: NaiveDate,
    /// sonderbetriebseinnahme or sonderbetriebsausgabe.
    pub kind: Art,
    /// Positive, in Euro.
    pub amount: Betrag,
    pub text: String,
    #[serde(default)]
    pub beleg_id: Option<Uuid>,
    #[serde(default)]
    pub cancelled: bool,
}

impl Eintrag {
    fn betrag(&self) -> Betrag {
        match self.kind {
            Art::Sonderbetriebseinnahme => self.amount,
            Art::Sonderbetriebsausgabe => -self.amount,
        }
    }
}

#[derive(Clone, Copy, Deserialize, Serialize, schemars::JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
#[schemars(rename = "SonderbereichArt")]
pub enum Art {
    Sonderbetriebseinnahme,
    Sonderbetriebsausgabe,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[schemars(rename = "SonderbereichRecordPayload")]
#[serde(deny_unknown_fields)]
pub struct RecordPayload {
    pub gesellschafter_id: Uuid,
    pub date: NaiveDate,
    pub kind: Art,
    pub amount: Betrag,
    pub text: String,
    /// The Beleg of the entry.
    #[serde(default)]
    pub beleg_id: Option<Uuid>,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "SonderbereichRecorded")]
pub struct Recorded {
    pub id: Uuid,
}

async fn anhaengen(ctx: &mut Ctx, id: Uuid, e: &Eintrag) -> Result<(), Error> {
    let actor = serde_json::to_value(&ctx.actor).map_err(|x| Error::new(Code::Internal, x.to_string()))?;
    sqlx::query(
        "insert into pflicht_angabe (mandant_id, id, schluessel, wert, actor, am) values ($1, $2, $3, $4, $5, $6)",
    )
    .bind(ctx.target.id())
    .bind(Uuid::new_v4())
    .bind(format!("sonderbereich:{id}"))
    .bind(serde_json::to_value(e).map_err(|x| Error::new(Code::Internal, x.to_string()))?)
    .bind(actor)
    .bind(ctx.now)
    .execute(ctx.db())
    .await?;
    Ok(())
}

pub struct SonderbereichRecord;

impl Command for SonderbereichRecord {
    const NAME: &'static str = "sonderbereich.record";
    const DESCRIPTION: &'static str = "Records a Sonderbetriebseinnahme or Sonderbetriebsausgabe of one Gesellschafter of a Personengesellschaft (his Sonderbereich, kept apart from the Journal of the company): day, kind, positive amount, text and optionally the Beleg. It enters the Feststellungserklärung of its year (Anlage FE-G Zeile 106, FE-S Zeile 76). A Sondervergütung booked as expense of the company is not entered here: classify that payment in the Feststellungserklärung instead.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = RecordPayload;
    type Output = Recorded;
    async fn handle(p: RecordPayload, ctx: &mut Ctx) -> Result<Recorded, Error> {
        if p.amount <= Betrag::ZERO || p.text.trim().is_empty() {
            return Err(Error::new(Code::Validation, "give a positive amount and a text")
                .de("Gib einen positiven Betrag und einen Text an."));
        }
        let da: bool = sqlx::query_scalar("select exists(select 1 from gesellschafter where id = $1)")
            .bind(p.gesellschafter_id)
            .fetch_one(ctx.db())
            .await?;
        if !da {
            return Err(Error::new(Code::NotFound, "no such Gesellschafter").de("Diesen Gesellschafter gibt es nicht."));
        }
        let id = Uuid::new_v4();
        let e = Eintrag {
            gesellschafter_id: p.gesellschafter_id,
            date: p.date,
            kind: p.kind,
            amount: p.amount.round_dp(2),
            text: p.text.trim().into(),
            beleg_id: p.beleg_id,
            cancelled: false,
        };
        anhaengen(ctx, id, &e).await?;
        Ok(Recorded { id })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[schemars(rename = "SonderbereichCancelPayload")]
#[serde(deny_unknown_fields)]
pub struct CancelPayload {
    pub id: Uuid,
}

pub struct SonderbereichCancel;

impl Command for SonderbereichCancel {
    const NAME: &'static str = "sonderbereich.cancel";
    const DESCRIPTION: &'static str = "Cancels an entry of the Sonderbereich (the entry stays in the history, marked as cancelled); record the corrected entry anew.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = CancelPayload;
    type Output = Recorded;
    async fn handle(p: CancelPayload, ctx: &mut Ctx) -> Result<Recorded, Error> {
        let Some((_, mut e)) = sonder_eintraege(ctx).await?.into_iter().find(|x| x.0 == p.id) else {
            return Err(Error::new(Code::NotFound, "no such entry").de("Diesen Eintrag gibt es nicht."));
        };
        if e.cancelled {
            return Err(
                Error::new(Code::Conflict, "the entry is cancelled already").de("Der Eintrag ist schon storniert.")
            );
        }
        e.cancelled = true;
        anhaengen(ctx, p.id, &e).await?;
        Ok(Recorded { id: p.id })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[schemars(rename = "SonderbereichListPayload")]
#[serde(deny_unknown_fields)]
pub struct ListPayload {
    pub year: i32,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "SonderbereichZeile")]
pub struct ListeZeile {
    pub id: Uuid,
    #[serde(flatten)]
    pub eintrag: Eintrag,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "SonderbereichListe")]
pub struct Liste {
    pub entries: Vec<ListeZeile>,
    /// Saldo per gesellschafter_id of the entries not cancelled.
    pub saldo: BTreeMap<Uuid, Betrag>,
}

pub struct SonderbereichList;

impl Command for SonderbereichList {
    const NAME: &'static str = "sonderbereich.list";
    const DESCRIPTION: &'static str = "The entries of the Sonderbereich of every Gesellschafter in a year (cancelled ones marked) and the saldo per Gesellschafter that enters the Feststellungserklärung.";
    const KIND: Kind = Kind::Query;
    type Payload = ListPayload;
    type Output = Liste;
    async fn handle(p: ListPayload, ctx: &mut Ctx) -> Result<Liste, Error> {
        let mut entries: Vec<ListeZeile> = sonder_eintraege(ctx)
            .await?
            .into_iter()
            .filter(|(_, e)| chrono::Datelike::year(&e.date) == p.year)
            .map(|(id, eintrag)| ListeZeile { id, eintrag })
            .collect();
        entries.sort_by_key(|e| (e.eintrag.date, e.id));
        let mut saldo = BTreeMap::new();
        for e in entries.iter().filter(|e| !e.eintrag.cancelled) {
            *saldo.entry(e.eintrag.gesellschafter_id).or_insert(Betrag::ZERO) += e.eintrag.betrag();
        }
        Ok(Liste { entries, saldo })
    }
}
