//! The Commands and queries of Filing 1 (contract: `https://decuma.de/en/docs/developers/app-contract`, "Filing 1").

use std::collections::BTreeMap;
use std::sync::Arc;

use chrono::{Datelike, NaiveDate};
use decuma_commands::liste::{Liste as ListeT, Listenabfrage, Spalten};
use decuma_commands::{Code, Command, Ctx, Error, Freigabeklasse, Kind, Scope, Sprache, plural};
use decuma_core::{Betrag, Uuid};
use decuma_mandant::fristen::{Frist, Lage as FristLage, Zeitraum};
use decuma_mandant::mandant::Voranmeldungszeitraum;
use decuma_ports::{Auftrag, Sendung, Uebermittlungsweg, Uebermittlungswege, VonHand};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::formular::{Definition, Pruefung, Wert};
use crate::{
    MELDUNGSART, OffenerBankumsatz, OffenerVorgang, Stand, Uebermittlung, Verlauf, bezeichnung, conflict, eur,
    internal, kennzahlwerte, name, offenes, stand, tx, validation, zeitraeume, zeitraum,
};

// ---------- shapes ----------

#[derive(Serialize, schemars::JsonSchema)]
pub struct Fundstelle {
    pub text: String,
    pub url: String,
    pub abgerufen_am: NaiveDate,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Beitrag {
    pub buchung_id: Uuid,
    #[serde(rename = "number")]
    pub nummer: i64,
    #[serde(rename = "date")]
    pub datum: NaiveDate,
    pub text: String,
    pub pos: i32,
    pub konto: String,
    pub steuerschluessel: Option<String>,
    #[serde(rename = "role")]
    pub rolle: Option<String>,
    #[serde(rename = "amount")]
    pub betrag: Betrag,
    pub meldedatum: Option<NaiveDate>,
    pub betrieb_id: Uuid,
    pub beleg_ids: Vec<Uuid>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct BetriebAnteil {
    pub betrieb_id: Uuid,
    #[serde(rename = "name")]
    pub bezeichnung: String,
    pub exakt: Betrag,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Kennzahlwert {
    pub schluessel: String,
    pub kennzahl: Option<String>,
    pub zeile: u32,
    #[serde(rename = "kind")]
    pub art: String,
    pub label: String,
    #[serde(rename = "name")]
    pub bezeichnung: String,
    pub quelle: Fundstelle,
    #[serde(rename = "unit", alias = "einheit")]
    pub einheit: String,
    pub exakt: Betrag,
    pub gemeldet: Betrag,
    #[serde(rename = "difference")]
    pub differenz: Betrag,
    pub buchungen: Vec<Beitrag>,
    pub betriebe: Vec<BetriebAnteil>,
    #[serde(rename = "notice")]
    pub hinweis: Option<String>,
    /// Kennzahl 70: the day of the change.
    #[serde(rename = "date")]
    pub datum: Option<NaiveDate>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Rundungsparameter {
    pub name: String,
    pub wert: String,
    pub quelle: Fundstelle,
    /// Internal (ADR 0039): kept, never serialised.
    #[serde(skip_serializing)]
    #[schemars(skip)]
    pub verifiziert: bool,
    #[serde(skip_serializing)]
    #[schemars(skip)]
    #[serde(rename = "notice")]
    pub hinweis: String,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Formular {
    pub kennung: String,
    #[serde(rename = "valid_from")]
    pub gueltig_ab: NaiveDate,
    pub quelle_url: String,
    pub abgerufen_am: NaiveDate,
    /// Internal (ADR 0039): kept, never serialised.
    #[serde(skip_serializing)]
    #[schemars(skip)]
    pub verifikation: Value,
    pub rundung: Vec<Rundungsparameter>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct RegelVersion {
    #[serde(rename = "kind")]
    pub art: String,
    pub kennung: String,
    #[serde(rename = "valid_from")]
    pub gueltig_ab: NaiveDate,
    pub quelle_url: String,
    pub abgerufen_am: NaiveDate,
    /// Internal (ADR 0039): kept, never serialised.
    #[serde(skip_serializing)]
    #[schemars(skip)]
    pub verifikation: Value,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Freigabe {
    #[serde(rename = "release_id")]
    pub freigabe_id: Uuid,
    pub version: i32,
    pub hash: String,
    /// gueltig, verbraucht or verfallen.
    #[serde(rename = "state")]
    pub zustand: String,
    pub von: Value,
    pub am: chrono::DateTime<chrono::Utc>,
    #[serde(rename = "without_cases")]
    pub ohne_vorgaenge: Vec<Uuid>,
    pub uebermittlung: Option<Uebermittlung>,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "MeldungVersion")]
pub struct Version {
    pub version: i32,
    pub weg: String,
    /// Null: recorded as filed outside with another evidence.
    pub transferticket: Option<String>,
    #[serde(rename = "transmitted_on")]
    pub uebermittelt_am: NaiveDate,
    /// uebermittelt or berichtigt.
    #[serde(rename = "state")]
    pub zustand: String,
    pub werte: BTreeMap<String, String>,
    #[serde(rename = "log")]
    pub protokoll: Option<String>,
}

#[derive(Clone, Serialize, schemars::JsonSchema)]
pub struct Abweichung {
    pub schluessel: String,
    pub kennzahl: Option<String>,
    #[serde(rename = "transmitted")]
    pub uebermittelt: Option<String>,
    pub berechnet: Option<String>,
}

#[derive(Clone, Serialize, schemars::JsonSchema)]
#[schemars(rename = "MeldungSchritt")]
pub struct Schritt {
    pub code: String,
    pub text: String,
    pub href: Option<String>,
}

fn schritt(code: &str, text: impl Into<String>, href: Option<String>) -> Schritt {
    Schritt {
        code: code.into(),
        text: text.into(),
        href,
    }
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct ZeitraumAusgabe {
    pub von: NaiveDate,
    pub bis: NaiveDate,
    /// monat or quartal.
    #[serde(rename = "kind")]
    pub art: String,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "MeldungWeg")]
pub struct Weg {
    pub weg: String,
    #[serde(rename = "name")]
    pub bezeichnung: String,
    /// Of a way that sends itself: test (nothing is filed) or live.
    pub mode: Option<String>,
    /// Why this way is not possible now (no certificate, an expired one).
    pub refusal: Option<String>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Meldung {
    pub meldung: String,
    pub meldungsart: String,
    #[serde(rename = "name")]
    pub bezeichnung: String,
    #[serde(rename = "period")]
    pub zeitraum: ZeitraumAusgabe,
    pub besteuerungsart: String,
    pub voranmeldungszeitraum: Option<Voranmeldungszeitraum>,
    pub kleinunternehmer: bool,
    pub steuernummer: Option<String>,
    #[serde(rename = "state")]
    pub zustand: String,
    pub version: i32,
    pub berichtigte_anmeldung: bool,
    #[serde(rename = "result")]
    pub ergebnis: Kennzahlwert,
    pub kennzahlen: Vec<Kennzahlwert>,
    #[serde(rename = "checks")]
    pub pruefungen: Vec<Pruefung>,
    pub stand: Value,
    pub stand_hash: String,
    pub formular: Formular,
    #[serde(rename = "rules")]
    pub regeln: Vec<RegelVersion>,
    #[serde(rename = "open_cases", alias = "offene_vorgaenge")]
    pub offene_vorgaenge: Vec<OffenerVorgang>,
    // Internal: #141
    /// Bankumsätze of the period whose effect is unknown; each needs a reason at the Freigabe.
    #[serde(rename = "open_bank_transactions", alias = "offene_bankumsaetze")]
    pub offene_bankumsaetze: Vec<OffenerBankumsatz>,
    /// Invoices that are here while their supply ends after the period, unpaid by its end: paid in
    /// the period after all (link the bank line), the paid part counts in it.
    pub unpaid_sections: Vec<decuma_buchhaltung::zahlung::UnpaidSection>,
    /// Belege that count in the period and whose time of the supply comes from an earlier answer for
    /// the issuer: a person can change the day of each.
    pub days_by_answer: Vec<decuma_buchhaltung::reading::DayByAnswer>,
    /// Kennzahlen whose declared tax differs from the booked tax lines by rounding.
    pub tax_by_sum: Vec<crate::formular::TaxBySum>,
    #[serde(rename = "release")]
    pub freigabe: Option<Freigabe>,
    #[serde(rename = "versions")]
    pub versionen: Vec<Version>,
    #[serde(rename = "deviations")]
    pub abweichungen: Vec<Abweichung>,
    pub organkreis: String,
    #[serde(rename = "release_missing", alias = "freigabe_fehlt")]
    pub freigabe_fehlt: Option<Schritt>,
    pub wege: Vec<Weg>,
    pub frist: Option<Frist>,
    #[serde(rename = "next_step")]
    pub naechster_schritt: Schritt,
    #[serde(rename = "without_buchungen", alias = "ohne_buchungen")]
    pub ohne_buchungen: bool,
    #[serde(rename = "notices")]
    pub hinweise: Vec<Hinweis>,
}

fn route(meldung: &str) -> String {
    format!("#/steuern/{meldung}")
}

fn fundstelle(text: &str, q: &Option<crate::formular::Quelle>, v: &decuma_buchhaltung::regeln::Version) -> Fundstelle {
    Fundstelle {
        text: text.into(),
        url: q.as_ref().map_or(v.quelle_url.clone(), |q| q.url.clone()),
        abgerufen_am: q.as_ref().map_or(v.abgerufen_am, |q| q.abgerufen_am),
    }
}

fn formular(v: &decuma_buchhaltung::regeln::Version, d: &Definition) -> Formular {
    Formular {
        kennung: v.kennung.clone(),
        gueltig_ab: v.gueltig_ab,
        quelle_url: v.quelle_url.clone(),
        abgerufen_am: v.abgerufen_am,
        verifikation: v.verifikation.clone(),
        // The rounding of Kennzahl 38 belongs to the Sondervorauszahlung, not to this form, and is
        // silent (ADR 0039); the release day of the form year is no rounding.
        rundung: d
            .parameter
            .iter()
            .filter(|p| !matches!(p.schluessel.as_str(), "sondervorauszahlung_rundung" | "freigabe_ab"))
            .map(|p| Rundungsparameter {
                name: p.schluessel.clone(),
                wert: p.wert.clone(),
                quelle: fundstelle(&p.fundstelle, &p.quelle, v),
                verifiziert: p.verifiziert,
                hinweis: p.hinweis.clone(),
            })
            .collect(),
    }
}

async fn betriebe(ctx: &mut Ctx) -> Result<BTreeMap<Uuid, String>, Error> {
    let rows: Vec<(Uuid, String)> = sqlx::query_as("select id, bezeichnung from betrieb")
        .fetch_all(ctx.db())
        .await?;
    Ok(rows.into_iter().collect())
}

fn kennzahlwert(s: &Stand, w: &Wert, betriebe: &BTreeMap<Uuid, String>) -> Kennzahlwert {
    let zeilen = &s.b.zeilen;
    let mut anteile: BTreeMap<Uuid, Betrag> = BTreeMap::new();
    for (i, x) in &w.beitraege {
        *anteile.entry(zeilen[*i].betrieb_id).or_default() += x;
    }
    Kennzahlwert {
        schluessel: w.feld.schluessel.clone(),
        kennzahl: w.feld.kennzahl.clone(),
        zeile: w.feld.zeile,
        art: w.feld.art.clone(),
        label: w.feld.label.clone(),
        bezeichnung: w.feld.bezeichnung.clone(),
        quelle: fundstelle(&w.feld.fundstelle, &w.feld.quelle, &s.b.version),
        einheit: w.feld.einheit.clone(),
        exakt: w.exakt,
        gemeldet: w.gemeldet,
        differenz: w.gemeldet - w.exakt,
        datum: w.datum,
        buchungen: w
            .beitraege
            .iter()
            .map(|(i, betrag)| {
                let z = &zeilen[*i];
                Beitrag {
                    buchung_id: z.buchung_id,
                    nummer: z.nummer,
                    datum: z.datum,
                    text: z.text.clone(),
                    pos: z.pos,
                    konto: z.konto.clone(),
                    steuerschluessel: z.steuerschluessel.clone(),
                    rolle: z.rolle.clone(),
                    betrag: *betrag,
                    meldedatum: z.meldedatum,
                    betrieb_id: z.betrieb_id,
                    beleg_ids: z.beleg_ids.clone(),
                }
            })
            .collect(),
        betriebe: anteile
            .into_iter()
            .map(|(id, exakt)| BetriebAnteil {
                betrieb_id: id,
                bezeichnung: betriebe.get(&id).cloned().unwrap_or_default(),
                exakt,
            })
            .collect(),
        hinweis: w.feld.hinweis.clone(),
    }
}

fn abweichungen(d: &Definition, alt: &BTreeMap<String, String>, neu: &BTreeMap<String, String>) -> Vec<Abweichung> {
    let (a, n) = (kennzahlwerte(d, alt), kennzahlwerte(d, neu));
    d.felder
        .iter()
        .filter(|f| a.get(&f.schluessel) != n.get(&f.schluessel) && f.kennzahl.is_some() && f.schluessel != "10")
        .map(|f| Abweichung {
            schluessel: f.schluessel.clone(),
            kennzahl: f.kennzahl.clone(),
            uebermittelt: a.get(&f.schluessel).cloned(),
            berechnet: n.get(&f.schluessel).cloned(),
        })
        .collect()
}

pub(crate) fn wege(ctx: &Ctx) -> Vec<Arc<dyn Uebermittlungsweg>> {
    ctx.services
        .get::<Uebermittlungswege>()
        .map(|w| w.0.clone())
        .unwrap_or_else(|_| vec![Arc::new(VonHand)])
}

/// What is open is payroll the person may not see (English, German).
const LOHN_OFFEN: (&str, &str) = (
    "A payroll payment of this period is not resolved: a person with the right \"Sees payroll\" settles it or gives the Freigabe.",
    "Eine Lohnzahlung dieses Zeitraums ist nicht geklärt: Eine Person mit dem Recht „Sieht Lohn“ klärt sie oder gibt die Meldung frei.",
);

/// The ways of this installation for a Meldungsart.
pub(crate) async fn wege_der(ctx: &mut Ctx, art: &str) -> Result<Vec<Weg>, Error> {
    let mut out = vec![];
    for w in wege(ctx).into_iter().filter(|w| w.meldungsarten().contains(&art)) {
        out.push(crate::eric::way(ctx, w.as_ref()).await?);
    }
    Ok(out)
}

fn lohn_offen(s: &Stand) -> Schritt {
    let (en, de) = LOHN_OFFEN;
    schritt("bankumsaetze_lohn", tx(s.sp, en, de), None)
}

/// The one thing that keeps the Freigabe button disabled; `vorgaenge` and `geprueft` are settled
/// on the screen by the two checkboxes.
fn freigabe_fehlt(s: &Stand, offen: &[OffenerVorgang], bank: &[OffenerBankumsatz], lohn: bool) -> Option<Schritt> {
    let r = route(&s.meldung);
    let sp = s.sp;
    if s.organkreis == "offen" {
        return Some(schritt(
            "organkreis_beantworten",
            tx(
                sp,
                "Answer first: does the business belong to an Organkreis?",
                "Beantworte zuerst: Gehört das Unternehmen zu einem Organkreis?",
            ),
            Some(r),
        ));
    }
    if s.organkreis == "ja" {
        return Some(schritt(
            "organkreis_ja",
            tx(
                sp,
                "As an Organgesellschaft this business files no Voranmeldung; the Organträger files. If it is the Organträger itself, it files the turnover of the whole Organkreis in Mein ELSTER; the product does not compute that (§ 2 Abs. 2 Nr. 2 UStG).",
                "Als Organgesellschaft gibt dieses Unternehmen keine Voranmeldung ab, der Organträger meldet. Ist es selbst der Organträger, meldet es die Umsätze des ganzen Organkreises in Mein ELSTER; das rechnet das Produkt nicht (§ 2 Abs. 2 Nr. 2 UStG).",
            ),
            Some(r),
        ));
    }
    if s.organkreis == "wechsel" {
        return Some(schritt(
            "organkreis_wechsel",
            s.organkreis_stand.wechsel_text(sp, &s.z),
            Some(r),
        ));
    }
    if s.steuernummer.is_none() {
        return Some(schritt(
            "steuernummer_fehlt",
            tx(
                sp,
                "Enter the Steuernummer in Konto > Unternehmen",
                "Steuernummer in Konto > Unternehmen eintragen",
            ),
            Some("#/konto/unternehmen".into()),
        ));
    }
    if let Some(p) = s.b.ergebnis.pruefungen.iter().find(|p| !p.ok) {
        return Some(schritt("pruefung_fehlgeschlagen", p.text.clone(), Some(r)));
    }
    if s.bereits_uebermittelt() {
        return Some(schritt(
            "bereits_uebermittelt",
            tx(
                sp,
                "This version is already transmitted.",
                "Diese Version ist schon übermittelt.",
            ),
            Some(r),
        ));
    }
    if lohn {
        return Some(lohn_offen(s));
    }
    if !offen.is_empty() {
        let n = offen.len();
        return Some(schritt(
            "vorgaenge_bestaetigen",
            tx(
                sp,
                format!("{n} open Vorgänge: clear them first or confirm without these Vorgänge"),
                format!("{n} offene Vorgänge: erst klären oder ohne diese Vorgänge bestätigen"),
            ),
            Some(r),
        ));
    }
    let n = bank.len();
    if n > 0 {
        return Some(schritt(
            "bankumsaetze_bestaetigen",
            tx(
                sp,
                format!("{n} Bankumsätze not resolved: resolve them first or confirm without them, each with a reason"),
                format!("{n} Bankumsätze nicht geklärt: erst klären oder ohne sie bestätigen, jeweils mit Grund"),
            ),
            Some(r),
        ));
    }
    Some(schritt(
        "geprueft",
        tx(
            sp,
            "Confirm: I have checked the values.",
            "Bestätige: Ich habe die Werte geprüft.",
        ),
        Some(r),
    ))
}

fn zahlen_text(betrag: Betrag, frist: &Option<Frist>, sp: Sprache) -> Schritt {
    if betrag < Betrag::ZERO {
        let e = eur(-betrag, sp);
        return schritt(
            "erstattung",
            tx(
                sp,
                format!(
                    "Transmitted. The Finanzamt refunds {e} once it agrees (§ 168 AO), without a separate application."
                ),
                format!(
                    "Übermittelt. Das Finanzamt erstattet {e} nach seiner Zustimmung (§ 168 AO), ohne gesonderten Antrag."
                ),
            ),
            None,
        );
    }
    let e = eur(betrag, sp);
    let (bis_en, bis_de) = frist
        .as_ref()
        .and_then(|f| f.zahlung_bis)
        .map(|z| {
            (
                format!(" by {}", z.format("%Y-%m-%d")),
                format!(" bis zum {}", z.format("%d.%m.%Y")),
            )
        })
        .unwrap_or_default();
    schritt(
        "zahlen",
        tx(
            sp,
            format!("Transmitted. Pay {e}{bis_en} to the Finanzamt."),
            format!("Übermittelt. Zahle {e}{bis_de} an das Finanzamt."),
        ),
        None,
    )
}

fn naechster_schritt(s: &Stand, offen: &[OffenerVorgang], bank: &[OffenerBankumsatz], lohn: bool) -> Schritt {
    let r = route(&s.meldung);
    let sp = s.sp;
    let fehlt = freigabe_fehlt(s, offen, bank, lohn);
    if s.organkreis == "ja" && s.gesendet.is_empty() {
        return schritt(
            "keiner",
            tx(
                sp,
                "Does not apply to this business as an Organgesellschaft: the Organträger files the turnover of the Organkreis. If it is the Organträger itself, file the Voranmeldung of the whole Organkreis in Mein ELSTER.",
                "Entfällt für dieses Unternehmen als Organgesellschaft: der Organträger meldet die Umsätze des Organkreises. Ist es selbst der Organträger, gib die Voranmeldung des ganzen Organkreises in Mein ELSTER ab.",
            ),
            None,
        );
    }
    if s.organkreis == "offen" || (s.organkreis == "wechsel" && s.gesendet.is_empty()) {
        return fehlt.unwrap();
    }
    if s.bereits_uebermittelt() {
        return zahlen_text(s.zahllast(), &s.frist, sp);
    }
    if s.freigabe_zustand == Some("gueltig") {
        return schritt(
            "uebermitteln",
            tx(
                sp,
                "Released, not yet transmitted: type the values of the input sheet into Mein ELSTER and record the Transferticket here.",
                "Freigegeben, noch nicht übermittelt: Werte aus dem Eingabeblatt in Mein ELSTER eintragen und das Transferticket hier vermerken.",
            ),
            Some(format!("{r}/freigabe")),
        );
    }
    let unverzueglich = tx(
        sp,
        "A return that states too little tax is to be corrected without delay (§ 153 Abs. 1 AO, AEAO zu § 153 Nr. 5.1).",
        "Eine Anmeldung, die zu wenig Steuer ausweist, ist unverzüglich zu berichtigen (§ 153 Abs. 1 AO, AEAO zu § 153 Nr. 5.1).",
    );
    let alt: Option<Betrag> = s
        .gesendet
        .last()
        .map(|g| g.werte.get("83").and_then(|v| v.parse().ok()).unwrap_or_default());
    let steigt = alt.is_some_and(|a| s.zahllast() > a);
    if lohn {
        return lohn_offen(s);
    }
    if !offen.is_empty() {
        let w: Betrag = offen
            .iter()
            .filter_map(|v| v.wirkung.as_ref())
            .map(|w| w.zahllast)
            .sum();
        let (n, e) = (offen.len(), eur(w, sp));
        let zusatz = if steigt {
            format!(" {unverzueglich}")
        } else {
            String::new()
        };
        return schritt(
            "vorgaenge_klaeren",
            tx(
                sp,
                format!(
                    "{n} open {} in this period (estimated effect on the amount due {e}): clear {} first or release without {}.{zusatz}",
                    plural(n, "Vorgang", "Vorgänge"),
                    plural(n, "it", "them"),
                    plural(n, "it", "them")
                ),
                format!(
                    "{n} {} in diesem Zeitraum (geschätzte Wirkung auf die Zahllast {e}): erst klären oder ohne {} freigeben.{zusatz}",
                    plural(n, "offener Vorgang", "offene Vorgänge"),
                    plural(n, "ihn", "sie")
                ),
            ),
            Some("#/eingang".into()),
        );
    }
    if !bank.is_empty() {
        let n = bank.len();
        return schritt(
            "bankumsaetze_klaeren",
            tx(
                sp,
                format!(
                    "{n} {} in this period {} not resolved; {} effect on the Meldung is unknown ({} can hold Vorsteuer, tax you owe as recipient or, under Istversteuerung, received turnover). Resolve {} first or release without {}.",
                    plural(n, "Bankumsatz", "Bankumsätze"),
                    plural(n, "is", "are"),
                    plural(n, "its", "their"),
                    plural(n, "it", "they"),
                    plural(n, "it", "them"),
                    plural(n, "it", "them")
                ),
                format!(
                    "{n} {} in diesem Zeitraum {} nicht geklärt; {} Wirkung auf die Meldung ist unbekannt ({} Vorsteuer, Steuer als Leistungsempfänger oder bei Istversteuerung vereinnahmte Umsätze enthalten). Erst klären oder ohne {} freigeben.",
                    plural(n, "Bankumsatz", "Bankumsätze"),
                    plural(n, "ist", "sind"),
                    plural(n, "seine", "ihre"),
                    plural(n, "er kann", "sie können"),
                    plural(n, "ihn", "sie")
                ),
            ),
            Some("#/ausgaben/zahlungen".into()),
        );
    }
    if let Some(f) = &fehlt
        && matches!(f.code.as_str(), "pruefung_fehlgeschlagen" | "steuernummer_fehlt")
    {
        return f.clone();
    }
    if let Some(alt) = alt {
        let neu = s.zahllast();
        let text = if steigt {
            let e = eur(neu - alt, sp);
            tx(
                sp,
                format!(
                    "Berichtigung needed: the amount due rises by {e}. {unverzueglich} Review and release the Berichtigung; pay the difference at once, then no Säumniszuschlag arises (AEAO zu § 240 Nr. 1)."
                ),
                format!(
                    "Berichtigung nötig: Die Zahllast steigt um {e}. {unverzueglich} Berichtigung prüfen und freigeben; den Mehrbetrag sofort zahlen, dann fällt kein Säumniszuschlag an (AEAO zu § 240 Nr. 1)."
                ),
            )
        } else {
            let e = eur(alt - neu, sp);
            tx(
                sp,
                format!(
                    "Berichtigung needed: the amount due falls by {e}. Review and release the Berichtigung; it takes effect only once the Finanzamt agrees (§ 168 Satz 2 AO)."
                ),
                format!(
                    "Berichtigung nötig: Die Zahllast sinkt um {e}. Berichtigung prüfen und freigeben; sie wirkt erst mit Zustimmung des Finanzamts (§ 168 Satz 2 AO)."
                ),
            )
        };
        return schritt("berichtigen", text, Some(format!("{r}/freigabe")));
    }
    schritt(
        "freigeben",
        tx(
            sp,
            "Ready for the Freigabe: check the values and release.",
            "Bereit zur Freigabe: Werte prüfen und freigeben.",
        ),
        Some(format!("{r}/freigabe")),
    )
}

/// The Hinweise of a Meldung from its state and its open Bankumsätze (filing.get, and the list
/// for attention.list without computing the state twice).
fn hinweise_von(s: &Stand, bank: &[OffenerBankumsatz]) -> Vec<Hinweis> {
    let sp = s.sp;
    let mut hinweise = Vec::new();
    if s.b.zeilen.is_empty() {
        hinweise.push(hinweis(
            "ohne_buchungen",
            tx(
                sp,
                // Wording of § 18 Abs. 1 Satz 1 UStG (kb umsatzsteuer/wer-muss-eine-voranmeldung-abgeben.md).
                "There is no Buchung in this period; the Meldung reads zero. By § 18 Abs. 1 Satz 1 UStG the Voranmeldung is due after every Voranmeldungszeitraum, also without turnover.",
                "In diesem Zeitraum gibt es keine Buchung; die Meldung lautet auf null. Nach § 18 Abs. 1 Satz 1 UStG ist die Voranmeldung nach Ablauf jedes Voranmeldungszeitraums abzugeben, auch ohne Umsatz.",
            ),
        ));
    }
    if !bank.is_empty() && !s.bereits_uebermittelt() {
        hinweise.push(hinweis("bankumsaetze_offen", bank_text(bank.len(), sp)));
    }
    // The rounding parameters that are not verified are on the reservation list of ADR 0039,
    // silent to users (their worst case is a rounding difference).
    hinweise.extend(rundung_vorsteuer(s));
    if crate::formular::kz61_ohne_erwerb(&s.b.ergebnis) {
        hinweise.push(hinweis(
            "kz61_ohne_erwerb",
            tx(
                s.sp,
                "Kennzahl 61 is filled although no intra-Community acquisition stands in Kennzahl 89, 93 or 95 of this period. Check the assignment of the Vorsteuer.",
                "Kennzahl 61 ist gefüllt, ohne dass in diesem Zeitraum ein innergemeinschaftlicher Erwerb in Kennzahl 89, 93 oder 95 steht. Prüfe die Zuordnung der Vorsteuer.",
            ),
        ));
    }
    hinweise
}

#[derive(Clone, Serialize, schemars::JsonSchema)]
#[schemars(rename = "MeldungHinweis")]
pub struct Hinweis {
    pub code: String,
    pub text: String,
}

fn hinweis(code: &str, text: String) -> Hinweis {
    Hinweis {
        code: code.into(),
        text,
    }
}

/// Kz 67 and 61 are the deductible part of the declared tax (§ 15 Abs. 1 Satz 1 Nr. 3, 4 UStG;
/// kb rundung-und-berechnung-voranmeldung.md): with full deduction proven from the lines the
/// Formulardefinition (`abzug_von`) reports the declared tax and the difference is zero. When
/// the lines of a declared field do not prove it (non-deductible lines that do not cancel out, or
/// booked Vorsteuer and tax differ), its booked Vorsteuer is reported and the difference is shown
/// here; how a deductible part is
/// rounded is not verified (ADR 0039: a rounding item, on the reservation list, not shown).
fn rundung_vorsteuer(s: &Stand) -> Vec<Hinweis> {
    let e = &s.b.ergebnis;
    let wert = |k: &str| e.wert(k).map_or(Betrag::ZERO, |w| w.gemeldet);
    let mut out = Vec::new();
    for (code, steuer, vst, name_en, name_de) in [
        (
            "rundung_13b_vorsteuer",
            &["47", "74", "85"][..],
            "67",
            "Kennzahl 47, 74, 85",
            "Kennzahl 47, 74, 85",
        ),
        (
            "rundung_erwerb_vorsteuer",
            &["z25.steuer", "z26.steuer"][..],
            "61",
            "the tax of Kennzahl 89 and 93 (lines 25, 26)",
            "Steuer zu Kennzahl 89 und 93 (Zeilen 25, 26)",
        ),
    ] {
        let summe: Betrag = steuer.iter().map(|k| wert(k)).sum();
        let d = summe - wert(vst);
        if summe.is_zero() || d.is_zero() {
            continue;
        }
        let (sp, de) = (s.sp, eur(d, s.sp));
        out.push(hinweis(
            code,
            tx(
                sp,
                format!("{name_en} ({}) and Kennzahl {vst} ({}) differ by {de}. The Buchungen do not show full Vorsteuerabzug (a line is booked as not deductible, or the booked Vorsteuer differs from the booked tax), so the booked Vorsteuer is reported. Check the difference before the Freigabe.", eur(summe, sp), eur(wert(vst), sp)),
                format!("{name_de} ({}) und Kennzahl {vst} ({}) weichen um {de} ab. Die Buchungen zeigen keinen vollen Vorsteuerabzug (eine Zeile ist als nicht abziehbar gebucht, oder die gebuchte Vorsteuer weicht von der gebuchten Steuer ab), deshalb gilt die gebuchte Vorsteuer. Prüfe die Differenz vor der Freigabe.", eur(summe, sp), eur(wert(vst), sp)),
            ),
        ));
    }
    out
}

/// The warning about unresolved Bankumsätze of the period, on the Meldung and at the Freigabe.
fn bank_text(n: usize, sp: Sprache) -> String {
    tx(
        sp,
        format!(
            "{n} {} of this period {} not resolved (no Beleg, no link); what {} in this Meldung is unknown.",
            plural(n, "Bankumsatz", "Bankumsätze"),
            plural(n, "is", "are"),
            plural(n, "it changes", "they change")
        ),
        format!(
            "{n} {} dieses Zeitraums {} nicht geklärt (kein Beleg, keine Zuordnung); was {} an dieser Meldung {}, ist unbekannt.",
            plural(n, "Bankumsatz", "Bankumsätze"),
            plural(n, "ist", "sind"),
            plural(n, "er", "sie"),
            plural(n, "ändert", "ändern")
        ),
    )
}

async fn meldung_ausgeben(ctx: &mut Ctx, s: &Stand) -> Result<Meldung, Error> {
    let betriebe = betriebe(ctx).await?;
    let (offen, bank, lohn) = offenes(ctx, &s.z, s.status.ist).await?;
    let def = &s.b.def;
    let kennzahlen: Vec<Kennzahlwert> =
        s.b.ergebnis
            .werte
            .iter()
            .map(|w| kennzahlwert(s, w, &betriebe))
            .collect();
    let ergebnis = kennzahlwert(
        s,
        s.b.ergebnis.wert("83").ok_or_else(|| internal("no Kennzahl 83"))?,
        &betriebe,
    );
    let mut regeln_used = vec![RegelVersion {
        art: "formulardefinition".into(),
        kennung: s.b.version.kennung.clone(),
        gueltig_ab: s.b.version.gueltig_ab,
        quelle_url: s.b.version.quelle_url.clone(),
        abgerufen_am: s.b.version.abgerufen_am,
        verifikation: s.b.version.verifikation.clone(),
    }];
    let rows: Vec<(String, String, NaiveDate, String, NaiveDate, Value)> = sqlx::query_as(
        "select r.art, r.kennung, r.gueltig_ab, r.quelle_url, r.abgerufen_am, r.verifikation from regelwerk_version r
         where (r.art = 'steuerschluessel' and r.gueltig_ab in (select distinct steuerschluessel_ab from buchungszeile where buchung_id = any($1)))
            or (r.art = 'kontenrahmen' and (r.kennung, r.gueltig_ab) in (select kontenrahmen, kontenrahmen_ab from kontenplan))
         order by r.art, r.gueltig_ab",
    )
    .bind(s.b.zeilen.iter().map(|z| z.buchung_id).collect::<Vec<_>>())
    .fetch_all(ctx.db())
    .await?;
    regeln_used.extend(rows.into_iter().map(|r| RegelVersion {
        art: r.0,
        kennung: r.1,
        gueltig_ab: r.2,
        quelle_url: r.3,
        abgerufen_am: r.4,
        verifikation: r.5,
    }));
    // A payroll case only with "Sieht Lohn" (the filter of every read).
    let verborgen = decuma_mandant::richtlinie::lohn_verborgen(ctx).await?;
    let freigabe = match &s.freigabe {
        Some(f) => Some(Freigabe {
            freigabe_id: f.id,
            version: f.version,
            hash: hex::encode(&f.hash),
            zustand: s.freigabe_zustand.unwrap_or("verfallen").into(),
            von: f.actor.clone(),
            am: f.erstellt_am,
            ohne_vorgaenge: f
                .ohne_vorgaenge
                .iter()
                .copied()
                .filter(|v| !verborgen.contains_key(v))
                .collect(),
            uebermittlung: crate::uebermittlung(ctx, f.id).await?,
        }),
        None => None,
    };
    let n = s.gesendet.len();
    let versionen = s
        .gesendet
        .iter()
        .enumerate()
        .map(|(i, g)| Version {
            version: g.version,
            weg: g.weg.clone(),
            transferticket: g.transferticket.clone(),
            uebermittelt_am: g.uebermittelt_am,
            zustand: if i + 1 < n { "berichtigt" } else { "uebermittelt" }.into(),
            werte: g.werte.clone(),
            protokoll: g.protokoll.as_ref().map(hex::encode),
        })
        .collect();
    let abw = s
        .gesendet
        .last()
        .map(|g| abweichungen(def, &g.werte, &s.b.werte))
        .unwrap_or_default();
    let mut hinweise = hinweise_von(s, &bank);
    let unpaid_sections = if s.bereits_uebermittelt() {
        vec![]
    } else {
        decuma_buchhaltung::zahlung::unpaid_sections(ctx, s.z.bis).await?
    };
    if !unpaid_sections.is_empty() {
        let n = unpaid_sections.len();
        hinweise.push(hinweis(
            "unpaid_sections",
            tx(
                s.sp,
                format!("{n} {} for a supply that ends after this period {} not recorded as paid. Paid in this period? Then link the bank line: the paid part counts in this period.", plural(n, "invoice", "invoices"), plural(n, "is", "are")),
                format!("{n} {} über eine Leistung, die nach diesem Zeitraum endet, {} nicht als bezahlt erfasst. In diesem Zeitraum bezahlt? Dann ordne den Bankumsatz zu: Der gezahlte Teil zählt in diesem Zeitraum.", plural(n, "Rechnung", "Rechnungen"), plural(n, "ist", "sind")),
            ),
        ));
    }
    let follows = if s.bereits_uebermittelt() {
        vec![]
    } else {
        decuma_buchhaltung::anzahlung::follows_open(ctx, s.z.bis).await?
    };
    if !follows.is_empty() {
        let names = follows
            .iter()
            .map(|f| {
                format!("{} {}", f.payee.as_deref().unwrap_or_default(), s.sp.eur(f.betrag))
                    .trim()
                    .to_string()
            })
            .collect::<Vec<_>>()
            .join(", ");
        hinweise.push(hinweis(
            "invoices_to_follow",
            tx(
                s.sp,
                format!("Paid without Vorsteuer, the invoice follows: {names}. Is an invoice here? Then capture it into its case."),
                format!("Ohne Vorsteuer gebucht, die Rechnung folgt: {names}. Ist eine Rechnung da? Dann erfasse sie in ihrem Vorgang."),
            ),
        ));
    }
    let days_by_answer = decuma_buchhaltung::reading::days_by_answer(ctx, s.z.von, s.z.bis).await?;
    if !days_by_answer.is_empty() {
        let n: Vec<String> = days_by_answer.iter().map(|b| b.beleg_number.to_string()).collect();
        let n = n.join(", ");
        hinweise.push(hinweis(
            "days_by_answer",
            tx(
                s.sp,
                format!("The time of the supply comes from an earlier answer for the issuer (Beleg {n}). If it was another one, correct it at the Beleg."),
                format!("Der Leistungszeitpunkt stammt aus einer früheren Antwort zum Aussteller (Beleg {n}). War es ein anderer, korrigiere ihn am Beleg."),
            ),
        ));
    }
    let tax_by_sum = crate::formular::tax_by_sum(&s.b.ergebnis);
    if !tax_by_sum.is_empty() {
        let each = |sp: Sprache| {
            tax_by_sum
                .iter()
                .map(|x| {
                    tx(
                        sp,
                        format!(
                            "Kennzahl {}: booked {}, declared {}",
                            x.kennzahl,
                            sp.eur(x.booked),
                            sp.eur(x.declared)
                        ),
                        format!(
                            "Kennzahl {}: gebucht {}, gemeldet {}",
                            x.kennzahl,
                            sp.eur(x.booked),
                            sp.eur(x.declared)
                        ),
                    )
                })
                .collect::<Vec<_>>()
                .join("; ")
        };
        let l = each(s.sp);
        hinweise.push(hinweis(
            "tax_by_sum",
            tx(
                s.sp,
                format!("{l}. The tax is computed from the sum of the bases of the period, not from each rounded Beleg (§ 16 Abs. 1, § 18 Abs. 1 UStG). Nothing needs to be booked or corrected for it."),
                format!("{l}. Die Steuer wird aus der Summe der Bemessungsgrundlagen des Zeitraums berechnet, nicht aus den je Beleg gerundeten Beträgen (§ 16 Abs. 1, § 18 Abs. 1 UStG). Deswegen ist nichts zu buchen oder zu berichtigen."),
            ),
        ));
    }
    let wege = wege_der(ctx, MELDUNGSART).await?;
    for (code, en, de) in crate::eric::notices(ctx, MELDUNGSART, &s.meldung, s.z.von, s.z.bis).await? {
        hinweise.push(hinweis(code, tx(s.sp, en, de)));
    }
    Ok(Meldung {
        meldung: s.meldung.clone(),
        meldungsart: MELDUNGSART.into(),
        bezeichnung: bezeichnung(&s.z, s.sp),
        zeitraum: ZeitraumAusgabe {
            von: s.z.von,
            bis: s.z.bis,
            art: if s.z.von.month() == s.z.bis.month() {
                "monat"
            } else {
                "quartal"
            }
            .into(),
        },
        besteuerungsart: if s.status.ist { "ist" } else { "soll" }.into(),
        voranmeldungszeitraum: s.vaz,
        kleinunternehmer: s.status.kleinunternehmer,
        steuernummer: s.steuernummer.clone(),
        zustand: s.zustand().into(),
        version: s.nummer,
        berichtigte_anmeldung: s.nummer > 1,
        ergebnis,
        kennzahlen,
        pruefungen: s.b.ergebnis.pruefungen.clone(),
        stand: s.b.stand.clone(),
        stand_hash: hex::encode(&s.b.hash),
        formular: formular(&s.b.version, def),
        regeln: regeln_used,
        freigabe_fehlt: freigabe_fehlt(s, &offen, &bank, lohn),
        naechster_schritt: naechster_schritt(s, &offen, &bank, lohn),
        offene_vorgaenge: offen,
        offene_bankumsaetze: bank,
        unpaid_sections,
        days_by_answer,
        tax_by_sum,
        freigabe,
        versionen,
        abweichungen: abw,
        organkreis: s.organkreis.clone(),
        wege,
        frist: s.frist.clone(),
        ohne_buchungen: s.b.zeilen.is_empty(),
        hinweise,
    })
}

#[derive(Deserialize, schemars::JsonSchema)]
#[schemars(rename = "MeldungPayload")]
#[serde(deny_unknown_fields)]
pub struct MeldungPayload {
    /// ustva-2026-12 or ustva-2026-Q4.
    pub meldung: String,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FilingGetPayload {
    /// ustva-2026-12 or ustva-2026-Q4.
    pub meldung: String,
    /// Only the Kennzahlen with a value (exact or reported); the hash and the checks still cover all.
    #[serde(default)]
    pub only_nonzero: bool,
}

/// Query: one Meldung, computed now.
pub struct Lesen;

impl Command for Lesen {
    const NAME: &'static str = "filing.get";
    const DESCRIPTION: &'static str = "One Umsatzsteuer-Voranmeldung computed from the Journal now: every Kennzahl with exact and reported value and the Buchungen behind it, checks, hash of the Meldungsstand, state, Freigabe, transmitted versions and the next step.";
    const KIND: Kind = Kind::Query;
    type Payload = FilingGetPayload;
    type Output = Meldung;
    async fn handle(p: FilingGetPayload, ctx: &mut Ctx) -> Result<Meldung, Error> {
        let s = stand(ctx, &p.meldung).await?;
        let mut m = meldung_ausgeben(ctx, &s).await?;
        if p.only_nonzero {
            m.kennzahlen.retain(|k| !k.exakt.is_zero() || !k.gemeldet.is_zero());
        }
        Ok(m)
    }
}

// ---------- list ----------

#[derive(Serialize, schemars::JsonSchema)]
pub struct Meldungszeile {
    pub meldung: String,
    #[serde(rename = "name")]
    pub bezeichnung: String,
    #[serde(rename = "year")]
    pub jahr: String,
    pub von: NaiveDate,
    pub bis: NaiveDate,
    #[serde(rename = "state")]
    pub zustand: String,
    pub version: i32,
    #[serde(rename = "amount")]
    pub betrag: Betrag,
    pub frist: Option<Frist>,
    pub transferticket: Option<String>,
    #[serde(rename = "transmitted_on")]
    pub uebermittelt_am: Option<NaiveDate>,
    #[serde(rename = "action")]
    pub aktion: Schritt,
    /// The Hinweise of the Voranmeldung, for attention.list (not part of the list's answer).
    #[serde(skip)]
    pub hinweise: Vec<Hinweis>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct MeldungsListe {
    #[serde(flatten)]
    pub liste: ListeT<Meldungszeile>,
    #[serde(rename = "next_step")]
    pub naechster_schritt: Schritt,
}

const MELDUNGEN: Spalten = Spalten {
    text: &["name"],
    datum: Some("bis"),
    kategorien: &["year", "state"],
    sortierbar: &["bis", "amount"],
    csv: Some(&[
        "meldung",
        "name",
        "von",
        "bis",
        "state",
        "version",
        "amount",
        "transferticket",
        "transmitted_on",
    ]),
};

/// Query: every Meldung of the Mandant.
/// Tax that a Meldung makes due, as every reader of tax payments sees it (Liquidität): the
/// Voranmeldungen here; the Lohnsteuer comes from the payroll items (`decuma_lohn::zahlung::offene_posten`).
#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct Steuerzahlung {
    pub meldung: String,
    #[serde(rename = "name")]
    pub bezeichnung: String,
    /// The day the payment is due (the Frist of the payment).
    #[serde(rename = "due_on")]
    pub faellig_am: NaiveDate,
    #[serde(rename = "amount")]
    pub betrag: Betrag,
    /// Whether it was paid. Payments of tax are not recorded yet (issue #134 fills this here);
    /// until then every amount is unpaid.
    #[serde(rename = "paid")]
    pub bezahlt: bool,
}

/// The tax to pay that falls due from `von` to `bis` (Kennzahl 83 above zero), with whether it
/// was paid.
pub async fn steuerzahlungen(ctx: &mut Ctx, von: NaiveDate, bis: NaiveDate) -> Result<Vec<Steuerzahlung>, Error> {
    let ml = <Liste as Command>::handle(Listenabfrage::default(), ctx).await?;
    Ok(ml
        .liste
        .zeilen
        .into_iter()
        .filter_map(|m| {
            let z = m.frist.as_ref()?.zahlung_bis?;
            (m.betrag > Betrag::ZERO && z >= von && z <= bis).then(|| Steuerzahlung {
                faellig_am: z,
                betrag: m.betrag,
                bezeichnung: m.bezeichnung.clone(),
                meldung: m.meldung.clone(),
                bezahlt: false,
            })
        })
        .collect())
}

/// A Voranmeldung of a period inside a year, as the year-end check reads it: Kennzahl 83 of the last
/// transmitted version (none when not transmitted), Kennzahl 83 by today's books, the day its
/// payment is due.
#[derive(Clone, Debug)]
pub struct ImJahr {
    pub meldung: String,
    pub bezeichnung: String,
    pub uebermittelt: Option<Betrag>,
    pub heute: Betrag,
    pub faellig: Option<NaiveDate>,
}

/// Every Voranmeldung whose period lies from `von` to `bis`: the Meldungen of `filing.list`, but
/// only the state of those periods is computed (a year-end reads it, #226).
pub async fn im_jahr(ctx: &mut Ctx, von: NaiveDate, bis: NaiveDate) -> Result<Vec<ImJahr>, Error> {
    let v = Verlauf::laden(ctx).await?;
    let mut out = vec![];
    for m in namen(ctx, &v).await? {
        let jahr = m
            .strip_prefix("ustva-")
            .and_then(|k| k.get(..4))
            .and_then(|j| j.parse::<i32>().ok());
        if jahr.is_some_and(|j| j < von.year() || j > bis.year()) {
            continue;
        }
        let s = match stand(ctx, &m).await {
            Ok(s) => s,
            Err(e) if e.code == Code::Validation => continue,
            Err(e) => return Err(e),
        };
        if s.z.von < von || s.z.bis > bis {
            continue;
        }
        out.push(ImJahr {
            uebermittelt: s
                .gesendet
                .last()
                .map(|g| g.werte.get("83").and_then(|x| x.parse().ok()).unwrap_or_default()),
            heute: s.zahllast(),
            faellig: s.frist.as_ref().and_then(|f| f.zahlung_bis),
            bezeichnung: bezeichnung(&s.z, s.sp),
            meldung: m,
        });
    }
    Ok(out)
}

/// The Voranmeldungen of the Mandant: every period with a Voranmeldungszeitraum up to the one
/// containing today, and every other one released or transmitted.
async fn namen(ctx: &mut Ctx, v: &Verlauf) -> Result<Vec<String>, Error> {
    let heute = ctx.heute();
    let mut namen: Vec<String> = Vec::new();
    if let Some(erstes) = v.erstes("voranmeldungszeitraum") {
        for jahr in erstes.year()..=heute.year() {
            for z in zeitraeume(v, jahr) {
                if z.von <= heute && crate::definition(ctx, z.von).await.is_ok() {
                    namen.push(name(&z));
                }
            }
        }
    }
    let weitere: Vec<String> =
        // Only Voranmeldungen: the tables hold every Meldungsart of Filing 1 (ADR 0037).
        sqlx::query_scalar(
            "select meldung from meldung_freigabe where meldung like 'ustva-%'
             union select meldung from uebermittlung where meldungsart = $1",
        )
        .bind(crate::MELDUNGSART)
        .fetch_all(ctx.db())
        .await?;
    for m in weitere {
        if !namen.contains(&m) && crate::zeitraum_der_meldung(ctx, v, &m).await.is_ok() {
            namen.push(m);
        }
    }
    Ok(namen)
}

pub struct Liste;

impl Command for Liste {
    const NAME: &'static str = "filing.list";
    const DESCRIPTION: &'static str = "Every Umsatzsteuer-Voranmeldung of the Mandant, from the first period with a Voranmeldungszeitraum to the one containing today, and every Zusammenfassende Meldung of those years, with state, amount, Frist and one action; plus the most important next step.";
    const KIND: Kind = Kind::Query;
    const COLUMNS: Option<&'static decuma_commands::liste::Spalten> = Some(&MELDUNGEN);
    type Payload = Listenabfrage;
    type Output = MeldungsListe;
    async fn handle(p: Listenabfrage, ctx: &mut Ctx) -> Result<MeldungsListe, Error> {
        let v = Verlauf::laden(ctx).await?;
        let heute = ctx.heute();
        let namen = namen(ctx, &v).await?;
        let mut zeilen = Vec::new();
        for m in namen {
            let s = match stand(ctx, &m).await {
                Ok(s) => s,
                // A Kleinunternehmer period without tax to declare has no Meldung.
                Err(e) if e.code == Code::Validation => continue,
                Err(e) => return Err(e),
            };
            let (offen, bank, lohn) = offenes(ctx, &s.z, s.status.ist).await?;
            let g = s.gesendet.last();
            let betrag = match (s.bereits_uebermittelt(), g) {
                (true, Some(g)) => g.werte.get("83").and_then(|x| x.parse().ok()).unwrap_or_default(),
                _ => s.zahllast(),
            };
            zeilen.push(Meldungszeile {
                bezeichnung: bezeichnung(&s.z, s.sp),
                jahr: s.z.von.year().to_string(),
                von: s.z.von,
                bis: s.z.bis,
                zustand: s.zustand().into(),
                version: s.nummer,
                betrag,
                frist: s.frist.clone(),
                transferticket: g.and_then(|g| g.transferticket.clone()),
                uebermittelt_am: g.map(|g| g.uebermittelt_am),
                aktion: naechster_schritt(&s, &offen, &bank, lohn),
                hinweise: hinweise_von(&s, &bank),
                meldung: m,
            });
        }
        let von = v.erstes("voranmeldungszeitraum").map_or(heute.year(), |d| d.year());
        zeilen.extend(crate::zm::liste(ctx, von).await?);
        zeilen.sort_by_key(|z| std::cmp::Reverse(z.bis));
        // The most important step: the oldest Meldung that is not done.
        let naechster_schritt = zeilen
            .iter()
            .rev()
            .find(|z| !matches!(z.zustand.as_str(), "uebermittelt" | "entfaellt"))
            .map(|z| {
                let mut s = z.aktion.clone();
                s.text = format!("{}: {}", z.bezeichnung, s.text);
                s.href = s.href.or_else(|| Some(route(&z.meldung)));
                s
            })
            .unwrap_or_else(|| {
                schritt(
                    "keiner",
                    tx(
                        ctx.sprache,
                        "Every Meldung is transmitted.",
                        "Alle Meldungen sind übermittelt.",
                    ),
                    None,
                )
            });
        Ok(MeldungsListe {
            liste: p.anwenden(zeilen, &MELDUNGEN)?,
            naechster_schritt,
        })
    }
}

// ---------- input sheet ----------

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "MeldungBlattzeile")]
pub struct Blattzeile {
    pub zeile: u32,
    pub kennzahl: Option<String>,
    pub label: String,
    #[serde(rename = "name")]
    pub bezeichnung: String,
    pub wert: String,
    pub wert_roh: String,
    #[serde(rename = "kind")]
    pub art: String,
    // Internal: kb rundung-und-berechnung-voranmeldung.md, "Elektronischer Datensatz"
    /// Typed into the form: false for a field without a Kennzahl (the tax of lines 13, 14, 25, 26,
    /// lines 37, 45 and 48), which the record does not carry; shown as a Kontrollwert only.
    pub eingeben: bool,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct EingabeblattAusgabe {
    pub meldung: String,
    pub version: i32,
    pub hash: String,
    #[serde(rename = "release_id")]
    pub freigabe_id: Uuid,
    pub steuernummer: Option<String>,
    #[serde(rename = "period")]
    pub zeitraum: Value,
    pub berichtigte_anmeldung: bool,
    #[serde(rename = "outdated")]
    pub veraltet: bool,
    #[serde(rename = "rows")]
    pub zeilen: Vec<Blattzeile>,
}

/// A value as the form expects it: full euros without cents, else two decimals with a comma.
fn formatiert(einheit: &str, roh: &str) -> String {
    if einheit == "datum" {
        roh.parse::<NaiveDate>()
            .map(|d| d.format("%d.%m.%Y").to_string())
            .unwrap_or_else(|_| roh.into())
    } else if einheit == "cent" {
        roh.replace('.', ",")
    } else {
        roh.to_string()
    }
}

fn blatt(s: &Stand, f: &crate::FreigabeRow, veraltet: bool) -> Result<EingabeblattAusgabe, Error> {
    let werte: BTreeMap<String, String> = serde_json::from_value(f.stand["werte"].clone()).map_err(internal)?;
    let zeilen =
        s.b.def
            .felder
            .iter()
            .filter_map(|feld| {
                werte.get(&feld.schluessel).map(|roh| Blattzeile {
                    zeile: feld.zeile,
                    kennzahl: feld.kennzahl.clone(),
                    label: feld.label.clone(),
                    bezeichnung: feld.bezeichnung.clone(),
                    wert: formatiert(&feld.einheit, roh),
                    wert_roh: roh.clone(),
                    art: feld.art.clone(),
                    eingeben: feld.kennzahl.is_some(),
                })
            })
            .collect();
    Ok(EingabeblattAusgabe {
        meldung: s.meldung.clone(),
        version: f.version,
        hash: hex::encode(&f.hash),
        freigabe_id: f.id,
        steuernummer: f.stand["steuernummer"].as_str().map(str::to_string),
        zeitraum: json!({ "von": s.z.von, "bis": s.z.bis, "name": bezeichnung(&s.z, s.sp) }),
        berichtigte_anmeldung: f.version > 1,
        veraltet,
        zeilen,
    })
}

/// Query: the input sheet of the newest Freigabe.
pub struct Eingabeblatt;

impl Command for Eingabeblatt {
    const NAME: &'static str = "filing.input_sheet";
    const DESCRIPTION: &'static str = "The input sheet of the newest Freigabe of a Meldung, in the line order of the official form, with the hash it was released with; outdated when a value changed since.";
    const KIND: Kind = Kind::Query;
    type Payload = MeldungPayload;
    type Output = EingabeblattAusgabe;
    async fn handle(p: MeldungPayload, ctx: &mut Ctx) -> Result<EingabeblattAusgabe, Error> {
        let s = stand(ctx, &p.meldung).await?;
        let f = match &s.freigabe {
            Some(f) => f.clone(),
            None => crate::freigabe(ctx, &p.meldung, None).await?.ok_or_else(|| {
                conflict(
                    "this Meldung has no Freigabe; the input sheet is made only from a released Meldungsstand",
                    "Diese Meldung ist nicht freigegeben; das Eingabeblatt entsteht nur aus einem freigegebenen Stand.",
                    "Release the Meldung first.",
                    "erst freigeben",
                )
            })?,
        };
        let veraltet = f.hash != s.b.hash && !f.verbraucht;
        blatt(&s, &f, veraltet)
    }
}

pub struct DateiLesen;

impl Command for DateiLesen {
    const NAME: &'static str = "filing.file";
    const DESCRIPTION: &'static str = "The upload file of the released Umsatzsteuer-Voranmeldung for its form in Mein ELSTER. Refused for a Meldung that is not released and for a form year without a confirmed format.";
    const KIND: Kind = Kind::Query;
    type Payload = MeldungPayload;
    type Output = crate::zm::Upload;
    async fn handle(p: MeldungPayload, ctx: &mut Ctx) -> Result<crate::zm::Upload, Error> {
        let s = stand(ctx, &p.meldung).await?;
        crate::zm::upload(s.b.def.datei.as_ref(), s.freigabe_zustand == Some("gueltig"))
    }
}

// ---------- Formulardefinition ----------

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FormularPayload {
    pub meldungsart: String,
    #[serde(rename = "date")]
    pub datum: NaiveDate,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct FormularKennzahl {
    pub schluessel: String,
    pub kennzahl: Option<String>,
    pub zeile: u32,
    #[serde(rename = "kind")]
    pub art: String,
    #[serde(rename = "unit", alias = "einheit")]
    pub einheit: String,
    pub label: String,
    #[serde(rename = "name")]
    pub bezeichnung: String,
    pub quelle: Fundstelle,
    #[serde(rename = "notice")]
    pub hinweis: Option<String>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct NichtUnterstuetzt {
    pub kennzahl: String,
    #[serde(rename = "rows")]
    pub zeilen: String,
    #[serde(rename = "reason")]
    pub grund: Option<String>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct FormularAusgabe {
    #[serde(flatten)]
    pub formular: Formular,
    #[serde(rename = "valid_until")]
    pub gueltig_bis: Option<NaiveDate>,
    pub kennzahlen: Vec<FormularKennzahl>,
    pub nicht_unterstuetzt: Vec<NichtUnterstuetzt>,
}

/// Query: the Formulardefinition valid on a day, with the generated list of unsupported lines.
pub struct FormularLesen;

impl Command for FormularLesen {
    const NAME: &'static str = "form_definition.get";
    const DESCRIPTION: &'static str = "The Formulardefinition of a Meldungsart valid on a day: its fields with line, Kennzahl and source, the rounding parameters, and the lines of the official form it does not cover.";
    const KIND: Kind = Kind::Query;
    const SCOPE: Scope = Scope::Installation;
    const PUBLIC: bool = true;
    type Payload = FormularPayload;
    type Output = FormularAusgabe;
    async fn handle(p: FormularPayload, ctx: &mut Ctx) -> Result<FormularAusgabe, Error> {
        if p.meldungsart != MELDUNGSART {
            return Err(validation(
                format!(
                    "no Formulardefinition for {}; this build has {MELDUNGSART}",
                    p.meldungsart
                ),
                format!(
                    "Keine Formulardefinition für {}; vorhanden ist {MELDUNGSART}.",
                    p.meldungsart
                ),
            ));
        }
        let (v, d) = crate::definition(ctx, p.datum).await?;
        let gueltig_bis: Option<NaiveDate> = sqlx::query_scalar(
            "select gueltig_bis from regelwerk_version where art = 'formulardefinition' and kennung = $1 and gueltig_ab = $2",
        )
        .bind(&v.kennung)
        .bind(v.gueltig_ab)
        .fetch_one(ctx.db())
        .await?;
        Ok(FormularAusgabe {
            gueltig_bis,
            kennzahlen: d
                .felder
                .iter()
                .map(|f| FormularKennzahl {
                    schluessel: f.schluessel.clone(),
                    kennzahl: f.kennzahl.clone(),
                    zeile: f.zeile,
                    art: f.art.clone(),
                    einheit: f.einheit.clone(),
                    label: f.label.clone(),
                    bezeichnung: f.bezeichnung.clone(),
                    quelle: fundstelle(&f.fundstelle, &f.quelle, &v),
                    hinweis: f.hinweis.clone(),
                })
                .collect(),
            nicht_unterstuetzt: d
                .nicht_unterstuetzt()
                .into_iter()
                .map(|k| NichtUnterstuetzt {
                    kennzahl: k.kennzahl.clone(),
                    zeilen: k.zeilen.clone(),
                    grund: k.grund.clone(),
                })
                .collect(),
            formular: formular(&v, &d),
        })
    }
}

// ---------- Einstellungen ----------

#[derive(Serialize, schemars::JsonSchema)]
pub struct SvzZeile {
    #[serde(rename = "year")]
    pub jahr: i32,
    #[serde(rename = "amount")]
    pub betrag: Betrag,
    pub angemeldet_am: NaiveDate,
    pub abzug_in: String,
    #[serde(rename = "recorded_at")]
    pub erfasst_am: chrono::DateTime<chrono::Utc>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct AlterWert {
    pub meldung: String,
    pub version: i32,
    pub feld: String,
    pub damals: Value,
    #[serde(rename = "today")]
    pub heute: Value,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct EinstellungenAusgabe {
    pub voranmeldungszeitraum: Option<Voranmeldungszeitraum>,
    pub besteuerungsart: Option<String>,
    pub kleinunternehmer: Option<bool>,
    pub finanzamt: Option<String>,
    pub steuernummer: Option<String>,
    pub weg: String,
    /// offen, ja or nein.
    pub organkreis: String,
    /// "ja" from this day (null: from the beginning) to `organkreis_bis` (null: open-ended).
    pub organkreis_ab: Option<NaiveDate>,
    pub organkreis_bis: Option<NaiveDate>,
    pub sondervorauszahlungen: Vec<SvzZeile>,
    pub unter_altem_wert: Vec<AlterWert>,
    /// How the profit is determined today; null: not stated yet, asked with the proposal.
    pub gewinnermittlung: Option<decuma_mandant::mandant::Gewinnermittlung>,
    pub gewinnermittlung_vorschlag: Option<decuma_mandant::mandant::Gewinnermittlung>,
}

pub use decuma_commands::chain::Leer;

/// Query: Steuern > Einstellungen.
pub struct Einstellungen;

impl Command for Einstellungen {
    const NAME: &'static str = "tax.settings";
    const DESCRIPTION: &'static str = "The settings of Steuern: Voranmeldungszeitraum, Besteuerungsart, Finanzamt and Steuernummer, the Gewinnermittlung with its proposal, the way of transmission, the answer about the Organkreis, the Sondervorauszahlungen, and the transmitted Meldungen whose master data changed since.";
    const KIND: Kind = Kind::Query;
    type Payload = Leer;
    type Output = EinstellungenAusgabe;
    async fn handle(_: Leer, ctx: &mut Ctx) -> Result<EinstellungenAusgabe, Error> {
        let v = Verlauf::laden(ctx).await?;
        let heute = ctx.heute();
        let (finanzamt, steuernummer): (Option<String>, Option<String>) =
            sqlx::query_as("select finanzamt, steuernummer from mandant")
                .fetch_one(ctx.db())
                .await?;
        let svz: Vec<(i32, Betrag, NaiveDate, String, chrono::DateTime<chrono::Utc>)> = sqlx::query_as(
            "select jahr, betrag, angemeldet_am, abzug_in, erfasst_am from sondervorauszahlung order by jahr desc, erfasst_am desc",
        )
        .fetch_all(ctx.db())
        .await?;
        let rows: Vec<(String, i32, Value, NaiveDate)> = sqlx::query_as(
            "select u.meldung, u.version, u.stammdaten, u.von from uebermittelt t join uebermittlung u on u.id = t.uebermittlung_id where u.meldungsart = 'umsatzsteuer_voranmeldung' order by u.von, u.version",
        )
        .fetch_all(ctx.db())
        .await?;
        let mut alt = Vec::new();
        for (meldung, version, damals, von) in rows {
            for feld in ["voranmeldungszeitraum", "besteuerungsart"] {
                let jetzt = v.am::<Value>(feld, von).unwrap_or(Value::Null);
                if damals[feld] != jetzt {
                    alt.push(AlterWert {
                        meldung: meldung.clone(),
                        version,
                        feld: feld.into(),
                        damals: damals[feld].clone(),
                        heute: jetzt,
                    });
                }
            }
        }
        let o = crate::organkreis(ctx).await?;
        let gewinnermittlung = decuma_mandant::mandant::gewinnermittlung(ctx, heute).await?;
        let gewinnermittlung_vorschlag = decuma_mandant::mandant::gewinnermittlung_vorschlag(ctx).await?;
        Ok(EinstellungenAusgabe {
            gewinnermittlung,
            gewinnermittlung_vorschlag,
            voranmeldungszeitraum: v.vaz(heute),
            besteuerungsart: v.am("besteuerungsart", heute),
            kleinunternehmer: v.am("kleinunternehmer", heute),
            finanzamt,
            steuernummer,
            weg: "von_hand".into(),
            organkreis: o.antwort,
            organkreis_ab: o.ab,
            organkreis_bis: o.bis,
            sondervorauszahlungen: svz
                .into_iter()
                .map(|r| SvzZeile {
                    jahr: r.0,
                    betrag: r.1,
                    angemeldet_am: r.2,
                    abzug_in: r.3,
                    erfasst_am: r.4,
                })
                .collect(),
            unter_altem_wert: alt,
        })
    }
}

// ---------- Freigabe ----------

pub(crate) fn stammdaten(s: &Stand) -> Value {
    json!({ "voranmeldungszeitraum": s.vaz, "besteuerungsart": if s.status.ist { "ist" } else { "soll" } })
}

fn schon_uebermittelt() -> Error {
    conflict(
        "this version of the Meldung is already transmitted and its period festgeschrieben; only a Berichtigung follows",
        "Diese Version der Meldung ist schon übermittelt und ihr Zeitraum festgeschrieben; es folgt nur eine Berichtigung.",
        "Check and release the Berichtigung.",
        "Berichtigung prüfen und freigeben",
    )
}

#[derive(Deserialize, schemars::JsonSchema)]
#[schemars(rename = "MeldungFreigebenPayload")]
#[serde(deny_unknown_fields)]
pub struct FreigebenPayload {
    pub meldung: String,
    /// `stand_hash` of the Meldung the person saw.
    pub hash: String,
    /// `stand.werte` of the Meldung the person saw.
    pub werte: BTreeMap<String, String>,
    /// "Ich habe die Werte geprüft".
    #[serde(rename = "checked")]
    pub geprueft: bool,
    /// Every open Vorgang of the period the person releases without.
    #[serde(default)]
    #[serde(rename = "without_cases")]
    pub ohne_vorgaenge: Vec<Uuid>,
    /// Under Istversteuerung: every incoming Bankumsatz of the period without a link
    /// (`offene_bankumsaetze`) the person releases without, each with the reason.
    #[serde(default)]
    #[serde(rename = "without_bank_transactions")]
    pub ohne_bankumsaetze: Vec<OhneBankumsatz>,
}

#[derive(Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct OhneBankumsatz {
    #[serde(rename = "bank_transaction_id", alias = "umsatz_id")]
    pub umsatz_id: Uuid,
    /// Why it does not belong in this Meldung (for example: a loan, a transfer between own accounts).
    #[serde(rename = "reason")]
    pub grund: String,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "MeldungFreigegeben")]
pub struct Freigegeben {
    #[serde(rename = "release_id")]
    pub freigabe_id: Uuid,
    pub meldung: String,
    pub version: i32,
    pub hash: String,
}

/// The Freigabe: only the human Inhaber, for exactly the Meldungsstand computed in this
/// transaction.
pub struct Freigeben;

impl Command for Freigeben {
    const NAME: &'static str = "filing.release";
    const ZWEITER_FAKTOR: bool = true;
    const DESCRIPTION: &'static str = "Gives the Freigabe for exactly the Meldungsstand the person saw (its hash): human Inhaber only, for one Übermittlung; under the Mandant's standing approval (delegation.set_standing_approval) also an API-Schlüssel with the class filing, except for a Berichtigung unless the Inhaber set otherwise. Refused when the values changed, while open cases are not confirmed, without a Steuernummer or with a failed check.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::Filing);
    const HUMAN_INHABER_ONLY: bool = true;
    const STANDING_APPROVAL: bool = true;
    type Payload = FreigebenPayload;
    type Output = Freigegeben;
    async fn handle(p: FreigebenPayload, ctx: &mut Ctx) -> Result<Freigegeben, Error> {
        let s = stand(ctx, &p.meldung).await?;
        may_file(ctx, &s).await?;
        if s.bereits_uebermittelt() {
            return Err(schon_uebermittelt());
        }
        // The Bank showed a payment for this period filed elsewhere (tax_payment.reconcile): another
        // transmission would correct it (§ 153 AO).
        let filed_elsewhere = match s.meldung.strip_prefix("ustva-").filter(|_| s.gesendet.is_empty()) {
            Some(period) => sqlx::query_scalar(
                "select exists(select 1 from steuerzahlung where art = 'bank' and schluessel like 'bank-%' and right(schluessel, length($1)) = $1)",
            )
            .bind(period)
            .fetch_one(ctx.db())
            .await?,
            None => false,
        };
        // Released under the Mandant's standing approval (no person here, D-415): a Berichtigung of a
        // transmitted Meldung keeps the person's Freigabe unless the Inhaber set otherwise.
        let standing = !matches!(ctx.actor, decuma_commands::Actor::Human { .. });
        if standing
            && (!s.gesendet.is_empty() || filed_elsewhere)
            && decuma_mandant::delegation::settings(ctx.db())
                .await?
                .correction_keeps_release
        {
            return Err(Error::new(
                Code::NeedsHuman,
                format!("a Berichtigung keeps the person's Freigabe ({})", s.meldung),
            )
            .de("Eine Berichtigung gibt die Person selbst frei.")
            .next(format!(
                "The Inhaber gives the Freigabe in person on the Freigabe screen: #/steuern/{}/freigabe",
                s.meldung
            ))
            .next_de(format!(
                "Der Inhaber gibt die Freigabe selbst im Freigabe-Bildschirm: #/steuern/{}/freigabe",
                s.meldung
            )));
        }
        if p.hash != hex::encode(&s.b.hash) {
            let geaendert: Vec<String> =
                s.b.def
                    .felder
                    .iter()
                    .filter(|f| p.werte.get(&f.schluessel) != s.b.werte.get(&f.schluessel))
                    .map(|f| {
                        f.kennzahl
                            .clone()
                            .map_or(format!("Zeile {}", f.zeile), |k| format!("Kennzahl {k}"))
                    })
                    .collect();
            let liste = if geaendert.is_empty() {
                tx(ctx.sprache, "Steuernummer or version", "Steuernummer oder Version")
            } else {
                geaendert.join(", ")
            };
            return Err(conflict(
                format!("the Meldungsstand changed since it was shown: {liste}"),
                format!("Die Meldung hat sich geändert, seit sie angezeigt wurde: {liste}."),
                "Look at the Meldung again and release it again.",
                "Meldung neu ansehen und erneut freigeben",
            ));
        }
        let (offen, bank, lohn) = offenes(ctx, &s.z, s.status.ist).await?;
        if lohn {
            let (en, de) = LOHN_OFFEN;
            return Err(Error::new(Code::NotAllowed, en)
                .de(de)
                .next("Ask the Inhaber or a person with the right \"Sees payroll\".")
                .next_de("Bitte den Inhaber oder eine Person mit dem Recht „Sieht Lohn“."));
        }
        let fehlen: Vec<&OffenerVorgang> = offen
            .iter()
            .filter(|v| !p.ohne_vorgaenge.contains(&v.vorgang_id))
            .collect();
        if !fehlen.is_empty() {
            let namen = fehlen.iter().map(|v| v.zeile.clone()).collect::<Vec<_>>().join("; ");
            return Err(conflict(
                format!("open Vorgänge of the period are not confirmed: {namen}"),
                format!("Offene Vorgänge des Zeitraums sind nicht bestätigt: {namen}."),
                "Clear them first or confirm the Freigabe without these Vorgänge.",
                "erst klären oder ohne diese Vorgänge bestätigen",
            ));
        }
        let fehlen: Vec<&OffenerBankumsatz> = bank
            .iter()
            .filter(|b| {
                !p.ohne_bankumsaetze
                    .iter()
                    .any(|o| Some(o.umsatz_id) == b.umsatz_id && !o.grund.trim().is_empty())
            })
            .collect();
        if !fehlen.is_empty() {
            let namen = fehlen.iter().map(|b| b.zeile.clone()).collect::<Vec<_>>().join("; ");
            return Err(conflict(
                format!("unresolved Bankumsätze of the period are not confirmed with a reason: {namen}"),
                format!("Ungeklärte Bankumsätze des Zeitraums sind nicht mit Grund bestätigt: {namen}."),
                "Resolve them (bank_transaction.clarify, bank_transaction.assign) or release without them, each in ohne_bankumsaetze with umsatz_id and grund.",
                "erst klären oder ohne sie bestätigen, jeweils mit Grund",
            ));
        }
        if !p.geprueft {
            return Err(validation(
                "confirm that you checked the values (geprueft: true)",
                "Bestätige, dass du die Werte geprüft hast.",
            ));
        }
        let snapshot: BTreeMap<&str, Value> =
            s.b.ergebnis
                .werte
                .iter()
                .map(|w| {
                    let zeilen: Vec<Value> = w
                        .beitraege
                        .iter()
                        .map(|(i, b)| json!([s.b.zeilen[*i].buchung_id, s.b.zeilen[*i].pos, b]))
                        .collect();
                    (
                        w.feld.schluessel.as_str(),
                        json!({ "exakt": w.exakt, "gemeldet": w.gemeldet, "zeilen": zeilen }),
                    )
                })
                .collect();
        let id = Uuid::new_v4();
        let actor = serde_json::to_value(&ctx.actor).map_err(internal)?;
        sqlx::query(
            "insert into meldung_freigabe (mandant_id, id, meldung, version, hash, stand, werte, formular, formular_ab,
               stammdaten, ohne_vorgaenge, ohne_bankumsaetze, actor, erstellt_am)
             values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14)",
        )
        .bind(ctx.target.id())
        .bind(id)
        .bind(&s.meldung)
        .bind(s.nummer)
        .bind(&s.b.hash)
        .bind(&s.b.stand)
        .bind(sqlx::types::Json(&snapshot))
        .bind(&s.b.def.kennung)
        .bind(s.b.def.gueltig_ab)
        .bind(stammdaten(&s))
        .bind(&p.ohne_vorgaenge)
        .bind(sqlx::types::Json(&p.ohne_bankumsaetze))
        .bind(actor)
        .bind(ctx.now)
        .execute(ctx.db())
        .await?;
        // A Berichtigung has no Frist of its own: the period was filed, and a correction is due
        // without delay (§ 153 Abs. 1 AO), not late (kb umsatzsteuer/berichtigte-voranmeldung-und-153-ao.md).
        if let Some(f) = &s.frist
            && s.gesendet.is_empty()
            && f.lage != FristLage::Offen
        {
            let folge = f.folge.clone().unwrap_or_default();
            ctx.warn("frist_expired", &folge, &folge);
        }
        if standing {
            ctx.emit(
                "filing.released_under_standing_approval",
                json!({ "meldung": s.meldung, "version": s.nummer, "hash": p.hash, "values": s.b.werte, "release_id": id }),
            );
        }
        if filed_elsewhere {
            ctx.warn(
                "period_filed_elsewhere",
                "The Finanzamt already paid or collected for this period: a Voranmeldung was filed elsewhere. Transmitting this one would be a corrected Voranmeldung; record the first one as filed elsewhere (filing.record_external) if that is what it is.",
                "Für diesen Zeitraum hat das Finanzamt schon gezahlt oder eingezogen: Eine Voranmeldung wurde außerhalb abgegeben. Diese wäre eine berichtigte Voranmeldung; erfasse die erste als extern abgegeben, wenn das so ist.",
            );
        }
        Ok(Freigegeben {
            freigabe_id: id,
            meldung: s.meldung,
            version: s.nummer,
            hash: p.hash,
        })
    }
}

// ---------- Übermittlung ----------

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UebermittelnPayload {
    pub meldung: String,
    pub weg: String,
    /// A person confirms that she did not file it by hand, after the input sheet was opened.
    #[serde(default)]
    pub not_filed_by_hand: bool,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Uebermittelt {
    pub uebermittlung_id: Uuid,
    /// begonnen, angenommen or abgelehnt; on an electronic way also unknown (it may have left: a
    /// person resolves it) and test_accepted (nothing is filed).
    #[serde(rename = "state")]
    pub zustand: String,
    pub transferticket: Option<String>,
    #[serde(rename = "reason")]
    pub grund: Option<String>,
    /// None when only an earlier transmission was recorded.
    pub eingabeblatt: Option<EingabeblattAusgabe>,
}

/// What has to hold for the Freigabe and again for the Übermittlung: none of it changes a value, so
/// the hash alone does not see it.
async fn may_file(ctx: &mut Ctx, s: &Stand) -> Result<(), Error> {
    crate::umstieg::vor_dem_stichtag(ctx, s.z.bis).await?;
    match s.organkreis.as_str() {
        "offen" => {
            return Err(conflict(
                "the question whether the business belongs to an Organkreis is open",
                "Die Rückfrage ist offen: Gehört das Unternehmen zu einem Organkreis?",
                "Answer the question above the Meldung (organkreis.answer).",
                "Rückfrage über der Meldung beantworten",
            ));
        }
        "wechsel" => {
            return Err(conflict(
                s.organkreis_stand.wechsel_text(Sprache::En, &s.z),
                s.organkreis_stand.wechsel_text(Sprache::De, &s.z),
                "File this Meldung by hand in Mein ELSTER and record it as filed elsewhere (filing.record_external), or correct the dates (organkreis.answer).",
                "Meldung von Hand in Mein ELSTER abgeben und hier als extern abgegeben erfassen, oder die Daten des Organkreises korrigieren",
            ));
        }
        "ja" => {
            return Err(conflict(
                "the business belongs to an Organkreis: the Organträger files for the whole Organkreis (§ 2 Abs. 2 Nr. 2 UStG), which this product does not compute; no Freigabe here",
                "Das Unternehmen gehört zu einem Organkreis: der Organträger meldet für den ganzen Organkreis (§ 2 Abs. 2 Nr. 2 UStG), das rechnet das Produkt nicht; hier gibt es keine Freigabe.",
                "Change the answer if it was wrong; as the Organträger, file the whole Organkreis in Mein ELSTER.",
                "Antwort ändern, falls sie nicht stimmt; als Organträger den ganzen Organkreis in Mein ELSTER melden",
            ));
        }
        _ => {}
    }
    if s.steuernummer.is_none() {
        return Err(conflict(
            "the Mandant has no Steuernummer; a Meldung cannot be released without it",
            "Die Steuernummer fehlt; ohne sie gibt es keine Freigabe.",
            "Enter the Steuernummer in Konto > Unternehmen.",
            "Steuernummer in Konto > Unternehmen eintragen",
        ));
    }
    checks_pass(s)
}

/// The checks hold the Freigabe, and the Übermittlung of a Freigabe given before one opened: an open
/// question changes no value, so the hash alone does not see it.
fn checks_pass(s: &Stand) -> Result<(), Error> {
    let Some(pr) = s.b.ergebnis.pruefungen.iter().find(|x| !x.ok) else {
        return Ok(());
    };
    // These ask for a fact, not for a Buchung behind a value.
    if pr.payment_provider.is_some() {
        return Err(conflict(
            pr.text.clone(),
            pr.text.clone(),
            "Give what the check asks for, then go on.",
            "Das Verlangte angeben, dann weiter",
        ));
    }
    Err(conflict(
        format!("a check of the Formulardefinition fails: {}", pr.text),
        format!("Eine Prüfung der Formulardefinition schlägt fehl: {}", pr.text),
        "Correct the Buchungen behind the Kennzahl, then release.",
        "Buchungen hinter der Kennzahl korrigieren, dann freigeben",
    ))
}

/// The Freigabe an Übermittlung acts on, valid for the values.
fn valid_release(s: &Stand) -> Result<crate::FreigabeRow, Error> {
    let f = match (&s.freigabe, s.freigabe_zustand) {
        (Some(f), Some("gueltig")) => f.clone(),
        (Some(_), Some("verfallen")) => return Err(verfallen()),
        _ => {
            return Err(conflict(
                "this Meldung has no valid Freigabe",
                "Diese Meldung hat keine gültige Freigabe.",
                "Release the Meldung first.",
                "erst freigeben",
            ));
        }
    };
    Ok(f)
}

fn verfallen() -> Error {
    conflict(
        "a value changed since the Freigabe; the Freigabe verfiel and the input sheet is outdated",
        "Ein Wert hat sich seit der Freigabe geändert; die Freigabe ist verfallen und das Eingabeblatt veraltet.",
        "Release again and use the new input sheet.",
        "erneut freigeben, neues Eingabeblatt verwenden",
    )
}

/// The layer above the port: the Freigabe check, the record of Transferticket and protocol and the
/// change to übermittelt are the same for every way. `angenommen`: the Transferticket, empty for one
/// recorded as filed outside without it (`grund` then names the evidence).
#[allow(clippy::too_many_arguments)]
async fn ergebnis_speichern(
    ctx: &mut Ctx,
    s: &Stand,
    uebermittlung_id: Uuid,
    angenommen: Option<&str>,
    grund: Option<&str>,
    protokoll: Option<&Value>,
    datei: Option<Vec<u8>>,
    am: NaiveDate,
) -> Result<(), Error> {
    let actor = serde_json::to_value(&ctx.actor).map_err(internal)?;
    sqlx::query(
        "insert into uebermittlung_ergebnis (mandant_id, uebermittlung_id, ergebnis, transferticket, grund, uebermittelt_am,
           protokoll, protokoll_datei, actor, erfasst_am) values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
    )
    .bind(ctx.target.id())
    .bind(uebermittlung_id)
    .bind(if angenommen.is_some() { "angenommen" } else { "abgelehnt" })
    .bind(angenommen.filter(|t| !t.is_empty()))
    .bind(grund)
    .bind(angenommen.map(|_| am))
    .bind(protokoll)
    .bind(datei)
    .bind(actor)
    .bind(ctx.now)
    .execute(ctx.db())
    .await?;
    ctx.emit(
        "transmission.result",
        serde_json::json!({ "meldung": s.meldung, "version": s.nummer, "uebermittlung_id": uebermittlung_id,
            "ergebnis": if angenommen.is_some() { "angenommen" } else { "abgelehnt" }, "transferticket": angenommen.filter(|t| !t.is_empty()) }),
    );
    if angenommen.is_some() {
        let r = sqlx::query(
            "insert into uebermittelt (mandant_id, meldung, version, uebermittlung_id) values ($1, $2, $3, $4)",
        )
        .bind(ctx.target.id())
        .bind(&s.meldung)
        .bind(s.nummer)
        .bind(uebermittlung_id)
        .execute(ctx.db())
        .await;
        if let Err(sqlx::Error::Database(e)) = &r
            && e.is_unique_violation()
        {
            return Err(schon_uebermittelt());
        }
        r?;
    }
    Ok(())
}

async fn uebermittlung_anlegen(
    ctx: &mut Ctx,
    s: &Stand,
    freigabe: Option<Uuid>,
    weg: &str,
    stand: &Value,
    hash: &[u8],
    protokoll: Option<&Value>,
) -> Result<Uuid, Error> {
    let id = Uuid::new_v4();
    let actor = serde_json::to_value(&ctx.actor).map_err(internal)?;
    sqlx::query(
        "insert into uebermittlung (mandant_id, id, meldung, meldungsart, von, bis, version, freigabe_id, weg, hash, stand,
           stammdaten, protokoll, actor, begonnen_am) values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15)",
    )
    .bind(ctx.target.id())
    .bind(id)
    .bind(&s.meldung)
    .bind(MELDUNGSART)
    .bind(s.z.von)
    .bind(s.z.bis)
    .bind(s.nummer)
    .bind(freigabe)
    .bind(weg)
    .bind(hash)
    .bind(stand)
    .bind(stammdaten(s))
    .bind(protokoll)
    .bind(actor)
    .bind(ctx.now)
    .execute(ctx.db())
    .await?;
    Ok(id)
}

/// Starts the Übermittlung of the released Meldungsstand on a way: by hand it renders the input
/// sheet, the person files in the portal, and the Übermittlung waits for the Transferticket.
pub struct Uebermitteln;

impl Command for Uebermitteln {
    const NAME: &'static str = "filing.transmit";
    const DESCRIPTION: &'static str = "Starts the Übermittlung of the released Meldungsstand on the chosen way. On the way by hand this renders the input sheet; the person files it in Mein ELSTER, and the Übermittlung waits for the Transferticket.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::Filing);
    type Payload = UebermittelnPayload;
    type Output = Uebermittelt;
    async fn handle(p: UebermittelnPayload, ctx: &mut Ctx) -> Result<Uebermittelt, Error> {
        // First, from the stored Freigabe: the Meldung may no longer exist as it was sent.
        if let Some(done) = crate::eric::settle(ctx, MELDUNGSART, &p.meldung).await? {
            return Ok(Uebermittelt {
                uebermittlung_id: done.id,
                zustand: done.state.into(),
                transferticket: done.transferticket,
                grund: done.reason,
                eingabeblatt: None,
            });
        }
        let s = stand(ctx, &p.meldung).await?;
        crate::eric::nothing_open(ctx, MELDUNGSART, &s.meldung, s.z.von, s.z.bis, None).await?;
        let weg = wege(ctx)
            .into_iter()
            .find(|w| w.name() == p.weg && w.meldungsarten().contains(&MELDUNGSART))
            .ok_or_else(|| {
                validation(
                    format!("no way {} for this Meldung; this installation offers von_hand", p.weg),
                    format!(
                        "Den Weg {} gibt es für diese Meldung nicht; angeboten wird von_hand.",
                        p.weg
                    ),
                )
            })?;
        if s.bereits_uebermittelt() {
            return Err(schon_uebermittelt());
        }
        let f = valid_release(&s)?;
        let eingabeblatt = blatt(&s, &f, false)?;
        let blatt_json = serde_json::to_value(&eingabeblatt).map_err(internal)?;
        may_file(ctx, &s).await?;
        if let Some(mode) = weg.electronic() {
            let heute = ctx.heute();
            crate::elster::form_year(&s.b.def, &f.stand)?;
            crate::elster::declarant_fits(&f.stand, false)?;
            let datensatz = crate::elster::ustva(&s.b.def, &f.stand, heute, mode).map_err(crate::eric::no_data_set)?;
            let done = crate::eric::transmit(
                ctx,
                weg,
                crate::eric::Job {
                    meldung: s.meldung.clone(),
                    meldungsart: MELDUNGSART,
                    von: s.z.von,
                    bis: s.z.bis,
                    version: f.version,
                    freigabe_id: f.id,
                    released_by: f.actor.clone(),
                    hash: f.hash.clone(),
                    stand: f.stand.clone(),
                    stammdaten: stammdaten(&s),
                    eingabeblatt: blatt_json,
                    datensatz,
                    not_filed_by_hand: p.not_filed_by_hand,
                },
            )
            .await?;
            return Ok(Uebermittelt {
                uebermittlung_id: done.id,
                zustand: done.state.into(),
                transferticket: done.transferticket,
                grund: done.reason,
                eingabeblatt: Some(eingabeblatt),
            });
        }
        let auftrag = Auftrag {
            stand: &f.stand,
            eingabeblatt: &blatt_json,
            datensatz: None,
            zertifikat: None,
        };
        weg.pruefen(auftrag).await.map_err(|g| {
            conflict(
                format!("the way refuses the Meldungsstand: {g}"),
                format!("Der Weg lehnt den Stand ab: {g}"),
                "Correct the Meldung and release again.",
                "Meldung korrigieren und erneut freigeben",
            )
        })?;
        let sendung = weg.senden(auftrag).await;
        let protokoll = match &sendung {
            Sendung::Begonnen { protokoll }
            | Sendung::Angenommen { protokoll, .. }
            | Sendung::Abgelehnt { protokoll, .. }
            | Sendung::Unklar { protokoll, .. } => protokoll.clone(),
        };
        let id = uebermittlung_anlegen(ctx, &s, Some(f.id), weg.name(), &f.stand, &f.hash, Some(&protokoll)).await?;
        let heute = ctx.heute();
        let (zustand, ticket, grund) = match sendung {
            Sendung::Begonnen { .. } => ("begonnen", None, None),
            // Begun and open: the person enters the Transferticket once she knows it arrived.
            Sendung::Unklar { grund, .. } => ("begonnen", None, Some(grund)),
            Sendung::Angenommen {
                transferticket, datei, ..
            } => {
                ergebnis_speichern(ctx, &s, id, Some(&transferticket), None, Some(&protokoll), datei, heute).await?;
                ("angenommen", Some(transferticket), None)
            }
            Sendung::Abgelehnt { grund, .. } => {
                ergebnis_speichern(ctx, &s, id, None, Some(&grund), Some(&protokoll), None, heute).await?;
                ("abgelehnt", None, Some(grund))
            }
        };
        Ok(Uebermittelt {
            uebermittlung_id: id,
            zustand: zustand.into(),
            transferticket: ticket,
            grund,
            eingabeblatt: Some(eingabeblatt),
        })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[schemars(rename = "MeldungVermerkenPayload")]
#[serde(deny_unknown_fields)]
pub struct VermerkenPayload {
    pub meldung: String,
    pub transferticket: String,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "MeldungVermerkt")]
pub struct Vermerkt {
    pub uebermittlung_id: Uuid,
    #[serde(rename = "state")]
    pub zustand: String,
    pub transferticket: String,
    #[serde(rename = "transmitted_on")]
    pub uebermittelt_am: NaiveDate,
}

/// "Als übermittelt vermerken": the Transferticket of the by-hand way.
pub struct Vermerken;

impl Command for Vermerken {
    const NAME: &'static str = "filing.mark_as_transmitted";
    const DESCRIPTION: &'static str = "Records the Transferticket of a Meldung typed into Mein ELSTER: the Übermittlung is angenommen, the Freigabe used up and the period festgeschrieben. Refused when a value changed since the Freigabe.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::Filing);
    type Payload = VermerkenPayload;
    type Output = Vermerkt;
    async fn handle(p: VermerkenPayload, ctx: &mut Ctx) -> Result<Vermerkt, Error> {
        let ticket = p.transferticket.trim().to_string();
        if ticket.is_empty() {
            return Err(
                validation("the Transferticket is empty", "Das Transferticket ist leer.")
                    .next("Copy the Transferticket from the confirmation of Mein ELSTER.")
                    .next_de("Kopiere das Transferticket aus der Bestätigung von Mein ELSTER."),
            );
        }
        let s = stand(ctx, &p.meldung).await?;
        if s.bereits_uebermittelt() {
            return Err(schon_uebermittelt());
        }
        crate::eric::nothing_open(ctx, MELDUNGSART, &s.meldung, s.z.von, s.z.bis, None).await?;
        let f = valid_release(&s)?;
        // The return is sent by then: its ticket is a fact and is recorded.
        if let Err(e) = checks_pass(&s) {
            ctx.warn(
                "check_open_since",
                &format!("Recorded. A check opened since the Freigabe: {} Settle it; a value that changes by it is corrected with a Berichtigung.", e.message),
                &format!("Vermerkt. Seit der Freigabe ist eine Prüfung offen: {} Kläre sie; ändert sich dadurch ein Wert, berichtigst du die Meldung.", e.message_de.clone().unwrap_or_default()),
            );
        }
        let u = crate::uebermittlung(ctx, f.id)
            .await?
            .filter(|u| u.zustand == "begonnen")
            .ok_or_else(|| {
                conflict(
                    "no Übermittlung was begun for this Freigabe",
                    "Für diese Freigabe wurde keine Übermittlung begonnen.",
                    "Open the input sheet first (filing.transmit).",
                    "Eingabeblatt öffnen",
                )
            })?;
        let heute = ctx.heute();
        ergebnis_speichern(ctx, &s, u.uebermittlung_id, Some(&ticket), None, None, None, heute).await?;
        Ok(Vermerkt {
            uebermittlung_id: u.uebermittlung_id,
            zustand: "angenommen".into(),
            transferticket: ticket,
            uebermittelt_am: heute,
        })
    }
}

// ---------- extern abgegeben ----------

#[derive(Deserialize, schemars::JsonSchema)]
#[schemars(rename = "MeldungExternPayload")]
#[serde(deny_unknown_fields)]
pub struct ExternPayload {
    pub meldung: String,
    #[serde(rename = "transmitted_on")]
    pub uebermittelt_am: NaiveDate,
    /// The Transferticket; without it `evidence` is needed.
    #[serde(default)]
    pub transferticket: String,
    /// Without a Transferticket: what shows the filing and its values (the copy of the filing, the
    /// adviser's report, a statement of the Finanzamt).
    #[serde(default)]
    pub evidence: String,
    /// Kennzahl to value as transmitted: full euros for a Bemessungsgrundlage, cents otherwise.
    pub werte: BTreeMap<String, String>,
    /// SHA-256 hex of the portal's protocol stored through POST /v1/files.
    #[serde(default)]
    #[serde(rename = "log")]
    pub protokoll: Option<String>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Extern {
    pub meldung: String,
    pub version: i32,
    pub uebermittlung_id: Uuid,
    #[serde(rename = "deviations")]
    pub abweichungen: Vec<Abweichung>,
}

/// Records a Meldung filed before or outside the product.
pub struct ExternErfassen;

impl Command for ExternErfassen {
    const NAME: &'static str = "filing.record_external";
    const DESCRIPTION: &'static str = "Records a Voranmeldung filed outside the product (extern abgegeben): date, Transferticket (or, without it, the evidence of the filing), the transmitted Kennzahlen and optionally the portal's protocol. The period is festgeschrieben; the values are a record and never used as computed values.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::Filing);
    type Payload = ExternPayload;
    type Output = Extern;
    async fn handle(p: ExternPayload, ctx: &mut Ctx) -> Result<Extern, Error> {
        let ticket = p.transferticket.trim().to_string();
        let evidence = p.evidence.trim().to_string();
        if ticket.is_empty() && evidence.is_empty() {
            return Err(validation(
                "give the Transferticket, or the evidence of the filing",
                "Gib das Transferticket an oder den Nachweis der Abgabe.",
            )
            .next("Send transferticket, or evidence: the copy of the filing, the adviser's report or a statement of the Finanzamt.")
            .next_de("Trag das Transferticket ein oder den Nachweis: die Kopie der Anmeldung, den Bericht der Beratung oder eine Abrechnung des Finanzamts."));
        }
        if p.uebermittelt_am > ctx.heute() {
            return Err(validation(
                format!("uebermittelt_am {} lies in the future; a Meldung filed elsewhere was transmitted on a past day or today", p.uebermittelt_am),
                format!("Das Übermittlungsdatum {} liegt in der Zukunft; eine woanders abgegebene Meldung ist schon übermittelt.", p.uebermittelt_am.format("%d.%m.%Y")),
            )
            .next("Enter the date of the transmission as the portal's confirmation shows it.")
            .next_de("Trag das Datum der Übermittlung ein, wie es die Bestätigung des Portals zeigt."));
        }
        let mut s = stand(ctx, &p.meldung).await?;
        // A version sent after the backup this database was restored from: the period may be filed already.
        match crate::eric::nothing_open(ctx, MELDUNGSART, &s.meldung, s.z.von, s.z.bis, Some(&ticket)).await? {
            Some(version) => s.nummer = version,
            None if s.gesendet.is_empty() => {}
            None => {
                return Err(conflict(
                    "this period is already festgeschrieben; only a Berichtigung follows",
                    "Dieser Zeitraum ist schon festgeschrieben; es folgt nur eine Berichtigung.",
                    "Check and release the Berichtigung.",
                    "Berichtigung prüfen und freigeben",
                ));
            }
        }
        let def = &s.b.def;
        let mut werte = BTreeMap::new();
        for (kz, wert) in &p.werte {
            let f = def
                .felder
                .iter()
                .find(|f| f.kennzahl.as_deref() == Some(kz.as_str()) && f.schluessel != "10")
                .ok_or_else(|| {
                    validation(
                        format!(
                            "Kennzahl {kz} is not a field of the Formulardefinition {}",
                            def.gueltig_ab.year()
                        ),
                        format!(
                            "Kennzahl {kz} ist kein Feld der Formulardefinition {}.",
                            def.gueltig_ab.year()
                        ),
                    )
                    .next("Use the Kennzahlen of form_definition.get.")
                    .next_de("Nimm die Kennzahlen aus der Formulardefinition (form_definition.get).")
                })?;
            let b: Betrag = wert
                .trim()
                .parse()
                .ok()
                .filter(|b: &Betrag| {
                    if f.einheit == "euro" {
                        b.fract().is_zero()
                    } else {
                        b.scale() <= 2
                    }
                })
                .ok_or_else(|| {
                    validation(
                        format!("Kennzahl {kz}: {wert} is not a value of this field ({})", f.einheit),
                        format!(
                            "Kennzahl {kz}: {wert} passt nicht ({}).",
                            if f.einheit == "euro" {
                                "volle Euro ohne Cent"
                            } else {
                                "Euro mit Cent"
                            }
                        ),
                    )
                })?;
            if !b.is_zero() || kz == "83" {
                let mut v = b;
                let roh = if f.einheit == "euro" {
                    v.round_dp(0).normalize().to_string()
                } else {
                    v.rescale(2);
                    v.to_string()
                };
                werte.insert(f.schluessel.clone(), roh);
            }
        }
        let datei = match &p.protokoll {
            Some(h) => {
                let bytes = hex::decode(h)
                    .map_err(|_| validation("protokoll is not a SHA-256 hex", "protokoll ist kein SHA-256 in Hex."))?;
                let da: bool = sqlx::query_scalar("select exists(select 1 from datei where hash = $1)")
                    .bind(&bytes)
                    .fetch_one(ctx.db())
                    .await?;
                if !da {
                    return Err(Error::new(Code::NotFound, "no stored file with this hash")
                        .de("Eine Datei mit diesem Hash gibt es nicht.")
                        .next("Upload the protocol with POST /v1/files first.")
                        .next_de("Lade das Protokoll zuerst hoch."));
                }
                Some(bytes)
            }
            None => None,
        };
        let stand_ext = json!({
            "v": 1, "meldungsart": MELDUNGSART,
            "formular": { "kennung": def.kennung, "gueltig_ab": def.gueltig_ab },
            "steuernummer": s.steuernummer, "zeitraum": s.z.kennung(), "version": s.nummer, "werte": werte,
        });
        let h = crate::hash(&stand_ext);
        let id = uebermittlung_anlegen(ctx, &s, None, "extern", &stand_ext, &h, None).await?;
        let grund = (!evidence.is_empty()).then_some(evidence.as_str());
        ergebnis_speichern(ctx, &s, id, Some(&ticket), grund, None, datei, p.uebermittelt_am).await?;
        let abw = abweichungen(def, &werte, &s.b.werte);
        if !abw.is_empty() {
            let kz = abw
                .iter()
                .map(|a| format!("Kennzahl {}", a.kennzahl.as_deref().unwrap_or(&a.schluessel)))
                .collect::<Vec<_>>()
                .join(", ");
            ctx.warn(
                "external_differs",
                &format!(
                    "{}: The transmitted values differ from the Journal in {kz}; check whether a Berichtigung is due.",
                    crate::meldung_name(&s.meldung)
                ),
                &format!(
                    "{}: Die übermittelten Werte weichen vom Journal ab: {kz}. Prüfe, ob eine Berichtigung nötig ist.",
                    crate::meldung_name(&s.meldung)
                ),
            );
        }
        Ok(Extern {
            meldung: s.meldung.clone(),
            version: s.nummer,
            uebermittlung_id: id,
            abweichungen: abw,
        })
    }
}

// ---------- Organkreis ----------

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct OrgankreisPayload {
    /// ja or nein.
    #[serde(rename = "answer")]
    pub antwort: String,
    /// ja: the first day the business belongs to the Organkreis (required).
    #[serde(default)]
    pub ab: Option<NaiveDate>,
    /// ja: the last day, when it has left or will leave the Organkreis.
    #[serde(default)]
    pub bis: Option<NaiveDate>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct OrgankreisAntwort {
    #[serde(rename = "answer")]
    pub antwort: String,
    pub ab: Option<NaiveDate>,
    pub bis: Option<NaiveDate>,
    #[serde(rename = "answered_at")]
    pub beantwortet_am: chrono::DateTime<chrono::Utc>,
    /// The transmitted Voranmeldungen the answer changes the meaning of; nothing is corrected by
    /// itself.
    pub filed_periods: Vec<String>,
}

/// The answer to "Gehört das Unternehmen zu einem Organkreis?".
pub struct Organkreis;

impl Command for Organkreis {
    const NAME: &'static str = "organkreis.answer";
    const RUN_BY: decuma_commands::RunBy = decuma_commands::RunBy::Person;
    const PERSON_ONLY_REASON: Option<(&'static str, &'static str)> = Some((
        "whether the business belongs to an Organkreis is a finding of fact and law about the whole company",
        "ob das Unternehmen zu einem Organkreis gehört, ist eine Feststellung über die ganze Gesellschaft.",
    ));
    const FREIGABEKLASSE: Option<decuma_commands::Freigabeklasse> = Some(decuma_commands::Freigabeklasse::LedgerWrite);
    const DESCRIPTION: &'static str = "Answers the question \"Gehört das Unternehmen zu einem Organkreis?\" (ja with the day it belongs from, ab, and optionally the last day, bis; or nein). For the Voranmeldungszeiträume inside the Organkreis there is no Freigabe here: an Organgesellschaft files no Voranmeldung, the Organträger files for the whole Organkreis (§ 2 Abs. 2 Nr. 2 UStG) outside this product; a period that straddles ab or bis is filed by hand. Run by a person only: it is a finding of fact and law about the whole company.";
    type Payload = OrgankreisPayload;
    type Output = OrgankreisAntwort;
    async fn handle(p: OrgankreisPayload, ctx: &mut Ctx) -> Result<OrgankreisAntwort, Error> {
        if !["ja", "nein"].contains(&p.antwort.as_str()) {
            return Err(validation("antwort is ja or nein", "Die Antwort ist ja oder nein."));
        }
        match (p.antwort.as_str(), p.ab, p.bis) {
            ("ja", None, _) => {
                return Err(validation(
                    "give ab, the first day the business belongs to the Organkreis",
                    "Gib ab an: den ersten Tag, an dem das Unternehmen zum Organkreis gehört.",
                ));
            }
            ("ja", Some(ab), Some(bis)) if bis < ab => {
                return Err(validation("bis lies before ab", "bis liegt vor ab."));
            }
            ("nein", Some(_), _) | ("nein", _, Some(_)) => {
                return Err(validation(
                    "nein takes no dates; for an Organkreis that ended, answer ja with ab and bis",
                    "Nein hat keine Daten; für einen beendeten Organkreis antworte ja mit ab und bis.",
                ));
            }
            _ => {}
        }
        let old = crate::organkreis(ctx).await?;
        let new = crate::OrgankreisStand {
            antwort: p.antwort.clone(),
            ab: p.ab,
            bis: p.bis,
        };
        let filed: Vec<(String, NaiveDate, NaiveDate)> = sqlx::query_as(
            "select distinct u.meldung, u.von, u.bis from uebermittelt t join uebermittlung u on u.id = t.uebermittlung_id
             where u.meldungsart = $1 order by u.von",
        )
        .bind(MELDUNGSART)
        .fetch_all(ctx.db())
        .await?;
        let filed_periods: Vec<String> = filed
            .into_iter()
            .filter(|(_, von, bis)| new.changes(&old, &Zeitraum { von: *von, bis: *bis }))
            .map(|(m, _, _)| m)
            .collect();
        if !filed_periods.is_empty() {
            let l = filed_periods.join(", ");
            ctx.warn(
                "filed_periods_to_check",
                &format!("This answer concerns transmitted Voranmeldungen: {l}. It also concerns the other company. Whether they were incorrect you assess; an incorrect one is notified and corrected without delay (§ 153 Abs. 1 AO). Nothing is corrected by itself."),
                &format!("Diese Antwort betrifft übermittelte Voranmeldungen: {l}. Sie betrifft auch die andere Gesellschaft. Ob sie unrichtig waren, beurteilst du; eine unrichtige ist unverzüglich anzuzeigen und richtigzustellen (§ 153 Abs. 1 AO). Von selbst wird nichts berichtigt."),
            );
        }
        let actor = serde_json::to_value(&ctx.actor).map_err(internal)?;
        sqlx::query(
            "insert into organkreis_antwort (mandant_id, antwort, ab, bis, beantwortet_am, actor) values ($1, $2, $3, $4, $5, $6)
             on conflict (mandant_id) do update set antwort = excluded.antwort, ab = excluded.ab, bis = excluded.bis,
               beantwortet_am = excluded.beantwortet_am, actor = excluded.actor",
        )
        .bind(ctx.target.id())
        .bind(&p.antwort)
        .bind(p.ab)
        .bind(p.bis)
        .bind(ctx.now)
        .bind(actor)
        .execute(ctx.db())
        .await?;
        Ok(OrgankreisAntwort {
            antwort: p.antwort,
            ab: p.ab,
            bis: p.bis,
            beantwortet_am: ctx.now,
            filed_periods,
        })
    }
}

// ---------- Sondervorauszahlung ----------

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SvzPayload {
    #[serde(rename = "year")]
    pub jahr: i32,
    /// Full euros as anmeldet (Kennzahl 38). Absent: computed, one eleventh of the recorded
    /// Voranmeldungen of the previous year (§ 47 Abs. 1 Satz 2 UStDV).
    #[serde(default)]
    #[serde(rename = "amount")]
    pub betrag: Option<Betrag>,
    pub angemeldet_am: NaiveDate,
    /// The last Meldung with Dauerfristverlängerung when it ended during the year (ustva-<jahr>-<mm>).
    #[serde(default)]
    #[serde(rename = "last_period")]
    pub letzter_zeitraum: Option<String>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct SvzErfasst {
    pub id: Uuid,
    #[serde(rename = "year")]
    pub jahr: i32,
    #[serde(rename = "amount")]
    pub betrag: Betrag,
    pub abzug_in: String,
}

/// Records the Sondervorauszahlung a monthly filer anmeldet in the portal; the engine deducts it
/// once, in Kennzahl 39 of December (§ 48 Abs. 4 UStDV, Abschnitt 18.4 Abs. 5 Satz 2 UStAE) or of
/// the last period with Dauerfristverlängerung (Satz 4 and 5).
pub struct Sondervorauszahlung;

impl Command for Sondervorauszahlung {
    const NAME: &'static str = "sondervorauszahlung.record";
    const DESCRIPTION: &'static str = "Records the Sondervorauszahlung of a year (Kennzahl 38, full euros): the amount given, or without one, one eleventh of Kennzahl 83 plus Kennzahl 39 of the recorded Voranmeldungen of the previous year. The recorded amount is stored and deducted once, in Kennzahl 39 of December or of the last period with Dauerfristverlängerung. Refused for a quarterly filer.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::Filing);
    type Payload = SvzPayload;
    type Output = SvzErfasst;
    async fn handle(p: SvzPayload, ctx: &mut Ctx) -> Result<SvzErfasst, Error> {
        if p.betrag.is_some_and(|b| b < Betrag::ZERO || !b.fract().is_zero()) {
            return Err(validation(
                "the Sondervorauszahlung is entered in full euros, not negative (Kennzahl 38)",
                "Die Sondervorauszahlung steht in vollen Euro und ist nicht negativ (Kennzahl 38).",
            ));
        }
        let v = Verlauf::laden(ctx).await?;
        let abzug_in = p.letzter_zeitraum.clone().unwrap_or(format!("ustva-{}-12", p.jahr));
        let z: Option<Zeitraum> = zeitraum(&v, &abzug_in).ok();
        let monatlich = |d: NaiveDate| v.vaz(d) == Some(Voranmeldungszeitraum::Monat);
        let jan = NaiveDate::from_ymd_opt(p.jahr, 1, 1)
            .ok_or_else(|| validation("no such year", "Dieses Jahr gibt es nicht."))?;
        let ok = z.is_some_and(|z| z.von.year() == p.jahr && z.von.month() == z.bis.month() && monatlich(z.von))
            && monatlich(jan);
        if !ok {
            return Err(validation(
                "only a monthly filer has a Sondervorauszahlung (§ 47 Abs. 1 Satz 1 UStDV); a quarterly filer never has one",
                "Eine Sondervorauszahlung hat nur, wer monatlich anmeldet (§ 47 Abs. 1 Satz 1 UStDV); wer vierteljährlich anmeldet, hat nie eine.",
            )
            .next("Check the Voranmeldungszeitraum in Steuern > Einstellungen; letzter_zeitraum must be a month of that year.")
            .next_de("Prüfe den Voranmeldungszeitraum unter Steuern > Einstellungen; letzter_zeitraum muss ein Monat dieses Jahres sein."));
        }
        // Only with a Dauerfristverlängerung is a Sondervorauszahlung anmeldet (§ 47 Abs. 1 UStDV,
        // kb umsatzsteuer/dauerfristverlaengerung.md); the master data say whether the deducting
        // period has one.
        if z.and_then(|z| v.am::<bool>("dauerfristverlaengerung", z.von)) != Some(true) {
            return Err(validation(
                "the master data record no Dauerfristverlängerung for this period; a Sondervorauszahlung exists only with one",
                "Für diesen Zeitraum ist in den Stammdaten keine Dauerfristverlängerung eingetragen; eine Sondervorauszahlung gibt es nur mit ihr.",
            )
            .next("Enter the Dauerfristverlängerung in Steuern > Einstellungen.")
            .next_de("Dauerfristverlängerung in Steuern > Einstellungen eintragen"));
        }
        let betrag = match p.betrag {
            Some(b) => b,
            None => {
                // The rounding is versioned with the Formulardefinition of the year whose
                // Voranmeldungen form the base.
                let (_, d) = crate::definition(ctx, jan.pred_opt().ok_or_else(|| internal("year"))?).await?;
                crate::formular::sondervorauszahlung(&d, vorjahr_summe(ctx, &v, p.jahr - 1).await?)
            }
        };
        let id = Uuid::new_v4();
        let actor = serde_json::to_value(&ctx.actor).map_err(internal)?;
        sqlx::query(
            "insert into sondervorauszahlung (mandant_id, id, jahr, betrag, angemeldet_am, abzug_in, actor, erfasst_am)
             values ($1, $2, $3, $4, $5, $6, $7, $8)",
        )
        .bind(ctx.target.id())
        .bind(id)
        .bind(p.jahr)
        .bind(betrag)
        .bind(p.angemeldet_am)
        .bind(&abzug_in)
        .bind(actor)
        .bind(ctx.now)
        .execute(ctx.db())
        .await?;
        Ok(SvzErfasst {
            id,
            jahr: p.jahr,
            betrag,
            abzug_in,
        })
    }
}

/// The base of Kennzahl 38: Kennzahl 83 plus Kennzahl 39 of the newest recorded version of every
/// Voranmeldung of `jahr` (§ 47 Abs. 1 Satz 2 UStDV). A period without a recorded Voranmeldung
/// is refused: the sum would be wrong.
pub(crate) async fn vorjahr_summe(ctx: &mut Ctx, v: &Verlauf, jahr: i32) -> Result<Betrag, Error> {
    let mut summe = Betrag::ZERO;
    let perioden = zeitraeume(v, jahr);
    let fehlt = || {
        validation(
            format!("not every Voranmeldung of {jahr} is recorded; the Sondervorauszahlung is one eleventh of all of them"),
            format!("Nicht jede Voranmeldung {jahr} ist erfasst; die Sondervorauszahlung ist ein Elftel aus allen."),
        )
        .next("Record the missing Voranmeldungen (filing.record_external for those filed elsewhere), or enter the amount (betrag).")
        .next_de("Fehlende Voranmeldungen erfassen (anderswo abgegebene mit „extern abgegeben“) oder den Betrag eingeben")
    };
    if perioden.is_empty() {
        return Err(fehlt());
    }
    for z in perioden {
        let g = crate::gesendet(ctx, &name(&z)).await?;
        let w = &g.last().ok_or_else(fehlt)?.werte;
        for kz in ["83", "39"] {
            if let Some(x) = w.get(kz) {
                summe += x.parse::<Betrag>().map_err(internal)?;
            }
        }
    }
    Ok(summe)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_bankumsatz_reads_singular_in_both_languages() {
        assert!(bank_text(1, Sprache::De).starts_with("1 Bankumsatz dieses Zeitraums ist nicht geklärt"));
        assert!(bank_text(1, Sprache::En).starts_with("1 Bankumsatz of this period is not resolved"));
        assert!(bank_text(2, Sprache::De).starts_with("2 Bankumsätze dieses Zeitraums sind nicht geklärt"));
    }
}
