//! The Steuerbescheinigung of a distribution as a document (kb verwaltung/gewinnausschuettung-gmbh.md,
//! "Steuerbescheinigung" and "Folgen für die Software"): one Einzelsteuerbescheinigung per
//! Gesellschafter and day of payment after Muster II of the BMF letter of 16.05.2025, only the lines
//! of a dividend in the order of the form (Rn. 3), heading shortened, no Ordnungsnummer (Rn. 2), no
//! signature (§ 45a Abs. 2 Satz 3 EStG), explanations below and set apart (Rn. 4). The amounts come
//! from the posted distribution, never typed. Once issued it is locked; amounts too low get an
//! Ergänzende Steuerbescheinigung over the difference (Rn. 6), any other correction is a
//! Berichtigung with a transmission under § 93c AO that the product does not build: refused.

use chrono::NaiveDate;
use decuma_commands::{Code, Command, Ctx, Error, Freigabeklasse, Kind, Sprache};
use decuma_core::{Betrag, Uuid};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{internal, validation};

/// The amounts a Steuerbescheinigung states.
#[derive(Clone, Copy, Debug, Default, PartialEq, Deserialize, Serialize, schemars::JsonSchema)]
#[schemars(rename = "SteuerbescheinigungBetraege")]
pub struct Betraege {
    pub kapitalertraege: Betrag,
    pub kapitalertragsteuer: Betrag,
    pub solidaritaetszuschlag: Betrag,
    #[serde(default)]
    pub kirchensteuer: Betrag,
}

/// What the document shows.
#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[schemars(rename = "SteuerbescheinigungDaten")]
pub struct Daten {
    /// The Ergänzende Steuerbescheinigung over a difference (Rn. 6).
    pub ergaenzend: bool,
    /// The company (Schuldner der Kapitalerträge): the stored name of the Mandant, also a usual
    /// short name without the legal form (Muster II, BMF vom 16.05.2025 Rn. 46; the WKN or ISIN of
    /// Rn. 7 and 64 is for Muster I and III), and its address.
    pub schuldner: String,
    pub schuldner_anschrift: String,
    /// The Gesellschafter (Gläubiger) and the address.
    pub glaeubiger: String,
    pub glaeubiger_anschrift: String,
    pub beschluss_vom: NaiveDate,
    pub zahlungstag: NaiveDate,
    /// The business year the distribution is for.
    pub zeitraum: i32,
    pub betraege: Betraege,
    /// The Religionsgemeinschaft that levies the Kirchensteuer; only with Kirchensteuer.
    pub religionsgemeinschaft: Option<String>,
    pub leistungen_aus_dem_einlagekonto: Betrag,
}

/// The role of a printed line in Muster II.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum Rolle {
    Schuldner,
    Adressfeld,
    Kennzeichnung,
    Ueberschrift,
    Ankreuzfeld,
    Einleitung,
    Kapitalertraege,
    Kapitalertragsteuer,
    Solidaritaetszuschlag,
    Kirchensteuer,
    Religionsgemeinschaft,
    Einlagekonto,
    Erlaeuterung,
}

/// A line of the document: role, text, amount.
pub type Zeile = (Rolle, String, Option<Betrag>);

pub const UEBERSCHRIFT: &str = "Steuerbescheinigung einer leistenden Körperschaft";

/// The lines in the order of Muster II (2025). Kirchensteuer of 0 is left out (Rn. 3); the line
/// of the Einlagekonto stays with 0,00.
pub fn zeilen(d: &Daten) -> Vec<Zeile> {
    let tag = |x: NaiveDate| Sprache::De.tag(x);
    let mut v: Vec<Zeile> = vec![
        (Rolle::Schuldner, d.schuldner.clone(), None),
        (
            Rolle::Adressfeld,
            format!("{}, {}", d.glaeubiger, d.glaeubiger_anschrift),
            None,
        ),
    ];
    if d.ergaenzend {
        v.push((
            Rolle::Kennzeichnung,
            "Ergänzende Steuerbescheinigung über den Unterschied zur bereits ausgestellten Bescheinigung; diese bleibt gültig".into(),
            None,
        ));
    }
    v.extend([
        (Rolle::Ueberschrift, UEBERSCHRIFT.into(), None),
        (Rolle::Ankreuzfeld, "[X] Einzelsteuerbescheinigung".into(), None),
        (
            Rolle::Einleitung,
            format!(
                "An {}, {} wurden lt. Beschluss vom {} am {} für {} folgende Kapitalerträge gezahlt:",
                d.glaeubiger,
                d.glaeubiger_anschrift,
                tag(d.beschluss_vom),
                tag(d.zahlungstag),
                d.zeitraum
            ),
            None,
        ),
        (
            Rolle::Kapitalertraege,
            "Kapitalerträge im Sinne des § 43 Abs. 1 Satz 1 Nr. 1 EStG".into(),
            Some(d.betraege.kapitalertraege),
        ),
        (
            Rolle::Kapitalertragsteuer,
            "einbehaltene Kapitalertragsteuer (Zeile 45 Anlage KAP)".into(),
            Some(d.betraege.kapitalertragsteuer),
        ),
        (
            Rolle::Solidaritaetszuschlag,
            "Solidaritätszuschlag (Zeile 46 Anlage KAP)".into(),
            Some(d.betraege.solidaritaetszuschlag),
        ),
    ]);
    if !d.betraege.kirchensteuer.is_zero() {
        v.push((
            Rolle::Kirchensteuer,
            "Kirchensteuer zur Kapitalertragsteuer (Zeile 47 Anlage KAP)".into(),
            Some(d.betraege.kirchensteuer),
        ));
        v.push((
            Rolle::Religionsgemeinschaft,
            format!(
                "kirchensteuererhebende Religionsgemeinschaft: {}",
                d.religionsgemeinschaft.as_deref().unwrap_or_default()
            ),
            None,
        ));
    }
    v.push((
        Rolle::Einlagekonto,
        "Leistungen aus dem steuerlichen Einlagekonto (§ 27 Abs. 1 – 7 KStG)".into(),
        Some(d.leistungen_aus_dem_einlagekonto),
    ));
    v.push((
        Rolle::Erlaeuterung,
        format!(
            "Maschinell erstellt von {}, {}; ohne Unterschrift gültig (§ 45a Abs. 2 Satz 3 EStG).",
            d.schuldner, d.schuldner_anschrift
        ),
        None,
    ));
    v
}

/// The PDF of the Steuerbescheinigung: the one writer of the format (golden file
/// tests/cases/golden/steuerbescheinigung-*.pdf.sha256). Same data, same bytes.
pub fn pdf(d: &Daten) -> Vec<u8> {
    use decuma_buchhaltung::pdf::{Dokument, umbrechen};
    let mut doc = Dokument::neu(None, vec![]);
    let (links, rechts, breite) = (56.0, 539.0, 483.0);
    let mut y = 70.0;
    for (rolle, text, betrag) in zeilen(d) {
        let fett = matches!(rolle, Rolle::Ueberschrift | Rolle::Kennzeichnung);
        let groesse = if rolle == Rolle::Ueberschrift { 12.0 } else { 9.5 };
        if rolle == Rolle::Erlaeuterung {
            // Explanations follow the form, set apart (Rn. 4).
            y += 14.0;
            doc.linie(links, rechts, y);
            y += 14.0;
        }
        let max = if betrag.is_some() { breite - 110.0 } else { breite };
        for (i, teil) in umbrechen(&text, groesse, fett, max).iter().enumerate() {
            doc.text(links, y, groesse, fett, teil);
            if i == 0
                && let Some(b) = betrag
            {
                doc.rechts(
                    rechts,
                    y,
                    groesse,
                    false,
                    &format!("{} EUR", Sprache::De.eur(b).trim_end_matches(" €")),
                );
            }
            y += groesse + 4.0;
        }
        y += match rolle {
            Rolle::Schuldner | Rolle::Adressfeld => 18.0,
            Rolle::Ueberschrift | Rolle::Einleitung => 10.0,
            _ => 4.0,
        };
    }
    doc.fertig()
}

/// Muster II (2025) holds for Kapitalerträge received from the day of the rule data (Rn. 72);
/// for earlier ones the product issues no document.
pub fn muster_pruefen(ab: NaiveDate, zahlungstag: NaiveDate) -> Result<(), Error> {
    if zahlungstag >= ab {
        return Ok(());
    }
    Err(Error::new(
        Code::NotAllowed,
        "the Steuerbescheinigung of income received before 2026 follows an earlier form that Decuma does not issue",
    )
    .de("Für Kapitalerträge, die vor 2026 zugeflossen sind, gilt ein früheres Muster der Steuerbescheinigung; Decuma stellt sie nicht aus.")
    .next("Issue it outside Decuma with the form of the BMF letter of 23.05.2022; the amounts are in distribution.certificate_data.")
    .next_de("Außerhalb von Decuma mit dem Muster des BMF-Schreibens vom 23.05.2022 ausstellen; die Beträge stehen in den Bescheinigungsdaten"))
}

/// A correction of an issued Steuerbescheinigung (§ 45a Abs. 5 EStG, Rn. 6): the amounts too low
/// only, the difference as an Ergänzende Steuerbescheinigung; any other is refused.
pub fn korrektur(ausgestellt: &Betraege, richtig: &Betraege) -> Result<Betraege, Error> {
    let d = Betraege {
        kapitalertraege: richtig.kapitalertraege - ausgestellt.kapitalertraege,
        kapitalertragsteuer: richtig.kapitalertragsteuer - ausgestellt.kapitalertragsteuer,
        solidaritaetszuschlag: richtig.solidaritaetszuschlag - ausgestellt.solidaritaetszuschlag,
        kirchensteuer: richtig.kirchensteuer - ausgestellt.kirchensteuer,
    };
    let alle = [
        d.kapitalertraege,
        d.kapitalertragsteuer,
        d.solidaritaetszuschlag,
        d.kirchensteuer,
    ];
    if alle.iter().all(|x| *x >= Betrag::ZERO) && alle.iter().any(|x| *x > Betrag::ZERO) {
        return Ok(d);
    }
    if alle.iter().all(|x| x.is_zero()) {
        return Err(validation(
            "the amounts agree with the issued Steuerbescheinigung",
            "Die Beträge stimmen mit der ausgestellten Steuerbescheinigung überein.",
        ));
    }
    Err(Error::new(
        Code::NotAllowed,
        "this correction is a Berichtigung with a transmission to the Finanzamt (§ 45a Abs. 5 EStG, § 93c AO), which Decuma does not make",
    )
    .de("Diese Korrektur ist eine Berichtigung mit Datenübermittlung an das Betriebsstättenfinanzamt (§ 45a Abs. 5 EStG, § 93c AO); die macht Decuma nicht.")
    .next("Issue the Berichtigung and transmit it outside Decuma, for instance over ELSTER; the issued certificate stays locked here.")
    .next_de("Berichtigung außerhalb von Decuma ausstellen und übermitteln, etwa über ELSTER; die ausgestellte Bescheinigung bleibt hier gesperrt"))
}

#[derive(Deserialize, schemars::JsonSchema)]
#[schemars(rename = "SteuerbescheinigungPayload")]
#[serde(deny_unknown_fields)]
pub struct AusstellenPayload {
    /// The Gesellschafterbeschluss of the posted distribution.
    pub beschluss_id: Uuid,
    /// The Gesellschafter as named in the distribution.
    pub gesellschafter: String,
    /// The Gesellschafter's address for the address field.
    pub anschrift: String,
    /// Needed when Kirchensteuer was withheld; default the one stored with the Kirchensteuermerkmal
    /// of the Gesellschafter.
    #[serde(default)]
    pub religionsgemeinschaft: Option<String>,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "Steuerbescheinigung")]
pub struct Ausgestellt {
    pub id: Uuid,
    pub ausgestellt_am: NaiveDate,
    pub daten: Daten,
    pub file_name: String,
    pub media_type: String,
    /// The PDF, base64.
    pub content: String,
}

fn ausgabe(id: Uuid, am: NaiveDate, d: Daten) -> Ausgestellt {
    use base64::Engine;
    let bytes = pdf(&d);
    Ausgestellt {
        id,
        ausgestellt_am: am,
        file_name: format!(
            "{}steuerbescheinigung-{}-{}.pdf",
            if d.ergaenzend { "ergaenzende-" } else { "" },
            d.zahlungstag,
            d.glaeubiger.to_lowercase().replace(|c: char| !c.is_alphanumeric(), "-")
        ),
        media_type: "application/pdf".into(),
        content: base64::engine::general_purpose::STANDARD.encode(bytes),
        daten: d,
    }
}

/// The data of the certificate from the posted distribution (distribution.certificate_data).
async fn aus_buchung(ctx: &mut Ctx, p: &AusstellenPayload) -> Result<Daten, Error> {
    let alle = crate::ausschuettungen::Bescheinigungsdaten::handle(
        crate::ausschuettungen::BescheinigungPayload {
            beschluss_id: p.beschluss_id,
        },
        ctx,
    )
    .await?;
    let b = alle
        .into_iter()
        .find(|b| b.gesellschafter == p.gesellschafter)
        .ok_or_else(|| {
            Error::new(Code::NotFound, "no such Gesellschafter in the distribution")
                .de("Diesen Gesellschafter gibt es in der Ausschüttung nicht.")
        })?;
    if ctx.heute() < b.daten.ausstellbar_ab {
        return Err(validation(
            "the Steuerbescheinigung is issued from the day the withheld tax is paid",
            "Die Steuerbescheinigung wird ab dem Tag ausgestellt, an dem die einbehaltene Steuer gezahlt ist.",
        ));
    }
    let w = crate::kalender::werte(ctx, "steuerbescheinigung", b.daten.zahlungstag.max(ctx.heute())).await?;
    let ab: NaiveDate = w.text("muster_ii_2025_ab").parse().map_err(internal)?;
    muster_pruefen(ab, b.daten.zahlungstag)?;
    let religion = p
        .religionsgemeinschaft
        .clone()
        .filter(|r| !r.trim().is_empty())
        .or(b.religionsgemeinschaft.clone())
        .filter(|_| !b.daten.kirchensteuer.is_zero());
    if !b.daten.kirchensteuer.is_zero() && religion.as_deref().is_none_or(|r| r.trim().is_empty()) {
        return Err(validation(
            "Kirchensteuer was withheld: give the Religionsgemeinschaft that levies it, or record it with the Kirchensteuermerkmal of the Gesellschafter",
            "Es wurde Kirchensteuer einbehalten: gib die kirchensteuererhebende Religionsgemeinschaft an oder erfasse sie mit dem Kirchensteuermerkmal des Gesellschafters.",
        ));
    }
    if p.anschrift.trim().is_empty() {
        return Err(validation(
            "give the address of the Gesellschafter",
            "Gib die Anschrift des Gesellschafters an.",
        ));
    }
    let (firma, strasse, plz, ort): (String, Option<String>, Option<String>, Option<String>) =
        sqlx::query_as("select anzeigename, strasse, plz, ort from mandant")
            .fetch_one(ctx.db())
            .await?;
    let ort = [plz, ort].into_iter().flatten().collect::<Vec<_>>().join(" ");
    let anschrift = [strasse.unwrap_or_default(), ort]
        .into_iter()
        .filter(|x| !x.trim().is_empty())
        .collect::<Vec<_>>()
        .join(", ");
    Ok(Daten {
        ergaenzend: false,
        schuldner: schuldner(&firma)?,
        schuldner_anschrift: anschrift,
        glaeubiger: b.gesellschafter,
        glaeubiger_anschrift: p.anschrift.trim().into(),
        beschluss_vom: b.daten.beschluss_vom,
        zahlungstag: b.daten.zahlungstag,
        zeitraum: b.daten.zeitraum,
        betraege: Betraege {
            kapitalertraege: b.daten.kapitalertraege,
            kapitalertragsteuer: b.daten.kapitalertragsteuer,
            solidaritaetszuschlag: b.daten.solidaritaetszuschlag,
            kirchensteuer: b.daten.kirchensteuer,
        },
        religionsgemeinschaft: religion,
        leistungen_aus_dem_einlagekonto: b.daten.leistungen_aus_dem_einlagekonto,
    })
}

/// The Schuldner line of Muster II: the stored name of the company as it is (Rn. 46, case
/// vw-aus-019); without a name the issuer cannot be told and nothing is issued.
pub fn schuldner(name: &str) -> Result<String, Error> {
    let n = name.trim();
    if n.is_empty() {
        return Err(validation(
            "no name of the company is stored, so the certificate would not show who issues it",
            "Es ist kein Name der Gesellschaft gespeichert; die Bescheinigung ließe nicht erkennen, wer sie ausstellt.",
        )
        .next("Record the name of the company in the master data (master_data.set), then issue again.")
        .next_de("Namen der Gesellschaft in den Stammdaten erfassen"));
    }
    Ok(n.into())
}

async fn gespeichert(ctx: &mut Ctx, beschluss: Uuid, wer: &str) -> Result<Vec<(Uuid, NaiveDate, Daten)>, Error> {
    let rows: Vec<(Uuid, NaiveDate, Value)> = sqlx::query_as(
        "select id, ausgestellt_am, daten from steuerbescheinigung where beschluss_id = $1 and gesellschafter = $2 order by nr",
    )
    .bind(beschluss)
    .bind(wer)
    .fetch_all(ctx.db())
    .await?;
    rows.into_iter()
        .map(|(i, a, d)| Ok((i, a, serde_json::from_value(d).map_err(internal)?)))
        .collect()
}

async fn speichern(ctx: &mut Ctx, beschluss: Uuid, d: &Daten) -> Result<Uuid, Error> {
    let id = Uuid::new_v4();
    sqlx::query(
        "insert into steuerbescheinigung (mandant_id, id, beschluss_id, gesellschafter, ergaenzend, ausgestellt_am, daten)
         values ($1, $2, $3, $4, $5, $6, $7)",
    )
    .bind(ctx.target.id())
    .bind(id)
    .bind(beschluss)
    .bind(&d.glaeubiger)
    .bind(d.ergaenzend)
    .bind(ctx.heute())
    .bind(serde_json::to_value(d).map_err(internal)?)
    .execute(ctx.db())
    .await?;
    Ok(id)
}

pub struct Ausstellen;

impl Command for Ausstellen {
    const NAME: &'static str = "distribution.issue_certificate";
    const DESCRIPTION: &'static str = "Issues the Steuerbescheinigung (Muster II, Einzelsteuerbescheinigung) of one Gesellschafter for a posted distribution as a PDF, from the day the withheld tax is paid, with the amounts of the Buchungen. Locked once issued: called again it returns the issued one. When the posted amounts are higher than the issued ones, it issues the Ergänzende Steuerbescheinigung over the difference; any other correction is refused. Not for income received before 2026.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = AusstellenPayload;
    type Output = Ausgestellt;
    async fn handle(p: AusstellenPayload, ctx: &mut Ctx) -> Result<Ausgestellt, Error> {
        let d = aus_buchung(ctx, &p).await?;
        let alt = gespeichert(ctx, p.beschluss_id, &d.glaeubiger).await?;
        let Some((id, am, erst)) = alt.first().cloned() else {
            let id = speichern(ctx, p.beschluss_id, &d).await?;
            return Ok(ausgabe(id, ctx.heute(), d));
        };
        // What is certified so far: the first one and every supplement.
        let mut bisher = Betraege::default();
        for (_, _, x) in &alt {
            bisher.kapitalertraege += x.betraege.kapitalertraege;
            bisher.kapitalertragsteuer += x.betraege.kapitalertragsteuer;
            bisher.solidaritaetszuschlag += x.betraege.solidaritaetszuschlag;
            bisher.kirchensteuer += x.betraege.kirchensteuer;
        }
        if bisher == d.betraege {
            let (id, am, x) = alt.last().cloned().unwrap_or((id, am, erst));
            return Ok(ausgabe(id, am, x));
        }
        let diff = korrektur(&bisher, &d.betraege)?;
        let e = Daten {
            ergaenzend: true,
            betraege: diff,
            ..d
        };
        let id = speichern(ctx, p.beschluss_id, &e).await?;
        Ok(ausgabe(id, ctx.heute(), e))
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[schemars(rename = "SteuerbescheinigungListePayload")]
#[serde(deny_unknown_fields)]
pub struct ListePayload {
    pub beschluss_id: Uuid,
}

pub struct Liste;

impl Command for Liste {
    const NAME: &'static str = "distribution.certificates";
    const DESCRIPTION: &'static str = "The Steuerbescheinigungen issued for a distribution, each with its PDF.";
    const KIND: Kind = Kind::Query;
    type Payload = ListePayload;
    type Output = Vec<Ausgestellt>;
    async fn handle(p: ListePayload, ctx: &mut Ctx) -> Result<Vec<Ausgestellt>, Error> {
        let rows: Vec<(Uuid, NaiveDate, Value)> = sqlx::query_as(
            "select id, ausgestellt_am, daten from steuerbescheinigung where beschluss_id = $1 order by nr",
        )
        .bind(p.beschluss_id)
        .fetch_all(ctx.db())
        .await?;
        rows.into_iter()
            .map(|(i, a, d)| Ok(ausgabe(i, a, serde_json::from_value(d).map_err(internal)?)))
            .collect()
    }
}
