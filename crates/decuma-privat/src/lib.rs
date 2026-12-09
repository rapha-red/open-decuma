//! Privat 1 (issue #130, ADR 0037): the records of the Privatsphäre and the Einkommensteuererklärung
//! as Commands and queries. The async layer only reads and writes the records; every figure comes
//! from the pure engine `decuma-einkommensteuer`. Contract: `https://decuma.de/en/docs/developers/app-contract`, section
//! "Privat 1: Einkommensteuererklärung".

use std::collections::BTreeMap;

use chrono::{Datelike, NaiveDate};
use decuma_commands::{Code, Ctx, Entry, Error, Sprache, entry};
use decuma_core::Uuid;
use decuma_einkommensteuer::veranlagung::{self as v, AufwandArt, Ergebnis, Haushalt, Traeger};
use decuma_einkommensteuer::{Offen, Parameter, formular};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub mod abruf;
pub mod befehle;
pub mod bescheid;
pub mod cards;
pub mod home_office;
pub mod meldung;

pub fn commands() -> Vec<Entry> {
    vec![
        entry::<befehle::ErklaerungAnlegen>(),
        entry::<home_office::HomeOfficeSetDays>(),
        entry::<home_office::HomeOfficeGetDays>(),
        entry::<befehle::ErklaerungEinstellen>(),
        entry::<befehle::Abschnitt>(),
        entry::<befehle::StammSetzen>(),
        entry::<befehle::StammEntfernen>(),
        entry::<befehle::AngabeSetzen>(),
        entry::<befehle::AngabeEntfernen>(),
        entry::<befehle::HinweisErfassen>(),
        entry::<befehle::HinweisAusBeleg>(),
        entry::<befehle::HinweisUebernehmen>(),
        entry::<befehle::HinweisBeiseite>(),
        entry::<befehle::ErklaerungLesen>(),
        entry::<befehle::Wirkung>(),
        entry::<befehle::Fragen>(),
        entry::<cards::Karten>(),
        entry::<meldung::FormularEst>(),
        entry::<meldung::MeldungLesen>(),
        entry::<meldung::Eingabeblatt>(),
        entry::<meldung::Freigeben>(),
        entry::<meldung::Uebermitteln>(),
        entry::<meldung::Vermerken>(),
        entry::<meldung::FreizeichnungLesen>(),
        entry::<bescheid::Erfassen>(),
        entry::<bescheid::Vergleich>(),
        entry::<bescheid::Bestaetigen>(),
        entry::<bescheid::Einspruch>(),
        entry::<bescheid::Zeilen>(),
        entry::<abruf::Fetch>(),
        entry::<abruf::List>(),
        entry::<abruf::Adopt>(),
    ]
}

/// The years an Erklärung is offered for: forms documented and rule data loaded.
pub const JAHRE: &[i32] = &[2025];

pub(crate) use decuma_commands::internal;

pub(crate) use decuma_commands::validation;

/// "Schätzung ohne Anlage KAP": the forms of the topics the estimate leaves out, or none.
pub(crate) fn ohne(e: &Ergebnis, sp: Sprache) -> Option<String> {
    let forms: Vec<&str> = e.not_computed.iter().map(|n| n.form).collect();
    (!forms.is_empty()).then(|| {
        let f = forms.join(", ");
        tx(sp, format!("Estimate without {f}"), format!("Schätzung ohne {f}"))
    })
}

pub(crate) fn tx(sp: Sprache, en: impl Into<String>, de: impl Into<String>) -> String {
    match sp {
        Sprache::De => de.into(),
        Sprache::En => en.into(),
    }
}

pub(crate) fn offen_text(o: &Offen, sp: Sprache) -> String {
    tx(sp, o.text_en, o.text)
}

/// Only a natürliche Person keeps records of the Privatsphäre.
pub(crate) async fn natuerlich(ctx: &mut Ctx) -> Result<(), Error> {
    let art: String = sqlx::query_scalar("select mandantenart from mandant where mandant_id = $1")
        .bind(ctx.target.id())
        .fetch_one(ctx.db())
        .await?;
    if art != "natuerliche_person" {
        return Err(Error::new(
            Code::NotAllowed,
            "an Einkommensteuererklärung exists only for a natürliche Person",
        )
        .de("Eine Einkommensteuererklärung gibt es nur für eine natürliche Person.")
        .next("Use a Mandant of the kind natürliche Person for the household.")
        .next_de("Lege den Haushalt als natürliche Person an"));
    }
    Ok(())
}

pub(crate) fn jahr_angeboten(jahr: i32) -> Result<(), Error> {
    if !JAHRE.contains(&jahr) {
        return Err(validation(
            format!("there is no Einkommensteuererklärung for {jahr} yet; offered: 2025"),
            format!("Für {jahr} gibt es die Erklärung noch nicht; angeboten wird 2025."),
        ));
    }
    Ok(())
}

pub(crate) async fn erklaerung_da(ctx: &mut Ctx, jahr: i32) -> Result<(), Error> {
    let da: bool = sqlx::query_scalar("select exists(select 1 from est_erklaerung where jahr = $1)")
        .bind(jahr)
        .fetch_one(ctx.db())
        .await?;
    if !da {
        return Err(validation(
            format!("there is no Erklärung for {jahr}"),
            format!("Für {jahr} ist keine Erklärung angelegt."),
        )
        .next("Create it first (tax_return.create).")
        .next_de("Erst die Erklärung anlegen"));
    }
    Ok(())
}

/// The rule data of the Veranlagungsjahr.
pub(crate) async fn parameter(ctx: &mut Ctx, jahr: i32) -> Result<Parameter, Error> {
    let tag = NaiveDate::from_ymd_opt(jahr, 12, 31).ok_or_else(|| internal("year"))?;
    let r = decuma_regelwerk::gueltig_lesen(ctx, "einkommensteuer", "veranlagung", tag)
        .await?
        .ok_or_else(|| internal(format!("no rule data einkommensteuer for {jahr}")))?;
    Ok(Parameter::aus_inhalt(jahr, &r.inhalt))
}

// --- Typed records ------------------------------------------------------------------------------

#[derive(Clone, Debug, Default, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PersonStamm {
    #[serde(default)]
    pub geburtsdatum: Option<NaiveDate>,
    /// männlich, weiblich, divers: decides Person A on the form together with the names.
    #[serde(default)]
    pub geschlecht: Option<String>,
    #[serde(default)]
    pub identifikationsnummer: Option<String>,
    /// Two letters of the Land of residence (BY, BW, NW, ...).
    #[serde(default)]
    pub land: Option<String>,
    #[serde(default)]
    pub kirchensteuerpflichtig: bool,
    #[serde(default)]
    pub haushaltsgemeinschaft: bool,
    /// ELSTER key (02, 03, ...) when kirchensteuerpflichtig.
    #[serde(default)]
    pub religion: Option<String>,
    /// Account for a refund; the same IBAN on both spouses is their joint account.
    #[serde(default)]
    pub iban: Option<String>,
    /// BIC of a foreign account, needed for an IBAN of AL, CH, MC, MD, ME, MK, RS and SM.
    #[serde(default)]
    pub bic: Option<String>,
}

/// Religionsschlüssel ab VZ 2014 of ELSTER (Jahresdokumentation E10, E0100402), 11 not
/// kirchensteuerpflichtig.
const RELIGIONEN: &[&str] = &[
    "02", "03", "04", "05", "07", "10", "11", "12", "13", "14", "15", "16", "17", "18", "19", "20", "21", "24", "25",
    "26", "27", "28", "29",
];

#[derive(Clone, Debug, Default, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct KindStamm {
    pub name: String,
    #[serde(default)]
    pub geburtsdatum: Option<NaiveDate>,
    #[serde(default)]
    pub identifikationsnummer: Option<String>,
    #[serde(default = "zwoelf")]
    pub monate: i64,
    #[serde(default = "wahr")]
    pub zu_beiden: bool,
    #[serde(default = "wahr")]
    pub im_haushalt: bool,
    #[serde(default)]
    pub uebertragung: bool,
    /// The Familienkasse that sets the Kindergeld (Anlage Kind, line 7).
    #[serde(default)]
    pub family_benefits_office: Option<String>,
    /// Kindschaftsverhältnis to the parent(s) of the household (Anlage Kind, line 10).
    #[serde(default)]
    pub relation: Option<ChildRelation>,
    /// The other parent outside the household, "Name, Vorname" (Anlage Kind, line 11), for a child
    /// of one parent only.
    #[serde(default)]
    pub other_parent: Option<String>,
    /// Instead of the other parent's name: the relation to the other parent ended by death on this
    /// day (Anlage Kind, line 14).
    #[serde(default)]
    pub other_parent_died_on: Option<NaiveDate>,
    /// Instead of the other parent's name: the other parent's whereabouts are unknown or the father
    /// cannot be determined (Anlage Kind, line 15).
    #[serde(default)]
    pub other_parent_unknown: bool,
    /// Lived abroad during the year (the Anlage Kind then needs the state and period).
    #[serde(default)]
    pub lives_abroad: bool,
}

/// Kindschaftsverhältnis (Anlage Kind 2025, line 10).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ChildRelation {
    /// Leibliches Kind or Adoptivkind.
    Biological,
    /// Pflegekind.
    Foster,
    /// Enkelkind or Stiefkind.
    GrandOrStepchild,
}

fn zwoelf() -> i64 {
    12
}
fn wahr() -> bool {
    true
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MietobjektStamm {
    pub bezeichnung: String,
    #[serde(default)]
    pub lage: Option<String>,
    pub fertigstellung: i32,
    #[serde(default)]
    pub kaufvertrag_am: Option<NaiveDate>,
    pub uebergang: NaiveDate,
    #[serde(default)]
    pub vermietung_ende: Option<NaiveDate>,
    /// Acquisition cost with Nebenkosten, the whole price.
    #[serde(default)]
    pub anschaffungskosten: Option<Decimal>,
    pub gebaeudeanteil: Decimal,
    /// kaufvertrag or arbeitshilfe.
    #[serde(default)]
    pub gebaeudeanteil_herkunft: Option<String>,
    pub anteil_a_prozent: Decimal,
    #[serde(default)]
    pub wohnflaeche: Option<Decimal>,
    /// Letting subject to Umsatzsteuer with Vorsteuerabzug.
    #[serde(default)]
    pub vorsteuerabzug: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum RentenArt {
    Basis,
    Privat,
}

#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RenteStamm {
    pub art: RentenArt,
    #[serde(default)]
    pub traeger: Option<String>,
    pub beginn: NaiveDate,
    #[serde(default)]
    pub steuerfreier_teil: Option<Decimal>,
    #[serde(default)]
    pub jahresbetrag_folgejahr: Option<Decimal>,
    #[serde(default)]
    pub folgerente: bool,
    #[serde(default)]
    pub anders_geaendert: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BetriebStamm {
    pub einkunftsart: v::Einkunftsart,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Arbeit {
    #[serde(default)]
    pub entfernung_km: i64,
    #[serde(default)]
    pub arbeitstage: i64,
    #[serde(default = "wahr")]
    pub kraftwagen: bool,
    #[serde(default)]
    pub ticketkosten: Decimal,
    #[serde(default)]
    pub tage_zu_hause: i64,
    #[serde(default)]
    pub arbeitsmittel: Decimal,
    #[serde(default)]
    pub fortbildung: Decimal,
    #[serde(default)]
    pub kontofuehrung: Decimal,
    #[serde(default)]
    pub weitere_werbungskosten: Decimal,
    /// Gewerkschaftsbeiträge (§ 9 Abs. 1 Satz 3 Nr. 3 EStG).
    #[serde(default)]
    pub union_dues: Decimal,
    /// Answer: wages from more than one employer at the same time (asked without dates).
    #[serde(default)]
    pub zeitgleich_mehrere_arbeitgeber: Option<bool>,
    /// PLZ, Ort, Straße of the erste Tätigkeitsstätte (or of the meeting point).
    #[serde(default)]
    pub workplace: Option<String>,
    /// The commute goes to a Sammelpunkt or weiträumiges Tätigkeitsgebiet, not to an erste
    /// Tätigkeitsstätte (§ 9 Abs. 1 Satz 3 Nr. 4a Satz 3 EStG).
    #[serde(default)]
    pub meeting_point: bool,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct VorsorgeAngabe {
    #[serde(default)]
    pub basisrente: Decimal,
    /// Health insurance paid besides the Lohnsteuerbescheinigung (pensioner, self-employed).
    #[serde(default)]
    pub kv: Decimal,
    #[serde(default)]
    pub krankengeldanspruch: bool,
    #[serde(default)]
    pub pv: Decimal,
    #[serde(default)]
    pub zuschuss: Option<bool>,
    #[serde(default)]
    pub ohne_eigene_beitraege: bool,
    /// Kirchensteuer paid in the year besides the Lohnsteuerbescheinigung: Voraus- and
    /// Nachzahlungen, the Kirchensteuer on Kapitalerträge taxed at the normal rate, Kirchgeld; not
    /// the Kirchensteuer levied with the Abgeltungsteuer (Anleitung zur Anlage Sonderausgaben 2025,
    /// line 4).
    #[serde(default)]
    pub kirchensteuer_gezahlt: Decimal,
    #[serde(default)]
    pub kirchensteuer_erstattet: Decimal,
}

#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AufwandAngabe {
    pub art: AufwandArt,
    pub betrag: Decimal,
    #[serde(default = "gemeinsam")]
    pub getragen: Traeger,
    /// Invoice and payment to the provider's account.
    #[serde(default = "wahr")]
    pub ueberweisung: bool,
    /// The Kind (master record id) a Kinderbetreuung is for.
    #[serde(default)]
    pub kind: Option<Uuid>,
    /// Spende: who received it.
    #[serde(default)]
    pub recipient: Option<v::DonationRecipient>,
    /// Weitere sonstige Vorsorgeaufwendungen: the kind of insurance.
    #[serde(default)]
    pub insurance: Option<v::InsuranceKind>,
    /// Kinderbetreuung: Art der Dienstleistung, Name und Anschrift des Dienstleisters.
    #[serde(default)]
    pub provider: Option<String>,
    /// Kinderbetreuung: first and last day of the care in the year.
    #[serde(default)]
    pub from: Option<NaiveDate>,
    #[serde(default)]
    pub to: Option<NaiveDate>,
}

/// An amount on a line of a topic Decuma does not compute yet (`veranlagung::NOT_COMPUTED`); the
/// Person is the `bezug`.
#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct OwnEntryAngabe {
    /// kap, n, est1a or rav.
    pub form: String,
    /// The line as printed, one of the topic's `entry_lines`: `"19"`, `"26a"`; a JSON number is
    /// taken as well (`19`).
    #[serde(deserialize_with = "zeile_text")]
    #[schemars(with = "ZeileEingabe")]
    pub line: String,
    pub amount: Decimal,
}

/// The Anlage KAP settings of a Person (`bezug`): Anträge of lines 4 and 5, the Sparer-Pauschbetrag
/// used on income not declared (line 17), the loss carry-forwards of the last Bescheid.
#[derive(Clone, Debug, Default, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct KapitalvermoegenAngabe {
    #[serde(default)]
    pub guenstigerpruefung: bool,
    /// None: Decuma sets the Antrag where it lowers the tax.
    #[serde(default)]
    pub ueberpruefung: Option<bool>,
    #[serde(default)]
    pub sparer_pauschbetrag_nicht_erklaert: Decimal,
    #[serde(default)]
    pub verlustvortrag_aktien: Decimal,
    #[serde(default)]
    pub verlustvortrag_sonstige: Decimal,
}

/// A line as text or as a number.
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(untagged)]
enum ZeileEingabe {
    Number(u32),
    Text(String),
}

fn zeile_text<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    Ok(match ZeileEingabe::deserialize(d)? {
        ZeileEingabe::Number(n) => n.to_string(),
        ZeileEingabe::Text(t) => t,
    })
}

fn gemeinsam() -> Traeger {
    Traeger::Gemeinsam
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MietobjektJahr {
    #[serde(default)]
    pub miete: Decimal,
    #[serde(default)]
    pub umlagen: Decimal,
    #[serde(default)]
    pub nachzahlung: Decimal,
    #[serde(default)]
    pub zinsen: Decimal,
    #[serde(default)]
    pub erhaltung: Vec<v::Erhaltung>,
    #[serde(default)]
    pub umgelegte_kosten: Decimal,
    #[serde(default)]
    pub nicht_umgelegte_kosten: Decimal,
    #[serde(default)]
    pub sonstige_kosten: Decimal,
    #[serde(default)]
    pub fahrten: Option<v::Fahrten>,
    #[serde(default)]
    pub vergleichsmiete: Option<v::Vergleichsmiete>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RenteJahr {
    pub jahresbetrag: Decimal,
    #[serde(default)]
    pub anpassungsbetrag: Option<Decimal>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Gewinn {
    pub gewinn: Decimal,
    #[serde(default)]
    pub hebesatz: Option<Decimal>,
    /// Without the Bescheide: whether Hinzurechnungen or Kürzungen apply (asked).
    #[serde(default)]
    pub hinzurechnungen: Option<bool>,
    /// With Hinzurechnungen or Kürzungen: the Gewerbeertrag of the Gewerbesteuererklärung.
    #[serde(default)]
    pub gewerbeertrag: Option<Decimal>,
    #[serde(default)]
    pub messbetrag_bescheid: Option<Decimal>,
    #[serde(default)]
    pub gewerbesteuer_bescheid: Option<Decimal>,
}

fn parse<T: serde::de::DeserializeOwned>(art: &str, w: &Value) -> Result<T, Error> {
    serde_json::from_value(w.clone()).map_err(|e| {
        validation(
            format!("werte of {art}: {e}"),
            format!("Die Werte der Angabe {art} passen nicht: {e}"),
        )
    })
}

fn feld(name: &str, en: &str, de: &str) -> Error {
    validation(format!("{name}: {en}"), format!("{name}: {de}"))
}

/// Checks a master record of `art` (the schema and what the rule cannot hold).
pub(crate) fn stamm_pruefen(art: &str, w: &Value) -> Result<(), Error> {
    match art {
        "person" => {
            let p: PersonStamm = parse(art, w)?;
            if let Some(r) = p.religion.as_deref()
                && !RELIGIONEN.contains(&r)
            {
                return Err(feld(
                    "religion",
                    "the key of ELSTER, two digits (02 evangelisch, 03 römisch-katholisch, 11 keine, ...)",
                    "der Schlüssel von ELSTER, zwei Ziffern (02 evangelisch, 03 römisch-katholisch, 11 keine, ...)",
                ));
            }
            if let Some(i) = p.iban.as_deref() {
                decuma_buchhaltung::bank::iban_gueltig(i, "iban")?;
            }
            Ok(())
        }
        "ehe" => parse::<v::Ehe>(art, w).map(|_| ()),
        "kind" => {
            let k: KindStamm = parse(art, w)?;
            if !(0..=12).contains(&k.monate) {
                return Err(feld("monate", "between 0 and 12", "zwischen 0 und 12"));
            }
            Ok(())
        }
        "mietobjekt" => {
            let m: MietobjektStamm = parse(art, w)?;
            if m.bezeichnung.trim().is_empty() {
                return Err(feld(
                    "bezeichnung",
                    "name the property",
                    "Gib dem Mietobjekt einen Namen.",
                ));
            }
            if m.vermietung_ende.is_some_and(|e| e < m.uebergang) {
                return Err(feld(
                    "vermietung_ende",
                    "the letting cannot end before the transfer",
                    "Die Vermietung kann nicht vor dem Übergang enden.",
                ));
            }
            if m.anteil_a_prozent < Decimal::ZERO || m.anteil_a_prozent > Decimal::ONE_HUNDRED {
                return Err(feld("anteil_a_prozent", "between 0 and 100", "zwischen 0 und 100"));
            }
            if m.anschaffungskosten.is_some_and(|a| m.gebaeudeanteil > a) || m.gebaeudeanteil < Decimal::ZERO {
                return Err(feld(
                    "gebaeudeanteil",
                    "the share of the building cannot exceed the whole acquisition cost",
                    "Der Gebäudeanteil kann nicht größer sein als die gesamten Anschaffungskosten.",
                ));
            }
            Ok(())
        }
        "rente" => parse::<RenteStamm>(art, w).map(|_| ()),
        "betrieb" => parse::<BetriebStamm>(art, w).map(|_| ()),
        _ => Err(validation(
            format!("unknown kind {art}"),
            format!("Unbekannte Art {art}"),
        )),
    }
}

/// Checks an Angabe of `art` for `jahr`.
pub(crate) fn angabe_pruefen(art: &str, jahr: i32, w: &Value) -> Result<(), Error> {
    let tage_im_jahr = if NaiveDate::from_ymd_opt(jahr, 2, 29).is_some() {
        366
    } else {
        365
    };
    match art {
        "lohnsteuerbescheinigung" => parse::<v::Lohnsteuerbescheinigung>(art, w).map(|_| ()),
        "arbeit" => {
            let a: Arbeit = parse(art, w)?;
            if a.arbeitstage < 0 || a.tage_zu_hause < 0 || a.entfernung_km < 0 {
                return Err(feld(
                    "arbeitstage",
                    "no negative days or kilometres",
                    "keine negativen Tage oder Kilometer",
                ));
            }
            if a.arbeitstage + a.tage_zu_hause > tage_im_jahr {
                return Err(feld(
                    "tage_zu_hause",
                    &format!("Arbeitstage and Homeoffice days together exceed the {tage_im_jahr} days of the year"),
                    &format!(
                        "Arbeitstage und Homeoffice-Tage zusammen sind mehr als die {tage_im_jahr} Tage des Jahres."
                    ),
                ));
            }
            Ok(())
        }
        "vorsorge" => parse::<VorsorgeAngabe>(art, w).map(|_| ()),
        "situation" => parse::<decuma_einkommensteuer::interview::Situation>(art, w).map(|_| ()),
        "aufwand" => {
            let a: AufwandAngabe = parse(art, w)?;
            if a.betrag < Decimal::ZERO {
                return Err(feld("betrag", "no negative amount", "kein negativer Betrag"));
            }
            let kbk = a.art == AufwandArt::Kinderbetreuung;
            if a.recipient.is_some() && a.art != AufwandArt::Spende
                || a.insurance.is_some() && a.art != AufwandArt::SonstigeVorsorge
                || !kbk && (a.provider.is_some() || a.from.is_some() || a.to.is_some())
            {
                return Err(feld(
                    "art",
                    "recipient belongs to a spende, insurance to sonstige_vorsorge, provider, from and to to kinderbetreuung",
                    "recipient gehört zu einer Spende, insurance zu sonstige_vorsorge, provider, from und to zur Kinderbetreuung",
                ));
            }
            let im_jahr = |d: Option<NaiveDate>| d.is_none_or(|d| d.year() == jahr);
            if !im_jahr(a.from) || !im_jahr(a.to) || a.from.zip(a.to).is_some_and(|(f, t)| f > t) {
                return Err(feld(
                    "from",
                    &format!("from and to are days of {jahr}, from not after to"),
                    &format!("from und to sind Tage aus {jahr}, from nicht nach to"),
                ));
            }
            Ok(())
        }
        "mietobjekt_jahr" => {
            let m: MietobjektJahr = parse(art, w)?;
            // The Nachzahlung may be negative: an Erstattung to the tenant (Anleitung 2025, Zeile 21).
            for (name, b) in [
                ("miete", m.miete),
                ("umlagen", m.umlagen),
                ("zinsen", m.zinsen),
                ("umgelegte_kosten", m.umgelegte_kosten),
                ("nicht_umgelegte_kosten", m.nicht_umgelegte_kosten),
                ("sonstige_kosten", m.sonstige_kosten),
            ] {
                if b < Decimal::ZERO {
                    return Err(feld(name, "no negative amount", "kein negativer Betrag"));
                }
            }
            if m.fahrten.as_ref().is_some_and(|f| f.anzahl < 0 || f.einfache_km < 0) {
                return Err(feld(
                    "fahrten",
                    "no negative trips or kilometres",
                    "keine negativen Fahrten oder Kilometer",
                ));
            }
            if m.erhaltung.iter().any(|e| e.massnahme.netto < Decimal::ZERO) {
                return Err(feld("erhaltung", "no negative amount", "kein negativer Betrag"));
            }
            if m.erhaltung.iter().any(|e| e.bezahlt > jahr) {
                return Err(feld(
                    "erhaltung",
                    &format!("paid after {jahr}: it belongs to the Erklärung of the year of payment"),
                    &format!("nach {jahr} bezahlt: das gehört in die Erklärung des Jahres der Zahlung"),
                ));
            }
            if m.erhaltung
                .iter()
                .any(|e| e.verteilung_jahre.is_some_and(|n| !(2..=5).contains(&n)))
            {
                return Err(feld(
                    "verteilung_jahre",
                    "between 2 and 5 years (§ 82b EStDV)",
                    "zwei bis fünf Jahre (§ 82b EStDV)",
                ));
            }
            Ok(())
        }
        "own_entry" => {
            let o: OwnEntryAngabe = parse(art, w)?;
            let Some((_, l)) = v::entry_line(&o.form, &o.line) else {
                return Err(feld(
                    "line",
                    &format!(
                        "{} line {} takes no own entry; the lines are listed under result.not_computed",
                        o.form, o.line
                    ),
                    &format!(
                        "{} Zeile {} nimmt keine eigene Eintragung; die Zeilen stehen unter result.not_computed",
                        o.form, o.line
                    ),
                ));
            };
            if o.amount < Decimal::ZERO && !l.negative {
                return Err(feld("amount", "no negative amount", "kein negativer Betrag"));
            }
            Ok(())
        }
        "steuerbescheinigung" => {
            let b: decuma_einkommensteuer::kapital::Steuerbescheinigung = parse(art, w)?;
            for (name, x) in [
                ("kapitalertraege", b.kapitalertraege),
                ("aktiengewinne", b.aktiengewinne),
                ("verlust_ohne_aktien", b.verlust_ohne_aktien),
                ("verlust_aktien", b.verlust_aktien),
                ("verlust_termingeschaefte", b.verlust_termingeschaefte),
                ("verlust_ausfall", b.verlust_ausfall),
                ("sparer_pauschbetrag", b.sparer_pauschbetrag),
                ("kapitalertragsteuer", b.kapitalertragsteuer),
                ("solidaritaetszuschlag", b.solidaritaetszuschlag),
                ("kirchensteuer", b.kirchensteuer),
                ("quellensteuer_nicht_angerechnet", b.quellensteuer_nicht_angerechnet),
            ] {
                if x < Decimal::ZERO {
                    return Err(feld(name, "no negative amount", "kein negativer Betrag"));
                }
            }
            if b.aktiengewinne > b.kapitalertraege {
                return Err(feld(
                    "aktiengewinne",
                    "the gains on shares are part of the Kapitalerträge and cannot exceed them",
                    "Die Gewinne aus Aktienveräußerungen sind in den Kapitalerträgen enthalten und können nicht höher sein.",
                ));
            }
            Ok(())
        }
        "foreign_capital_income" => {
            use decuma_einkommensteuer::kapital::{ForeignItem, ForeignKind};
            let f: ForeignItem = parse(art, w)?;
            let verkauf = matches!(f.kind, ForeignKind::ShareSale | ForeignKind::OtherSale);
            if !verkauf
                && (f.acquisition.is_some() || f.amount.amount < Decimal::ZERO || f.teilverkauf_aus_mehreren_kaufposten)
            {
                return Err(feld(
                    "kind",
                    "acquisition, a negative amount and teilverkauf_aus_mehreren_kaufposten belong to a sale (share_sale, other_sale)",
                    "acquisition, ein negativer Betrag und teilverkauf_aus_mehreren_kaufposten gehören zu einem Verkauf (share_sale, other_sale)",
                ));
            }
            let kurse = [Some(&f.amount), f.acquisition.as_ref()];
            if kurse
                .into_iter()
                .flatten()
                .any(|c| c.rate.is_some_and(|r| r <= Decimal::ZERO))
            {
                return Err(feld(
                    "rate",
                    "a rate above 0 (units of the currency per euro)",
                    "ein Kurs über 0 (Einheiten der Währung je Euro)",
                ));
            }
            if f.quellensteuer.is_some_and(|q| q < Decimal::ZERO)
                || f.ermaessigungsanspruch
                    .is_some_and(|e| e < Decimal::ZERO || Some(e) > f.quellensteuer)
            {
                return Err(feld(
                    "ermaessigungsanspruch",
                    "no negative amount; the refundable part is at most the tax paid",
                    "kein negativer Betrag; der erstattbare Teil ist höchstens die gezahlte Steuer",
                ));
            }
            Ok(())
        }
        "kapitalvermoegen" => {
            let k: KapitalvermoegenAngabe = parse(art, w)?;
            if [
                k.sparer_pauschbetrag_nicht_erklaert,
                k.verlustvortrag_aktien,
                k.verlustvortrag_sonstige,
            ]
            .iter()
            .any(|x| *x < Decimal::ZERO)
            {
                return Err(feld(
                    "sparer_pauschbetrag_nicht_erklaert",
                    "no negative amount",
                    "kein negativer Betrag",
                ));
            }
            Ok(())
        }
        "rente_jahr" => {
            let r: RenteJahr = parse(art, w)?;
            if r.jahresbetrag < Decimal::ZERO {
                return Err(feld("jahresbetrag", "no negative amount", "kein negativer Betrag"));
            }
            if r.anpassungsbetrag
                .is_some_and(|a| a < Decimal::ZERO || a > r.jahresbetrag)
            {
                return Err(feld(
                    "anpassungsbetrag",
                    "part of the annual amount, between 0 and the annual amount",
                    "Teil des Jahresbetrags, also zwischen 0 und dem Jahresbetrag",
                ));
            }
            Ok(())
        }
        "gewinn" => {
            let g: Gewinn = parse(art, w)?;
            for (name, b) in [
                ("messbetrag_bescheid", g.messbetrag_bescheid),
                ("gewerbesteuer_bescheid", g.gewerbesteuer_bescheid),
            ] {
                if b.is_some_and(|b| b < Decimal::ZERO) {
                    return Err(feld(name, "no negative amount", "kein negativer Betrag"));
                }
            }
            Ok(())
        }
        _ => Err(validation(
            format!("unknown kind {art}"),
            format!("Unbekannte Art {art}"),
        )),
    }
}

// --- Loading the household -------------------------------------------------------------------

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
#[schemars(rename = "EstPersonInfo")]
pub struct PersonInfo {
    pub id: Uuid,
    pub name: String,
    pub stamm: PersonStamm,
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
#[schemars(rename = "EstSatz")]
pub struct Satz {
    pub id: Uuid,
    #[serde(rename = "kind")]
    pub art: String,
    pub bezug: Option<Uuid>,
    pub werte: Value,
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct AngabeInfo {
    pub id: Uuid,
    #[serde(rename = "kind")]
    pub art: String,
    pub bezug: Option<Uuid>,
    pub werte: Value,
    #[serde(rename = "origin")]
    pub herkunft: String,
    pub beleg_ids: Vec<Uuid>,
}

/// Everything of one Erklärung: the household for the engine and the records behind it.
pub struct Geladen {
    pub jahr: i32,
    pub haushalt: Haushalt,
    pub personen: Vec<PersonInfo>,
    pub stamm: Vec<Satz>,
    pub angaben: Vec<AngabeInfo>,
    pub betriebe: Vec<(Uuid, Uuid, String)>,
    pub erledigt: Vec<String>,
    pub beiseite: Vec<String>,
    pub veranlagungsart: Option<v::Veranlagungsart>,
    pub haelftig: bool,
    pub steuernummer: Option<String>,
    /// Two Persons and neither the rule of the form (a Geschlechtseintrag missing) nor the
    /// household decides Person A.
    pub person_a_open: bool,
}

pub(crate) async fn laden(ctx: &mut Ctx, jahr: i32) -> Result<Geladen, Error> {
    laden_mit(ctx, jahr, None).await
}

/// The Erklärung with one more Angabe that is not stored (the proposal of a Hinweis): read-only,
/// so a query computes the effect too.
pub(crate) async fn laden_mit(ctx: &mut Ctx, jahr: i32, dazu: Option<AngabeInfo>) -> Result<Geladen, Error> {
    type ErklRow = (
        Option<String>,
        bool,
        Vec<String>,
        Vec<String>,
        Vec<String>,
        Option<Uuid>,
        Option<Decimal>,
    );
    let e: Option<ErklRow> = sqlx::query_as(
        "select veranlagungsart, haelftig, ausserhalb, erledigt, beiseite, person_a, aufteilung_35a_a from est_erklaerung where jahr = $1",
    )
    .bind(jahr)
    .fetch_optional(ctx.db())
    .await?;
    let Some((art, haelftig, ausserhalb, erledigt, beiseite, person_a, aufteilung_35a_a)) = e else {
        erklaerung_da(ctx, jahr).await?;
        unreachable!()
    };
    let mut personen_db: Vec<(Uuid, String, String)> =
        sqlx::query_as("select id, vorname, nachname from person order by angelegt_am, id")
            .fetch_all(ctx.db())
            .await?;
    let stamm: Vec<Satz> = sqlx::query_as::<_, (Uuid, String, Option<Uuid>, Value)>(
        "select id, art, bezug, werte from est_stamm order by geaendert_am, id",
    )
    .fetch_all(ctx.db())
    .await?
    .into_iter()
    .map(|(id, art, bezug, werte)| Satz { id, art, bezug, werte })
    .collect();
    let mut angaben: Vec<AngabeInfo> = sqlx::query_as::<_, (Uuid, String, Option<Uuid>, Value, String, Vec<Uuid>)>(
        "select id, art, bezug, werte, herkunft, beleg_ids from est_angabe where jahr = $1 order by geaendert_am, id",
    )
    .bind(jahr)
    .fetch_all(ctx.db())
    .await?
    .into_iter()
    .map(|(id, art, bezug, werte, herkunft, beleg_ids)| AngabeInfo {
        id,
        art,
        bezug,
        werte,
        herkunft,
        beleg_ids,
    })
    .collect();
    angaben.extend(dazu);
    let betriebe: Vec<(Uuid, Option<Uuid>, String)> =
        sqlx::query_as("select id, person_id, bezeichnung from betrieb order by haupt desc, angelegt_am, id")
            .fetch_all(ctx.db())
            .await?;
    let steuernummer: Option<String> = sqlx::query_scalar("select steuernummer from mandant where mandant_id = $1")
        .bind(ctx.target.id())
        .fetch_one(ctx.db())
        .await?;

    let stamm_von = |art: &str, bezug: Uuid| stamm.iter().find(|s| s.art == art && s.bezug == Some(bezug));
    // Person A by the rule of the form, or as the household corrected it; while neither decides,
    // the order of entry and a question (`person_a_open`).
    let mut person_a_open = false;
    if personen_db.len() == 2 {
        let a = match person_a.and_then(|id| personen_db.iter().position(|p| p.0 == id)) {
            Some(i) => Some(i),
            None => {
                let st: Vec<PersonStamm> = personen_db
                    .iter()
                    .map(|p| {
                        stamm_von("person", p.0)
                            .and_then(|s| serde_json::from_value(s.werte.clone()).ok())
                            .unwrap_or_default()
                    })
                    .collect();
                let daten: Vec<_> = personen_db
                    .iter()
                    .zip(&st)
                    .map(|(p, s)| (p.1.as_str(), p.2.as_str(), s.geschlecht.as_deref(), s.geburtsdatum))
                    .collect();
                v::person_a(&daten)
            }
        };
        person_a_open = a.is_none();
        if a == Some(1) {
            personen_db.swap(0, 1);
        }
    }
    let angaben_von =
        |art: &'static str, bezug: Option<Uuid>| angaben.iter().filter(move |a| a.art == art && a.bezug == bezug);

    let mut personen = vec![];
    let mut hp = vec![];
    let mut own_entries = vec![];
    for (id, vorname, nachname) in &personen_db {
        let ps: PersonStamm = stamm_von("person", *id)
            .and_then(|s| serde_json::from_value(s.werte.clone()).ok())
            .unwrap_or_default();
        let mut p = v::Person {
            geburtsdatum: ps.geburtsdatum,
            land: ps.land.clone(),
            kirchensteuerpflichtig: ps.kirchensteuerpflichtig,
            haushaltsgemeinschaft: ps.haushaltsgemeinschaft,
            ..Default::default()
        };
        for a in angaben_von("lohnsteuerbescheinigung", Some(*id)) {
            p.lohn.push(parse(&a.art, &a.werte)?);
        }
        for a in angaben_von("arbeit", Some(*id)) {
            let w: Arbeit = parse(&a.art, &a.werte)?;
            if w.arbeitstage > 0 {
                p.wege = Some(v::Wege {
                    entfernung_km: w.entfernung_km,
                    arbeitstage: w.arbeitstage,
                    kraftwagen: w.kraftwagen,
                    ticketkosten: w.ticketkosten,
                });
            }
            p.tage_zu_hause += w.tage_zu_hause;
            p.arbeitsmittel += w.arbeitsmittel;
            p.fortbildung += w.fortbildung;
            p.kontofuehrung += w.kontofuehrung;
            p.weitere_werbungskosten += w.weitere_werbungskosten;
            p.union_dues += w.union_dues;
            p.zeitgleich_mehrere_arbeitgeber = p.zeitgleich_mehrere_arbeitgeber.or(w.zeitgleich_mehrere_arbeitgeber);
        }
        // The one input of both sides replaces the Homeoffice days of the employment (est-az-014);
        // while a question is open the Anlage N gets none.
        if let Some(x) = home_office::stored(ctx, *id, jahr).await? {
            let r = decuma_einkommensteuer::betriebsausgaben::days_split(&parameter(ctx, jahr).await?, &x)
                .map_err(internal)?;
            p.tage_zu_hause = if r.anlage_n.is_some() { r.days_anlage_n } else { 0 };
            let i = personen.len();
            p.offen.extend(r.questions.into_iter().map(|o| o.fuer(i)));
        }
        for a in angaben_von("vorsorge", Some(*id)) {
            let w: VorsorgeAngabe = parse(&a.art, &a.werte)?;
            p.vorsorge = v::Vorsorge {
                basisrente: w.basisrente,
                kv: w.kv,
                krankengeldanspruch: w.krankengeldanspruch,
                pv: w.pv,
                zuschuss: w.zuschuss,
                ohne_eigene_beitraege: w.ohne_eigene_beitraege,
            };
            p.kirchensteuer_gezahlt += w.kirchensteuer_gezahlt;
            p.kirchensteuer_erstattet += w.kirchensteuer_erstattet;
        }
        for s in stamm.iter().filter(|s| s.art == "rente" && s.bezug == Some(*id)) {
            let r: RenteStamm = parse("rente", &s.werte)?;
            let Some(j) = angaben_von("rente_jahr", Some(s.id)).next() else {
                continue;
            };
            let j: RenteJahr = parse("rente_jahr", &j.werte)?;
            p.renten.push(match r.art {
                RentenArt::Basis => v::Rente::Basis(decuma_einkommensteuer::anlagen::Basisrente {
                    beginn: r.beginn,
                    jahresbetrag: j.jahresbetrag,
                    anpassungsbetrag: j.anpassungsbetrag,
                    steuerfreier_teil: r.steuerfreier_teil,
                    jahresbetrag_folgejahr: r.jahresbetrag_folgejahr,
                    folgerente: r.folgerente,
                    anders_geaendert: r.anders_geaendert,
                }),
                RentenArt::Privat => v::Rente::Privat {
                    beginn: r.beginn,
                    jahresbetrag: j.jahresbetrag,
                },
            });
        }
        for (bid, _, bez) in betriebe.iter().filter(|b| b.1 == Some(*id)) {
            let einkunftsart = stamm_von("betrieb", *bid)
                .and_then(|s| serde_json::from_value::<BetriebStamm>(s.werte.clone()).ok())
                .map(|b| b.einkunftsart);
            let Some(g) = angaben_von("gewinn", Some(*bid)).next() else {
                continue;
            };
            let g: Gewinn = parse("gewinn", &g.werte)?;
            p.betriebe.push(v::Betrieb {
                bezeichnung: bez.clone(),
                einkunftsart,
                gewinn: g.gewinn,
                hebesatz: g.hebesatz,
                messbetrag_bescheid: g.messbetrag_bescheid,
                gewerbesteuer_bescheid: g.gewerbesteuer_bescheid,
                hinzurechnungen: g.hinzurechnungen,
                gewerbeertrag: g.gewerbeertrag,
            });
        }
        for a in angaben_von("steuerbescheinigung", Some(*id)) {
            p.kapital.steuerbescheinigungen.push(parse(&a.art, &a.werte)?);
        }
        for a in angaben_von("foreign_capital_income", Some(*id)) {
            p.kapital.foreign.push(parse(&a.art, &a.werte)?);
        }
        if let Some(a) = angaben_von("kapitalvermoegen", Some(*id)).next() {
            let k: KapitalvermoegenAngabe = parse(&a.art, &a.werte)?;
            p.kapital.guenstigerpruefung = k.guenstigerpruefung;
            p.kapital.ueberpruefung = k.ueberpruefung;
            p.kapital.sparer_pauschbetrag_nicht_erklaert = k.sparer_pauschbetrag_nicht_erklaert;
            p.kapital.verlustvortrag_aktien = k.verlustvortrag_aktien;
            p.kapital.verlustvortrag_sonstige = k.verlustvortrag_sonstige;
        }
        for a in angaben_von("own_entry", Some(*id)) {
            let o: OwnEntryAngabe = parse(&a.art, &a.werte)?;
            own_entries.push(v::OwnEntry {
                form: o.form,
                line: o.line,
                amount: o.amount,
                person: hp.len(),
            });
        }
        hp.push(p);
        personen.push(PersonInfo {
            id: *id,
            name: format!("{vorname} {nachname}"),
            stamm: ps,
        });
    }
    let kinder_ids: Vec<Uuid> = stamm.iter().filter(|s| s.art == "kind").map(|s| s.id).collect();
    let mut kinder = vec![];
    for s in stamm.iter().filter(|s| s.art == "kind") {
        let k: KindStamm = parse("kind", &s.werte)?;
        kinder.push(v::Kind {
            geburtsdatum: k.geburtsdatum,
            monate: k.monate,
            zu_beiden: k.zu_beiden,
            im_haushalt: k.im_haushalt,
            uebertragung: k.uebertragung,
        });
    }
    let mut aufwendungen = vec![];
    for a in angaben.iter().filter(|a| a.art == "aufwand") {
        let w: AufwandAngabe = parse(&a.art, &a.werte)?;
        aufwendungen.push(v::Aufwand {
            art: w.art,
            betrag: w.betrag,
            getragen: w.getragen,
            ueberweisung: w.ueberweisung,
            kind: w.kind.and_then(|k| kinder_ids.iter().position(|x| *x == k)),
            recipient: w.recipient,
            insurance: w.insurance,
        });
    }
    let mut mietobjekte = vec![];
    for s in stamm.iter().filter(|s| s.art == "mietobjekt") {
        let m: MietobjektStamm = parse("mietobjekt", &s.werte)?;
        let j: MietobjektJahr = match angaben_von("mietobjekt_jahr", Some(s.id)).next() {
            Some(a) => parse(&a.art, &a.werte)?,
            None => continue,
        };
        mietobjekte.push(v::Mietobjekt {
            bezeichnung: m.bezeichnung,
            fertigstellung: m.fertigstellung,
            uebergang: m.uebergang,
            vermietung_ende: m.vermietung_ende,
            gebaeudeanteil: m.gebaeudeanteil,
            vorsteuerabzug: m.vorsteuerabzug,
            anteil_a_prozent: m.anteil_a_prozent,
            miete: j.miete,
            umlagen: j.umlagen,
            nachzahlung: j.nachzahlung,
            zinsen: j.zinsen,
            erhaltung: j.erhaltung,
            umgelegte_kosten: j.umgelegte_kosten,
            nicht_umgelegte_kosten: j.nicht_umgelegte_kosten,
            sonstige_kosten: j.sonstige_kosten,
            fahrten: j.fahrten,
            vergleichsmiete: j.vergleichsmiete,
        });
    }
    let ehe = stamm
        .iter()
        .find(|s| s.art == "ehe")
        .map(|s| parse::<v::Ehe>("ehe", &s.werte))
        .transpose()?;
    let veranlagungsart = art
        .map(|a| serde_json::from_value(Value::String(a)))
        .transpose()
        .map_err(internal)?;
    let haushalt = Haushalt {
        jahr,
        veranlagungsart,
        personen: hp,
        ehe,
        kinder,
        aufwendungen,
        haelftig,
        aufteilung_35a_a,
        mietobjekte,
        ausserhalb,
        own_entries,
    };
    Ok(Geladen {
        jahr,
        haushalt,
        personen,
        stamm,
        angaben,
        betriebe: betriebe.into_iter().filter_map(|(b, p, n)| Some((b, p?, n))).collect(),
        erledigt,
        beiseite,
        veranlagungsart,
        haelftig,
        steuernummer,
        person_a_open,
    })
}

pub(crate) async fn berechnen(ctx: &mut Ctx, jahr: i32) -> Result<(Geladen, Ergebnis, Parameter), Error> {
    let g = laden(ctx, jahr).await?;
    let p = parameter(ctx, jahr).await?;
    let e = v::veranlagen(&p, &g.haushalt).map_err(internal)?;
    Ok((g, e, p))
}

/// An amount as text: "3.492,00 €" in German, "EUR 3,492.00" in English.
pub(crate) fn eur(b: Decimal, sp: Sprache) -> String {
    let mut x = b.abs();
    x.rescale(2);
    let s = x.to_string();
    let (ganz, cent) = s.split_once('.').unwrap_or((&s, "00"));
    let (tausend, komma) = if sp == Sprache::De { ('.', ',') } else { (',', '.') };
    let mut g = String::new();
    for (i, c) in ganz.chars().enumerate() {
        if i > 0 && (ganz.len() - i) % 3 == 0 {
            g.push(tausend);
        }
        g.push(c);
    }
    let minus = if b < Decimal::ZERO { "-" } else { "" };
    tx(
        sp,
        format!("{minus}EUR {g}.{cent}"),
        format!("{minus}{g}{komma}{cent} €"),
    )
}

pub(crate) fn datum_text(d: NaiveDate, sp: Sprache) -> String {
    tx(
        sp,
        d.format("%Y-%m-%d").to_string(),
        format!("{:02}.{:02}.{}", d.day(), d.month(), d.year()),
    )
}

/// The Frist of the Einkommensteuererklärung of `jahr` from the rule data, by Pflicht or Antrag,
/// moved like every Frist; the consequence when it is today or passed.
/// None while the Pflicht depends on an open question.
pub(crate) async fn est_frist(
    ctx: &mut Ctx,
    jahr: i32,
    e: &Ergebnis,
) -> Result<Option<decuma_mandant::fristen::Frist>, Error> {
    let tag = NaiveDate::from_ymd_opt(jahr, 12, 31).ok_or_else(|| internal("year"))?;
    let (norm, url): (Option<String>, Option<String>) = sqlx::query_as(
        "select e->>'norm', e->'quelle'->>'url' from regelwerk_version r, jsonb_array_elements(r.inhalt) e
         where r.art = 'einkommensteuer' and r.kennung = 'veranlagung' and e->>'schluessel' = 'veranlagung'
         and r.gueltig_ab <= $1 and (r.gueltig_bis is null or r.gueltig_bis >= $1) order by r.gueltig_ab desc limit 1",
    )
    .bind(tag)
    .fetch_optional(ctx.db())
    .await?
    .unwrap_or_default();
    let sp = ctx.sprache;
    let von = NaiveDate::from_ymd_opt(jahr, 1, 1).ok_or_else(|| internal("year"))?;
    let Some(roh) = e.pflicht.frist else {
        return Ok(None);
    };
    decuma_mandant::fristen::feste_frist(
        ctx,
        "einkommensteuer",
        decuma_mandant::fristen::Zeitraum { von, bis: tag },
        roh,
        &format!("{}; {}", e.pflicht.fall, norm.unwrap_or_default()),
        &url.unwrap_or_default(),
        |lage| match lage {
            decuma_mandant::fristen::Lage::Offen | decuma_mandant::fristen::Lage::Erledigt => None,
            decuma_mandant::fristen::Lage::Heute => Some(tx(sp, "Due today.", "Heute ist der letzte Tag der Abgabe.")),
            decuma_mandant::fristen::Lage::Abgelaufen => Some(tx(
                sp,
                "The deadline has passed; the Finanzamt may set a late filing surcharge (§ 152 AO).",
                "Die Frist ist abgelaufen; das Finanzamt kann einen Verspätungszuschlag festsetzen (§ 152 AO).",
            )),
        },
    )
    .await
    .map(Some)
}

/// `frist.list` of a household: the Frist of the Einkommensteuererklärung of `jahr`, when the
/// Mandant is a natürliche Person with an Erklärung of that year.
pub fn weitere_fristen(
    ctx: &mut Ctx,
    jahr: i32,
) -> decuma_commands::BoxFuture<'_, Result<Vec<decuma_mandant::fristen::Frist>, Error>> {
    Box::pin(async move {
        let da: bool = sqlx::query_scalar(
            "select exists(select 1 from est_erklaerung where jahr = $1)
               and exists(select 1 from mandant where mandant_id = $2 and mandantenart = 'natuerliche_person')",
        )
        .bind(jahr)
        .bind(ctx.target.id())
        .fetch_one(ctx.db())
        .await?;
        if !da {
            return Ok(vec![]);
        }
        let (_, e, _) = berechnen(ctx, jahr).await?;
        Ok(est_frist(ctx, jahr, &e).await?.into_iter().collect())
    })
}

pub(crate) fn datum_opt(d: Option<NaiveDate>, sp: Sprache) -> String {
    d.map(|d| datum_text(d, sp)).unwrap_or_default()
}

/// The Meldungen the household files: one, or one per Person with Einzelveranlagung of spouses.
pub(crate) fn meldungen(e: &Ergebnis, jahr: i32, personen: usize) -> Vec<(String, Option<usize>)> {
    if e.gewaehlt == v::Veranlagungsart::EinzelveranlagungEhegatten && personen == 2 {
        vec![(format!("est-{jahr}-a"), Some(0)), (format!("est-{jahr}-b"), Some(1))]
    } else {
        vec![(format!("est-{jahr}"), None)]
    }
}

pub(crate) fn formularwerte(g: &Geladen, e: &Ergebnis, fuer: Option<usize>) -> Vec<formular::Formularwert> {
    formular::werte_fuer(&g.haushalt, e, fuer)
}

pub(crate) type Werte = BTreeMap<String, String>;

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// An own entry's line is text or a number (26 and "26" alike, "26a" as printed), checked
    /// against the topic's line list.
    #[test]
    fn own_entry_line_text_or_number() {
        let z = |line: Value| {
            feld_von(angabe_pruefen(
                "own_entry",
                2025,
                &json!({ "form": "kap", "line": line, "amount": "10.50" }),
            ))
        };
        for ok in [json!(26), json!("26"), json!("26a")] {
            assert_eq!(z(ok.clone()), "ok", "{ok}");
        }
        for nein in [json!(27), json!("26b"), json!(" 26")] {
            assert_eq!(z(nein.clone()), "line", "{nein}");
        }
    }

    /// The field a refusal names, or "ok".
    fn feld_von(r: Result<(), Error>) -> String {
        r.map_or_else(
            |e| e.message.split(':').next().unwrap_or_default().to_string(),
            |_| "ok".into(),
        )
    }

    /// The entry forms of Anlage V, R, S and G (issue #130): what a form can send wrong is refused
    /// naming the field. A Nachzahlung may be negative (an Erstattung, kb anlage-v-vermietung.md,
    /// Zeile 21); the Rentenanpassungsbetrag is part of the Jahresbetrag (kb anlage-r-renten.md,
    /// Zeile 5 "in Zeile 4 enthalten").
    #[test]
    fn what_the_entry_forms_can_send_wrong() {
        let objekt = json!({ "bezeichnung": "Wohnung", "fertigstellung": 1995, "uebergang": "2021-07-01", "gebaeudeanteil": "1000", "anteil_a_prozent": "100" });
        assert_eq!(feld_von(stamm_pruefen("mietobjekt", &objekt)), "ok");
        let mut leer = objekt.clone();
        leer["bezeichnung"] = json!(" ");
        assert_eq!(feld_von(stamm_pruefen("mietobjekt", &leer)), "bezeichnung");
        let mut ende = objekt.clone();
        ende["vermietung_ende"] = json!("2021-06-30");
        assert_eq!(feld_von(stamm_pruefen("mietobjekt", &ende)), "vermietung_ende");

        let jahr = |w: Value| feld_von(angabe_pruefen("mietobjekt_jahr", 2025, &w));
        assert_eq!(jahr(json!({ "miete": "100", "nachzahlung": "-50" })), "ok");
        assert_eq!(jahr(json!({ "zinsen": "-1" })), "zinsen");
        assert_eq!(
            jahr(json!({ "fahrten": { "anzahl": -1, "einfache_km": 5 } })),
            "fahrten"
        );
        assert_eq!(
            jahr(json!({ "erhaltung": [{ "leistung": "2025-03-01", "netto": "-1", "bezahlt": 2025 }] })),
            "erhaltung"
        );
        assert_eq!(
            jahr(json!({ "erhaltung": [{ "leistung": "2025-03-01", "netto": "1", "bezahlt": 2026 }] })),
            "erhaltung"
        );

        let rente = |w: Value| feld_von(angabe_pruefen("rente_jahr", 2025, &w));
        assert_eq!(
            rente(json!({ "jahresbetrag": "12000", "anpassungsbetrag": "300" })),
            "ok"
        );
        assert_eq!(rente(json!({ "jahresbetrag": "-1" })), "jahresbetrag");
        assert_eq!(
            rente(json!({ "jahresbetrag": "100", "anpassungsbetrag": "101" })),
            "anpassungsbetrag"
        );

        let gewinn = |w: Value| feld_von(angabe_pruefen("gewinn", 2025, &w));
        assert_eq!(gewinn(json!({ "gewinn": "-500" })), "ok", "a loss");
        assert_eq!(
            gewinn(json!({ "gewinn": "1", "messbetrag_bescheid": "-1" })),
            "messbetrag_bescheid"
        );
        assert_eq!(
            gewinn(json!({ "gewinn": "1", "gewerbesteuer_bescheid": "-1" })),
            "gewerbesteuer_bescheid"
        );
    }
}
