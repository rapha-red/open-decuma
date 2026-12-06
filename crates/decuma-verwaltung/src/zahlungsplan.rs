//! `tax_payment.plan` (Verwaltung 1, block 3): one row per payment, computed on every read,
//! stored nowhere: the transmitted Voranmeldungen with a payable result, the Sondervorauszahlung,
//! the Vorauszahlungen on their statutory days with the amounts of the last confirmed Bescheid,
//! and the Abschlusszahlungen of confirmed Bescheide. kb verwaltung/steuerzahlungen-und-vorauszahlungen.md.

use chrono::{Datelike, NaiveDate};
use decuma_commands::{Code, Command, Ctx, Error, Freigabeklasse, Kind};
use decuma_core::{Betrag, Uuid};
use decuma_mandant::fristen::{self, Land, Zeitraum};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::bescheid::Orte;
use crate::zahlung::{self, Werte};
use crate::{conflict, internal, validation};

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
#[schemars(rename = "ZahlungsplanZeile")]
pub struct Line {
    /// Stable key of the row, to record it as paid.
    pub schluessel: String,
    pub steuerart: String,
    /// The year the payment belongs to (of the Bescheid, the period, the Vorauszahlungen).
    #[serde(rename = "year")]
    pub jahr: i32,
    /// meldung, sondervorauszahlung, vorauszahlung, bescheid, or bank (a payment of or to the Finanzamt
    /// for a Voranmeldung not recorded here; a refund is negative).
    #[serde(rename = "kind")]
    pub art: String,
    #[serde(rename = "name")]
    pub bezeichnung: String,
    pub gesetzlicher_tag: Option<NaiveDate>,
    /// After the shift of § 108 Abs. 3 AO; none where it is due with an Antrag.
    #[serde(rename = "due")]
    pub faellig: Option<NaiveDate>,
    /// Finanzamt or Gemeinde (master data per Steuerart, `tax_payment.set_recipient`).
    pub empfaenger: String,
    /// A SEPA-Lastschriftmandat of the recipient holds on the due day: the row is collected and
    /// counts as paid on the due day.
    pub lastschrift: bool,
    /// None until a Vorauszahlungsbescheid is recorded and confirmed.
    #[serde(rename = "amount")]
    pub betrag: Option<Betrag>,
    /// Steuernummer, Steuerart and period, as every transfer needs them.
    #[serde(rename = "remittance_info", alias = "verwendungszweck")]
    pub verwendungszweck: String,
    /// The Solidaritätszuschlag in `betrag`, shown apart.
    pub solidaritaetszuschlag: Option<Betrag>,
    /// The Kirchensteuer in `betrag` (a natürliche Person, from the Bescheid), shown apart.
    pub kirchensteuer: Option<Betrag>,
    /// offen or bezahlt.
    #[serde(rename = "state")]
    pub zustand: String,
    #[serde(rename = "paid_on")]
    pub gezahlt_am: Option<NaiveDate>,
    /// The payment Buchung of a paid row.
    pub buchung_id: Option<Uuid>,
    /// The Bankumsatz linked to that Buchung.
    #[serde(rename = "bank_transaction_id")]
    pub bankumsatz_id: Option<Uuid>,
    /// An open Bankumsatz with the amount and the Steuernummer in its text: `tax_payment.reconcile`.
    #[serde(rename = "candidate")]
    pub kandidat: Option<Uuid>,
    /// The day of that Bankumsatz: what the day of the credit defaults to in the Abgleich.
    #[serde(rename = "candidate_date")]
    pub kandidat_datum: Option<NaiveDate>,
    #[serde(rename = "next_step")]
    pub naechster_schritt: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[schemars(rename = "ZahlungsplanJahrPayload")]
#[serde(deny_unknown_fields)]
pub struct JahrPayload {
    #[serde(rename = "year")]
    pub jahr: i32,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Plan {
    #[serde(rename = "year")]
    pub jahr: i32,
    #[serde(rename = "rows")]
    pub zeilen: Vec<Line>,
    /// Statutory days without amounts: the Vorauszahlungsbescheid is missing.
    #[serde(rename = "without_amount")]
    pub ohne_betrag: usize,
    /// The recipient per Steuerart recorded in the master data, valid today.
    pub empfaenger: Vec<Empfaenger>,
    /// The Steuerarten the Mandant pays, by Mandantenart and activity: those a recipient and a
    /// SEPA-Lastschriftmandat can be recorded for.
    pub taxes: Vec<String>,
}

/// The Steuerarten a Mandant pays (kb fristen/jahreserklaerungen-nach-rechtsform.md, table): a
/// Körperschaft Körperschaftsteuer, a natürliche Person Einkommensteuer, a Personengesellschaft
/// neither (§ 1 KStG); Gewerbesteuer when gewerblich (vw-vzp-006: never for a freier Beruf);
/// Umsatzsteuer always.
pub fn steuern(mandantenart: &str, gewerblich: bool) -> Vec<&'static str> {
    let ertrag = match mandantenart {
        "natuerliche_person" => Some("einkommensteuer"),
        "personengesellschaft" => None,
        _ => Some("koerperschaftsteuer"),
    };
    let gewerblich = gewerblich || !matches!(mandantenart, "natuerliche_person" | "personengesellschaft");
    std::iter::once("umsatzsteuer")
        .chain(ertrag)
        .chain(gewerblich.then_some("gewerbesteuer"))
        .collect()
}

/// The Steuerarten of the Mandant: a natürliche Person is gewerblich with a Gewerbebetrieb, a
/// Personengesellschaft unless every Betrieb is stated freiberuflich.
pub async fn steuerarten(ctx: &mut Ctx) -> Result<Vec<&'static str>, Error> {
    let (art, gewerbe, frei): (String, bool, bool) = sqlx::query_as(
        "select mandantenart, exists(select 1 from betrieb where taetigkeitsart = 'gewerbebetrieb'),
                exists(select 1 from betrieb) and not exists(select 1 from betrieb where taetigkeitsart is distinct from 'freiberuflich')
           from mandant",
    )
    .fetch_one(ctx.db())
    .await?;
    let gewerblich = if art == "personengesellschaft" { !frei } else { gewerbe };
    Ok(steuern(&art, gewerblich))
}

/// Who receives a Steuerart: the Finanzamt, for the Gewerbesteuer the Gemeinde, which the person
/// can change to the Finanzamt (who levies it in the city states is not settled); the holiday Land
/// of the recipient; whether a SEPA-Lastschriftmandat exists, from a day.
#[derive(Clone, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Empfaenger {
    pub steuerart: String,
    /// finanzamt or gemeinde.
    pub stelle: String,
    #[serde(default)]
    pub land: Option<Land>,
    pub sepa_mandat: bool,
    #[serde(rename = "valid_from")]
    pub gueltig_ab: NaiveDate,
}

/// The recorded recipients, oldest first.
async fn empfaenger_alle(ctx: &mut Ctx) -> Result<Vec<Empfaenger>, Error> {
    let rows: Vec<Option<Value>> =
        sqlx::query_scalar("select wert from pflicht_angabe where schluessel like 'empfaenger:%' order by nr")
            .fetch_all(ctx.db())
            .await?;
    Ok(rows
        .into_iter()
        .flatten()
        .filter_map(|v| serde_json::from_value(v).ok())
        .collect())
}

/// The recipient of a Steuerart on a day: the newest record valid on it.
fn empfaenger_am<'a>(alle: &'a [Empfaenger], steuerart: &str, tag: NaiveDate) -> Option<&'a Empfaenger> {
    alle.iter()
        .filter(|e| e.steuerart == steuerart && e.gueltig_ab <= tag)
        .max_by_key(|e| e.gueltig_ab)
}

fn steuer(s: &str) -> &str {
    match s {
        "koerperschaftsteuer" => "Körperschaftsteuer",
        "gewerbesteuer" => "Gewerbesteuer",
        "umsatzsteuer" => "Umsatzsteuer",
        "einkommensteuer" => "Einkommensteuer",
        x => x,
    }
}

const ROEMISCH: [&str; 4] = ["I", "II", "III", "IV"];
const MONATE: [&str; 12] = [
    "Januar",
    "Februar",
    "März",
    "April",
    "Mai",
    "Juni",
    "Juli",
    "August",
    "September",
    "Oktober",
    "November",
    "Dezember",
];

/// One Termin as a confirmed Bescheid sets it: the tax with Solidaritätszuschlag and Kirchensteuer
/// taken as they stand, never computed or raised to a minimum (vw-vzp-012, -015).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Termin {
    pub steuer: Betrag,
    pub solidaritaetszuschlag: Option<Betrag>,
    pub kirchensteuer: Option<Betrag>,
}

impl Termin {
    pub fn summe(&self) -> Betrag {
        self.steuer + self.solidaritaetszuschlag.unwrap_or_default() + self.kirchensteuer.unwrap_or_default()
    }
}

/// The Termin of a new Vorauszahlung of a Bescheid (`neue_vorauszahlungen`); None without one: no
/// amount is estimated (vw-vzp-016 to -018).
pub fn aus_bescheid(v: Option<&Value>) -> Option<Termin> {
    let teil = |k: &str| -> Option<Betrag> { v?[k].as_str()?.parse().ok() };
    Some(Termin {
        steuer: teil("amount")?,
        solidaritaetszuschlag: teil("solidaritaetszuschlag"),
        kirchensteuer: teil("kirchensteuer"),
    })
}

async fn plan(ctx: &mut Ctx, jahr: i32) -> Result<Plan, Error> {
    let jan =
        NaiveDate::from_ymd_opt(jahr, 1, 1).ok_or_else(|| validation("no such year", "Dieses Jahr gibt es nicht."))?;
    let w = crate::kalender::werte(ctx, "zahlungen", jan).await?;
    let land: Option<Land> = sqlx::query_scalar::<_, Value>(
        "select wert from stammdaten_stand where feld = 'finanzamt_land' and gueltig_ab <= $1 order by gueltig_ab desc limit 1",
    )
    .bind(jan)
    .fetch_optional(ctx.db())
    .await?
    .and_then(|v| serde_json::from_value(v).ok());
    let kalender = fristen::kalender(ctx).await?;
    let alle_empfaenger = empfaenger_alle(ctx).await?;
    // Past weekends and the holidays of the Land of the Finanzamt and of the recipient.
    let schieben = |steuerart: &str, d: NaiveDate| match (kalender.iter().find(|k| k.ab <= d && d <= k.bis), land) {
        (Some(k), Some(l)) => Orte {
            kalender: k,
            finanzamt: l,
            empfaenger: empfaenger_am(&alle_empfaenger, steuerart, d)
                .and_then(|e| e.land)
                .unwrap_or(l),
        }
        .frueh(d),
        _ => fristen::verschieben(d, None).0,
    };
    let stnr: String = sqlx::query_scalar::<_, Option<String>>("select steuernummer from mandant")
        .fetch_one(ctx.db())
        .await?
        .unwrap_or_default();
    let mut zeilen = vec![];
    let zeile = |schluessel: String,
                 steuerart: &str,
                 art: &str,
                 bezeichnung: String,
                 gesetzlich: Option<NaiveDate>,
                 faellig,
                 betrag,
                 zeitraum: &str| Line {
        verwendungszweck: format!("{stnr} {} {zeitraum}", steuer(steuerart)).trim().to_string(),
        schluessel,
        steuerart: steuerart.into(),
        jahr,
        art: art.into(),
        bezeichnung,
        gesetzlicher_tag: gesetzlich,
        faellig,
        empfaenger: if steuerart == "gewerbesteuer" {
            "Gemeinde"
        } else {
            "Finanzamt"
        }
        .into(),
        lastschrift: false,
        betrag,
        solidaritaetszuschlag: None,
        kirchensteuer: None,
        zustand: "offen".into(),
        gezahlt_am: None,
        buchung_id: None,
        bankumsatz_id: None,
        kandidat: None,
        kandidat_datum: None,
        naechster_schritt: None,
    };

    // Voranmeldungen transmitted with a payable Kennzahl 83, due in this year.
    let va: Vec<(String, NaiveDate, NaiveDate, Option<String>)> = sqlx::query_as(
        "select distinct on (t.meldung) t.meldung, u.von, u.bis, u.stand -> 'werte' ->> '83'
           from uebermittelt t join uebermittlung u on u.id = t.uebermittlung_id
          where u.meldungsart = 'umsatzsteuer_voranmeldung' order by t.meldung, t.version desc",
    )
    .fetch_all(ctx.db())
    .await?;
    for (meldung, von, bis, kz83) in va {
        let Some(b) = kz83
            .and_then(|k| k.parse::<Betrag>().ok())
            .filter(|b| *b > Betrag::ZERO)
        else {
            continue;
        };
        let f = fristen::frist_der_meldung(ctx, fristen::UMSATZSTEUER_VORANMELDUNG, Zeitraum { von, bis }).await?;
        let tag = f.zahlung_bis.unwrap_or(f.abgabe_bis);
        if tag.year() != jahr {
            continue;
        }
        let k = if von.month() == bis.month() {
            format!("{} {}", MONATE[von.month0() as usize], von.year())
        } else {
            format!("{}. Quartal {}", (bis.month() - 1) / 3 + 1, bis.year())
        };
        zeilen.push(zeile(
            meldung,
            "umsatzsteuer",
            "meldung",
            format!("Umsatzsteuer {k}"),
            None,
            Some(tag),
            Some(b),
            &k,
        ));
        if let Some(z) = zeilen.last_mut() {
            z.jahr = von.year();
        }
    }

    // The Sondervorauszahlung of the year (with the Antrag of the year, § 48 UStDV).
    let svz: Option<(Betrag, NaiveDate)> = sqlx::query_as(
        "select betrag, angemeldet_am from sondervorauszahlung where jahr = $1 order by erfasst_am desc limit 1",
    )
    .bind(jahr)
    .fetch_optional(ctx.db())
    .await?;
    if let Some((b, am)) = svz {
        let roh = NaiveDate::from_ymd_opt(jahr, 2, 10).filter(|d| am <= *d);
        zeilen.push(zeile(
            format!("svz-{jahr}"),
            "umsatzsteuer",
            "sondervorauszahlung",
            format!("Sondervorauszahlung {jahr}"),
            roh,
            Some(roh.map_or(am, |d| schieben("umsatzsteuer", d))),
            Some(b),
            &jahr.to_string(),
        ));
    }

    // Vorauszahlungen on the statutory days; amounts of the newest confirmed Bescheid naming the day.
    let vz: Vec<(String, Value)> = sqlx::query_as(
        "select b.steuerart, v from bescheid b join bescheid_bestaetigung c on c.bescheid_id = b.id,
                jsonb_array_elements(b.angaben -> 'neue_vorauszahlungen') v order by b.datum, b.erfasst_am",
    )
    .fetch_all(ctx.db())
    .await?;
    // A company founded later owes no Vorauszahlung on a day before it existed, unless a Bescheid says so.
    let gegruendet = crate::gruendung::erster_tag(ctx).await?;
    // A natürliche Person (#206; kb einkommensteuer/vorauszahlungen-natuerliche-person.md): the
    // Einkommensteuer with Solidaritätszuschlag and Kirchensteuer, the Gewerbesteuer only with a
    // Gewerbebetrieb, and a row only where a confirmed Bescheid sets it: the product never estimates
    // a prepayment of a person.
    // The taxes with Vorauszahlungen (vw-vzp-006: no Gewerbesteuer for a freier Beruf).
    let taxes = steuerarten(ctx).await?;
    let person = taxes.contains(&"einkommensteuer");
    let mit_vz: Vec<_> = taxes.iter().copied().filter(|s| *s != "umsatzsteuer").collect();
    let mut est_termine = vec![];
    for (steuerart, n, tag) in zahlung::termine(&w, jahr, &mit_vz) {
        let v = vz
            .iter()
            .rev()
            .find(|(s, v)| s == steuerart && v["termin"].as_str().and_then(|t| t.parse().ok()) == Some(tag))
            .map(|(_, v)| v);
        let aus = aus_bescheid(v);
        let (betrag, soli, kist) = (
            aus.map(|a| a.summe()),
            aus.and_then(|a| a.solidaritaetszuschlag),
            aus.and_then(|a| a.kirchensteuer),
        );
        if betrag.is_none() && (person || gegruendet.is_some_and(|g| tag < g)) {
            continue;
        }
        if steuerart == "einkommensteuer" {
            est_termine.extend(aus.map(|a| a.steuer));
        }
        let mut z = zeile(
            format!("vz-{steuerart}-{jahr}-{n}"),
            steuerart,
            "vorauszahlung",
            format!("{}-Vorauszahlung {}", steuer(steuerart), ROEMISCH[n - 1]),
            Some(tag),
            Some(schieben(steuerart, tag)),
            betrag,
            &format!("{jahr} {}", ROEMISCH[n - 1]),
        );
        z.solidaritaetszuschlag = soli;
        z.kirchensteuer = kist;
        if betrag.is_none() {
            z.naechster_schritt = Some(
                ctx.sprache
                    .pick("Record the Vorauszahlungsbescheid.", "Vorauszahlungsbescheid erfassen")
                    .into(),
            );
        }
        zeilen.push(z);
    }

    // An increase of the Vorauszahlungen by a changed Bescheid, due on a day of its own (within a month
    // of the Bekanntgabe, § 37 Abs. 4 Satz 2 EStG, § 19 Abs. 3 Satz 2 GewStG): recorded as a new
    // Vorauszahlung on that day; the newest Bescheid naming the day counts (vw-zahl-019).
    let gesetzlich: Vec<(&str, NaiveDate)> = zahlung::termine(&w, jahr, &mit_vz)
        .into_iter()
        .map(|(s, _, d)| (s, d))
        .collect();
    let mut erhoehungen: Vec<(String, NaiveDate)> = vec![];
    for (steuerart, v) in vz.iter().rev() {
        let Some(tag) = v["termin"].as_str().and_then(|t| t.parse::<NaiveDate>().ok()) else {
            continue;
        };
        if tag.year() != jahr
            || !mit_vz.contains(&steuerart.as_str())
            || gesetzlich.contains(&(steuerart.as_str(), tag))
            || erhoehungen.contains(&(steuerart.clone(), tag))
        {
            continue;
        }
        erhoehungen.push((steuerart.clone(), tag));
        let Some(a) = aus_bescheid(Some(v)) else {
            continue;
        };
        let mut z = zeile(
            format!("vz-{steuerart}-{tag}"),
            steuerart,
            "bescheid",
            format!("Erhöhung der {}-Vorauszahlungen", steuer(steuerart)),
            None,
            Some(schieben(steuerart, tag)),
            Some(a.summe()),
            &jahr.to_string(),
        );
        z.solidaritaetszuschlag = a.solidaritaetszuschlag;
        z.kirchensteuer = a.kirchensteuer;
        zeilen.push(z);
    }

    // The Finanzamt sets no Einkommensteuer-Vorauszahlung below the minimums (§ 37 Abs. 5 EStG):
    // a Bescheid that does is checked, never corrected here (vw-vzp-007).
    if zahlung::est_unter_mindestbetrag(&w, &est_termine) {
        ctx.warn(
            "prepayment_below_minimum",
            "The Bescheid sets Einkommensteuer-Vorauszahlungen below 100 Euro per Termin or 400 Euro in the year (§ 37 Abs. 5 EStG); check the amounts against the Bescheid.",
            "Der Bescheid setzt Einkommensteuer-Vorauszahlungen unter 100 Euro je Termin oder 400 Euro im Jahr fest (§ 37 Abs. 5 EStG); prüfe die Beträge am Bescheid.",
        );
    }

    // Abschlusszahlungen of confirmed Bescheide.
    let ids: Vec<Uuid> = sqlx::query_scalar("select bescheid_id from bescheid_bestaetigung")
        .fetch_all(ctx.db())
        .await?;
    for id in ids {
        let b = crate::bescheide::laden(ctx, id).await?;
        for (n, z) in b
            .zahlungen
            .iter()
            .enumerate()
            .filter(|(_, z)| z.bezeichnung.starts_with("Abschluss"))
        {
            if z.faellig.is_some_and(|f| f.year() == jahr) {
                zeilen.push(zeile(
                    format!("bescheid-{id}-{n}"),
                    &z.steuer,
                    "bescheid",
                    z.bezeichnung.clone(),
                    None,
                    z.faellig,
                    Some(z.betrag),
                    &b.jahr.to_string(),
                ));
                if let Some(z) = zeilen.last_mut() {
                    z.jahr = b.jahr;
                }
            }
        }
    }

    // The withheld taxes of a distribution, due on the day of receipt; they cannot be deferred.
    for (tag, b) in crate::ausschuettungen::plan_zeilen(ctx, jahr).await? {
        zeilen.push(zeile(
            format!("kapest-{tag}"),
            "kapitalertragsteuer",
            "anmeldung",
            format!(
                "Kapitalertragsteuer mit Solidaritätszuschlag und Kirchensteuer, Zufluss {}",
                ctx.sprache.tag(tag)
            ),
            Some(tag),
            Some(tag),
            Some(b),
            &ctx.sprache.tag(tag),
        ));
    }

    // A payment of or to the Finanzamt for a Voranmeldung filed elsewhere and not recorded here: the
    // bank line is the evidence (vw-zahl-023). Booked ones stay in the plan of their year.
    let gebucht: Vec<(String, Betrag, NaiveDate)> = sqlx::query_as(
        "select s.schluessel, u.betrag, u.buchungstag from steuerzahlung s join bankumsatz u on u.id = s.bankumsatz_id
          where s.art = 'bank' and extract(year from u.buchungstag)::int = $1",
    )
    .bind(jahr)
    .fetch_all(ctx.db())
    .await?;
    let bekannt: Vec<String> = sqlx::query_scalar("select distinct meldung from uebermittelt")
        .fetch_all(ctx.db())
        .await?;
    let mut bank: Vec<(String, Betrag, NaiveDate, String)> = vec![];
    for (schluessel, b, tag) in gebucht {
        if let Some(p) = bank_period(&schluessel) {
            let p = p.to_string();
            bank.push((schluessel, b, tag, p));
        }
    }
    let vaz: Vec<(NaiveDate, Option<String>)> = sqlx::query_as(
        "select gueltig_ab, wert #>> '{}' from stammdaten_stand where feld = 'voranmeldungszeitraum' order by gueltig_ab desc",
    )
    .fetch_all(ctx.db())
    .await?;
    // A line that pays payroll stays hidden from whoever may not see it.
    let verborgen = decuma_mandant::richtlinie::lohn_verborgen(ctx).await?;
    for u in decuma_buchhaltung::abgleich::offene(ctx).await? {
        if verborgen.contains_key(&u.umsatz_id) {
            continue;
        }
        let amt = norm(u.name.as_deref().unwrap_or_default()).contains("finanz")
            || norm(u.name.as_deref().unwrap_or_default()).contains("bundeskasse")
            || (!norm(&stnr).is_empty() && norm(&u.verwendungszweck).contains(&norm(&stnr)));
        if u.buchungstag.year() != jahr || !amt {
            continue;
        }
        // By the Zeitraumart of the year the text names; the filing itself is not recorded here.
        let read = |quarterly: bool| {
            zahlung::umsatzsteuer_zeitraum(&u.verwendungszweck, quarterly).filter(|p| {
                let end = p[..4].parse().ok().and_then(|y| NaiveDate::from_ymd_opt(y, 12, 31));
                let art = vaz.iter().find(|v| Some(v.0) <= end).and_then(|v| v.1.as_deref());
                (art == Some("quartal")) == quarterly
            })
        };
        if let Some(p) = read(false).or(read(true))
            && !bekannt.contains(&format!("ustva-{p}"))
        {
            bank.push((format!("bank-{}-{p}", u.umsatz_id), u.betrag, u.buchungstag, p));
        }
    }
    for (schluessel, b, tag, p) in bank {
        // Recorded as filed elsewhere meanwhile: the bank row is its payment.
        zeilen.retain(|z| z.schluessel != format!("ustva-{p}") || z.betrag != Some(-b));
        let (y, rest) = p.split_once('-').unwrap_or_default();
        let k = match rest.parse::<usize>() {
            Ok(m) => format!("{} {y}", MONATE[m - 1]),
            Err(_) => format!("{}. Quartal {y}", rest.trim_start_matches('Q')),
        };
        let y = y.parse().unwrap_or_else(|_| tag.year());
        zeilen.push(zeile(
            schluessel,
            "umsatzsteuer",
            "bank",
            format!("Umsatzsteuer {k}"),
            None,
            Some(tag),
            Some(-b),
            &k,
        ));
        if let Some(z) = zeilen.last_mut() {
            z.jahr = y;
            z.naechster_schritt = Some(
                ctx.sprache
                    .pick(
                        "Amount per bank; the Voranmeldung is not recorded here. Check it and book it (tax_payment.reconcile).",
                        "Betrag laut Bank; die Voranmeldung ist hier nicht erfasst. Prüfen und buchen",
                    )
                    .into(),
            );
        }
    }

    // The Bankumsatz of a payment: the live link of its Buchung (made here or in the Abgleich).
    let bezahlt: Vec<(String, NaiveDate, Option<Uuid>, Option<Uuid>)> = sqlx::query_as(
        "select s.schluessel, s.gezahlt_am, s.buchung_id,
                (select o.umsatz_id from zuordnung o where o.buchung_id = s.buchung_id
                   and not exists (select 1 from zuordnung_loesung l where l.zuordnung_id = o.id) limit 1)
           from steuerzahlung s",
    )
    .fetch_all(ctx.db())
    .await?;
    let offen = decuma_buchhaltung::abgleich::offene(ctx).await?;
    let nr = norm(&stnr);
    let sp = ctx.sprache;
    for z in &mut zeilen {
        if let Some(e) = z.faellig.and_then(|f| empfaenger_am(&alle_empfaenger, &z.steuerart, f)) {
            z.empfaenger = if e.stelle == "gemeinde" {
                "Gemeinde"
            } else {
                "Finanzamt"
            }
            .into();
            z.lastschrift = e.sepa_mandat;
            if e.sepa_mandat && z.betrag.is_some() {
                z.naechster_schritt = Some(
                    sp.pick(
                        "Will be collected on the due day (SEPA-Lastschriftmandat).",
                        "Wird eingezogen: am Fälligkeitstag per SEPA-Lastschrift",
                    )
                    .into(),
                );
            }
        }
        if let Some((_, am, buchung, umsatz)) = bezahlt.iter().find(|x| x.0 == z.schluessel) {
            z.zustand = "bezahlt".into();
            z.gezahlt_am = Some(*am);
            z.buchung_id = *buchung;
            z.bankumsatz_id = *umsatz;
        }
        if z.bankumsatz_id.is_some() || (z.zustand == "bezahlt" && z.buchung_id.is_none()) {
            continue;
        }
        if z.art == "bank" {
            if let Some(u) = offen
                .iter()
                .find(|u| z.schluessel.starts_with(&format!("bank-{}-", u.umsatz_id)))
            {
                z.kandidat = Some(u.umsatz_id);
                z.kandidat_datum = Some(u.buchungstag);
            }
            continue;
        }
        let passend: Vec<(Uuid, NaiveDate)> = offen
            .iter()
            .filter(|u| Some(-u.betrag) == z.betrag && !nr.is_empty() && norm(&u.verwendungszweck).contains(&nr))
            .map(|u| (u.umsatz_id, u.buchungstag))
            .collect();
        if let [(u, tag)] = passend[..] {
            z.kandidat = Some(u);
            z.kandidat_datum = Some(tag);
        }
    }
    zeilen.sort_by_key(|z| z.faellig);
    let ohne_betrag = zeilen.iter().filter(|z| z.betrag.is_none()).count();
    let heute = ctx.heute();
    let mut empfaenger: Vec<Empfaenger> = vec![];
    for e in &alle_empfaenger {
        if !empfaenger.iter().any(|x| x.steuerart == e.steuerart)
            && let Some(x) = empfaenger_am(&alle_empfaenger, &e.steuerart, heute)
        {
            empfaenger.push(x.clone());
        }
    }
    Ok(Plan {
        jahr,
        zeilen,
        ohne_betrag,
        empfaenger,
        taxes: taxes.into_iter().map(Into::into).collect(),
    })
}

use zahlung::norm;

/// The payment plan of a year, for other parts of the Verwaltung.
pub async fn plan_lesen(ctx: &mut Ctx, jahr: i32) -> Result<Plan, Error> {
    plan(ctx, jahr).await
}

/// The open amounts of the payment plan of a year.
pub async fn offen_summe(ctx: &mut Ctx, jahr: i32) -> Result<Betrag, Error> {
    Ok(plan(ctx, jahr)
        .await?
        .zeilen
        .iter()
        .filter(|z| z.zustand == "offen")
        .filter_map(|z| z.betrag)
        .sum())
}

/// The payments of the plan in `frist.list` (#218, vw-zahl-017 to -019): a Frist on the due day after
/// § 108 Abs. 3 AO for each Vorauszahlung with an amount and each payment of a Bescheid with its own
/// due day (Abschlusszahlung, increase of the Vorauszahlungen; meldungsart steuerzahlung, kennung its
/// name); without a SEPA-Lastschriftmandat the reminder goes out no later than the second business day
/// before. Erledigt once paid; with a mandate after the due day, until the debit comes back. Without a
/// recorded Vorauszahlungsbescheid of a company one hint per Steuerart and year (meldungsart
/// vorauszahlungsbescheid), not four Fristen without an amount. The Schonfrist is not shown as a Frist
/// (kb verwaltung/steuerzahlungen-und-vorauszahlungen.md, "Folgen für die Software"; vw-zahl-005).
pub async fn fristen(ctx: &mut Ctx, jahr: i32) -> Result<Vec<fristen::Frist>, Error> {
    let Some(jan) = NaiveDate::from_ymd_opt(jahr, 1, 1) else {
        return Ok(vec![]);
    };
    // A year before the rule data has no plan.
    let Ok(w) = crate::kalender::werte(ctx, "zahlungen", jan).await else {
        return Ok(vec![]);
    };
    // The holidays at the seat (the Land of the Finanzamt) for the business days of the banks.
    let land: Option<Land> = sqlx::query_scalar::<_, Value>(
        "select wert from stammdaten_stand where feld = 'finanzamt_land' and gueltig_ab <= $1 order by gueltig_ab desc limit 1",
    )
    .bind(jan)
    .fetch_optional(ctx.db())
    .await?
    .and_then(|v| serde_json::from_value(v).ok());
    let kalender = fristen::kalender(ctx).await?;
    let geschaeftstag = |d: NaiveDate| {
        let k = kalender.iter().find(|k| k.ab <= d && d <= k.bis);
        fristen::geschaeftstag(d, k.zip(land))
    };
    // The Bankumsätze a direct debit is checked against: its debit and a credit bringing it back
    // (vw-zahl-017, zahlung::lastschrift).
    type Line = (NaiveDate, Betrag, String, Option<String>, Option<String>);
    let umsaetze: Vec<Line> = sqlx::query_as(
        "select buchungstag, betrag, verwendungszweck, ende_zu_ende_referenz, return_reason from bankumsatz",
    )
    .fetch_all(ctx.db())
    .await?;
    let umsaetze: Vec<zahlung::Umsatz> = umsaetze
        .iter()
        .map(|(tag, betrag, text, e2e, grund)| zahlung::Umsatz {
            tag: *tag,
            betrag: *betrag,
            text,
            ende_zu_ende: e2e.as_deref(),
            rueckgabegrund: grund.as_deref(),
        })
        .collect();
    let stnr = norm(
        &sqlx::query_scalar::<_, Option<String>>("select steuernummer from mandant")
            .fetch_one(ctx.db())
            .await?
            .unwrap_or_default(),
    );
    let keiner: Vec<String> = sqlx::query_scalar(
        "select distinct on (schluessel) schluessel from pflicht_angabe where schluessel like 'kein_vorauszahlungsbescheid:%'
           and wert = 'true'::jsonb order by schluessel, nr desc",
    )
    .fetch_all(ctx.db())
    .await?;
    let gegruendet = crate::gruendung::erster_tag(ctx).await?;
    let satz = w.betrag("saeumniszuschlag_satz");
    let heute = ctx.heute();
    let sp = ctx.sprache;
    let p = plan(ctx, jahr).await?;
    let feiertage = if land.is_some() {
        fristen::Feiertagspruefung::Landesfeiertage
    } else {
        fristen::Feiertagspruefung::OhneFeiertagspruefung
    };
    let frist = |meldungsart: &str, kennung: String, von: NaiveDate, bis: NaiveDate, steuerart: &str| fristen::Frist {
        meldungsart: meldungsart.into(),
        zeitraum: fristen::ZeitraumInfo { von, bis, kennung },
        dauerfristverlaengerung: false,
        abgabe_bis: bis,
        zahlung_bis: None,
        schonfrist_bis: None,
        verschoben: vec![],
        feiertagspruefung: feiertage,
        hinweis: String::new(),
        lage: fristen::lage_am(heute, bis),
        tage: (bis - heute).num_days(),
        folge: None,
        folge_ohne_zahllast: None,
        norm: w
            .norm(match steuerart {
                "gewerbesteuer" => "gewst_termine",
                "koerperschaftsteuer" => "kst_termine",
                _ => "est_termine",
            })
            .0,
        quelle_url: w
            .norm(match steuerart {
                "gewerbesteuer" => "gewst_termine",
                "koerperschaftsteuer" => "kst_termine",
                _ => "est_termine",
            })
            .1,
        antrag_id: None,
        bescheid_id: None,
        anlagen: vec![],
        conditional: false,
        amount: None,
        voluntary: false,
        remind_on: None,
    };
    let mut out = vec![];
    for z in p.zeilen.iter().filter(|z| zahlung::eigene_zahlungsfrist(&z.art)) {
        let (Some(bis), Some(betrag)) = (z.faellig, z.betrag) else {
            continue;
        };
        let (art, kennung) = match z.art.as_str() {
            "vorauszahlung" => ("vorauszahlung", z.schluessel.clone()),
            _ => ("steuerzahlung", format!("{} {}", z.bezeichnung, z.jahr)),
        };
        let mut f = frist(art, kennung, z.gesetzlicher_tag.unwrap_or(bis), bis, &z.steuerart);
        // With a mandate erledigt only once the debit is found or confirmed; a return opens it again.
        let stand = z
            .lastschrift
            .then(|| zahlung::lastschrift(bis, betrag, &stnr, &umsaetze, z.zustand == "bezahlt"));
        match &stand {
            None if z.zustand == "bezahlt" => f.lage = fristen::Lage::Erledigt,
            Some(zahlung::Lastschrift::Erledigt) => f.lage = fristen::Lage::Erledigt,
            Some(zahlung::Lastschrift::Zurueck(grund)) => {
                let g = grund.as_deref().map(|g| format!(" ({g})")).unwrap_or_default();
                f.hinweis = sp
                    .pick(
                        &format!("Direct debit returned{g}: the payment is open again; transfer the amount."),
                        &format!("Lastschrift zurückgegeben{g}: Die Zahlung ist wieder offen; überweise den Betrag."),
                    )
                    .into();
            }
            Some(zahlung::Lastschrift::Offen) if heute > bis => {
                f.hinweis = sp
                    .pick(
                        "Debit not found: check it or confirm that it was debited.",
                        "Abbuchung nicht gefunden: prüfen oder bestätigen, dass abgebucht wurde.",
                    )
                    .into();
            }
            _ => {}
        }
        f.zahlung_bis = Some(bis);
        f.amount = Some(betrag);
        f.remind_on = (!z.lastschrift).then(|| zahlung::zweiter_geschaeftstag_vor(bis, geschaeftstag));
        f.folge = (f.lage == fristen::Lage::Abgelaufen).then(|| {
            sp.pick(
                &format!("Not credited by the due day: a Säumniszuschlag of {satz} percent of the rounded amount per month begun (§ 240 AO)."),
                &format!("Nicht bis zum Fälligkeitstag gutgeschrieben: Säumniszuschlag von {satz} Prozent des abgerundeten Betrags je angefangenem Monat (§ 240 AO)."),
            )
            .to_string()
        });
        out.push(f);
    }
    // Without a recorded Vorauszahlungsbescheid one hint per Steuerart and year (vw-zahl-018): a company
    // for its Steuerarten, a natürliche Person only with a Betrieb (vw-zahl-021). A person has plan rows
    // only from a Bescheid, so her first day comes from the statutory days.
    let betrieb: bool = sqlx::query_scalar("select exists(select 1 from betrieb)")
        .fetch_one(ctx.db())
        .await?;
    let taxes: Vec<&str> = p.taxes.iter().map(String::as_str).collect();
    for steuerart in zahlung::bescheid_hinweis_steuern(&taxes, betrieb) {
        let erfasst = p
            .zeilen
            .iter()
            .any(|z| z.art == "vorauszahlung" && z.steuerart == steuerart && z.betrag.is_some());
        let bestaetigt = keiner.contains(&format!("kein_vorauszahlungsbescheid:{steuerart}:{jahr}"));
        let Some(erster) = p
            .zeilen
            .iter()
            .filter(|z| z.art == "vorauszahlung" && z.steuerart == steuerart)
            .filter_map(|z| z.faellig.zip(z.gesetzlicher_tag))
            .chain(zahlung::termine(&w, jahr, &[steuerart]).into_iter().map(|t| {
                let k = kalender.iter().find(|k| k.ab <= t.2 && t.2 <= k.bis);
                (fristen::verschieben(t.2, k.zip(land)).0, t.2)
            }))
            .find(|(_, g)| gegruendet.is_none_or(|x| *g >= x))
        else {
            continue;
        };
        if zahlung::bescheid_hinweis_am(erfasst, bestaetigt, erster.0, 0).is_none() {
            continue;
        }
        let mut f = frist(
            "vorauszahlungsbescheid",
            format!("{steuerart}-{jahr}"),
            erster.1,
            erster.0,
            steuerart,
        );
        f.hinweis = sp
            .pick(
                "Record the Vorauszahlungsbescheid or confirm that there is none.",
                "Vorauszahlungsbescheid erfassen oder bestätigen, dass keiner vorliegt.",
            )
            .into();
        out.push(f);
    }
    Ok(out)
}

/// Payload of `tax_payment.confirm_no_bescheid`.
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct KeinBescheidPayload {
    pub steuerart: String,
    pub year: i32,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct KeinBescheid {
    pub steuerart: String,
    pub year: i32,
}

pub struct KeinBescheidBestaetigen;

impl Command for KeinBescheidBestaetigen {
    const NAME: &'static str = "tax_payment.confirm_no_bescheid";
    const DESCRIPTION: &'static str = "Confirms that no Vorauszahlungsbescheid exists for a Steuerart and year: the hint of frist.list (meldungsart vorauszahlungsbescheid) to record it ends for that year. A Bescheid recorded later sets its Vorauszahlungen as usual.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = KeinBescheidPayload;
    type Output = KeinBescheid;
    async fn handle(p: KeinBescheidPayload, ctx: &mut Ctx) -> Result<KeinBescheid, Error> {
        if p.steuerart == "umsatzsteuer" || !steuerarten(ctx).await?.contains(&p.steuerart.as_str()) {
            return Err(validation(
                "steuerart: not a tax with Vorauszahlungen this Mandant pays",
                "Für diese Steuerart zahlt der Mandant keine Vorauszahlungen.",
            ));
        }
        let actor = serde_json::to_value(&ctx.actor).map_err(internal)?;
        sqlx::query(
            "insert into pflicht_angabe (mandant_id, id, schluessel, wert, actor, am) values ($1, $2, $3, 'true'::jsonb, $4, $5)",
        )
        .bind(ctx.target.id())
        .bind(Uuid::new_v4())
        .bind(format!("kein_vorauszahlungsbescheid:{}:{}", p.steuerart, p.year))
        .bind(actor)
        .bind(ctx.now)
        .execute(ctx.db())
        .await?;
        Ok(KeinBescheid {
            steuerart: p.steuerart,
            year: p.year,
        })
    }
}

pub struct PlanLesen;

impl Command for PlanLesen {
    const NAME: &'static str = "tax_payment.plan";
    const DESCRIPTION: &'static str = "The payments of a year, one row each: Steuerart, kind, statutory and due day, recipient, amount, reference for the transfer and state. Computed on every read.";
    const KIND: Kind = Kind::Query;
    type Payload = JahrPayload;
    type Output = Plan;
    async fn handle(p: JahrPayload, ctx: &mut Ctx) -> Result<Plan, Error> {
        plan(ctx, p.jahr).await
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[schemars(rename = "ZahlungsplanVermerkenPayload")]
#[serde(deny_unknown_fields)]
pub struct VermerkenPayload {
    #[serde(rename = "year")]
    pub jahr: i32,
    /// `schluessel` of the row.
    pub schluessel: String,
    /// The day the payment counts as made (the credit at the Finanzamt).
    #[serde(rename = "paid_on")]
    pub gezahlt_am: NaiveDate,
    /// The Bankkonto it was paid from: the payment Buchung "<Steuerkonto> an Bank" is posted.
    #[serde(default)]
    #[serde(rename = "bank_account_id")]
    pub bankkonto_id: Option<Uuid>,
    /// The Beleg of the payment (statement, confirmation); without one an Eigenbeleg is written.
    #[serde(default)]
    pub beleg_id: Option<Uuid>,
    /// The imported Bankumsatz it was paid with: the Buchung is posted for it and linked.
    #[serde(default)]
    #[serde(rename = "bank_transaction_id")]
    pub bankumsatz_id: Option<Uuid>,
    /// A Buchung of the payment made by hand: linked, never booked twice.
    #[serde(default)]
    pub buchung_id: Option<Uuid>,
    /// The Konto of the tax instead of the rule data (a kind they do not name, SKR03, or an
    /// amount that differs from its Rückstellung); needs `begruendung`, never from a Regel.
    #[serde(default)]
    pub konto: Option<String>,
    /// Why the payment goes on `konto`; kept with the Buchung.
    #[serde(default)]
    #[serde(rename = "rationale")]
    pub begruendung: Option<String>,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "ZahlungsplanVermerkt")]
pub struct Vermerkt {
    pub zeile: Line,
    /// The Säumniszuschlag to expect when credited after the Schonfrist (§ 240 AO).
    pub saeumniszuschlag: Option<Betrag>,
}

async fn zeile_im_plan(ctx: &mut Ctx, jahr: i32, schluessel: &str) -> Result<Line, Error> {
    plan(ctx, jahr)
        .await?
        .zeilen
        .into_iter()
        .find(|z| z.schluessel == schluessel)
        .ok_or_else(|| {
            Error::new(Code::NotFound, "no such row of the payment plan").de("Diese Zahlung steht nicht im Plan.")
        })
}

/// A final payment of a previous year against its Rückstellung (kb jahresabschluss/abschlussbuchungen.md,
/// section 9, "Abschlusszahlung für ein Vorjahr"), on the Konten of the rule data mapped to `plan`.
pub struct Abschlusszahlung {
    pub rueckstellung: String,
    /// The debit lines beside the Bank: the Rückstellung up to its amount, an excess on the tax for
    /// previous years.
    pub soll: Vec<(String, Betrag)>,
    /// What stays on the Rückstellung after the payment.
    pub rest: Betrag,
    /// The income Konto a rest is released to; none where the rule data name none (asked).
    pub aufloesung: Option<String>,
}

pub fn abschlusszahlung(
    w: &Werte,
    plan: &decuma_buchhaltung::journal::Plan,
    steuerart: &str,
    betrag: Betrag,
    rueckstellung: Betrag,
) -> Result<Abschlusszahlung, Error> {
    let konto = |k: &str| -> Result<Option<String>, Error> {
        w.text_opt(&format!("{k}_{steuerart}"))
            .map(|r| plan.konto_der_regel(&r))
            .transpose()
    };
    let rs = konto("konto_bescheid")?.ok_or_else(|| internal("rule data lack the Konto of the Rückstellung"))?;
    let verbraucht = betrag.min(rueckstellung.max(Betrag::ZERO));
    let mut soll = vec![];
    if verbraucht > Betrag::ZERO {
        soll.push((rs.clone(), verbraucht));
    }
    if betrag > verbraucht {
        let v = konto("konto_vorjahr")?
            .ok_or_else(|| internal("rule data lack the Konto of the tax for previous years"))?;
        soll.push((v, betrag - verbraucht));
    }
    let rest = rueckstellung - verbraucht;
    Ok(Abschlusszahlung {
        rueckstellung: rs,
        soll,
        rest,
        aufloesung: if rest > Betrag::ZERO {
            konto("konto_aufloesung")?
        } else {
            None
        },
    })
}

/// "<Steuerkonto> an Bank" for a row, on the Konten of the rule data (SKR04, mapped to the
/// Kontenplan of the Betrieb). A kind the rule data do not name needs `konto`.
async fn buchen(
    ctx: &mut Ctx,
    z: &Line,
    datum: NaiveDate,
    bank: &str,
    beleg: Uuid,
    konto: Option<String>,
    begruendung: Option<&str>,
) -> Result<Uuid, Error> {
    use decuma_buchhaltung::journal::{self, Line as JZeile, Neu, Seite};
    let betrag = z.betrag.ok_or_else(|| {
        conflict(
            "this row has no amount yet",
            "Diese Zahlung hat noch keinen Betrag.",
            "Record and confirm the Vorauszahlungsbescheid.",
            "Vorauszahlungsbescheid erfassen",
        )
    })?;
    let b = decuma_buchhaltung::betrieb(ctx, None).await?;
    let kplan = journal::plan(ctx, b, datum, true).await?;
    let w = crate::kalender::werte(ctx, "zahlungen", datum).await?;
    let zeile = |konto: String, seite, betrag| JZeile {
        konto,
        seite,
        betrag,
        steuerschluessel: None,
        steuerschluessel_ab: None,
        rolle: None,
        meldedatum: None,
        bei_zahlung: false,
        leistung_meldedatum: None,
        kostenstelle_id: None,
    };
    let quelle = if z.art == "bank" { "meldung" } else { z.art.as_str() };
    let regel = |k: &str| w.text_opt(&format!("konto_{quelle}_{k}"));
    let text = match begruendung {
        Some(g) => format!("Zahlung {}, {}; Konto von Hand: {g}", z.bezeichnung, z.verwendungszweck),
        None => format!("Zahlung {}, {}", z.bezeichnung, z.verwendungszweck),
    };
    let mut zeilen = vec![];
    // The release of an unused Gewerbesteuerrückstellung, a second Buchung.
    let mut aufloesung = None;
    match (konto, regel(&z.steuerart)) {
        (Some(k), r) if z.art == "bank" => {
            let allowed = r.and_then(|r| kplan.konto_der_regel(&r).ok()).is_some_and(|r| r == k);
            if !allowed && kplan.konten.get(&k).is_some_and(|x| x.art == "steuer") {
                return Err(validation(
                    "a payment of the Finanzamt is never booked against a Vorsteuer or Umsatzsteuer Konto",
                    "Eine Zahlung des Finanzamts wird nie gegen ein Vorsteuer- oder Umsatzsteuerkonto gebucht.",
                )
                .next("Give the Konto of the Umsatzsteuer of that year, or leave konto out for the prepayments.")
                .next_de(
                    "Gib das Konto für die Umsatzsteuer jenes Jahres an, oder lass das Konto weg (Vorauszahlungen).",
                ));
            }
            let seite = if betrag > Betrag::ZERO {
                Seite::Soll
            } else {
                Seite::Haben
            };
            zeilen.push(zeile(k, seite, betrag.abs()));
        }
        (None, Some(k)) if z.art == "bank" => {
            let k = kplan.konto_der_regel(&k)?;
            // The claim (or debt) of the opening values: the net of every Umsatzsteuer Konto (kb, "Anfangsbestand auf
            // mehreren Umsatzsteuerkonten"; § 16 Abs. 2 Satz 1, § 18 Abs. 1 Satz 3 UStG), never booked against one
            // of them. Not what is not due yet or deductible in the following year.
            let ab = journal::eroeffnung(ctx, b, Some(datum)).await?;
            let period = bank_period(&z.schluessel).unwrap_or_default().to_string();
            // The Sondervorauszahlung 1/11 covers the last period of its year only (§ 48 Abs. 4 Satz 1 UStDV).
            let eleventh = (!["-12", "-Q4"].iter().any(|l| period.ends_with(l)))
                .then(|| kplan.konto_der_regel("3830").ok())
                .flatten();
            let steuerkonten: Vec<String> = kplan
                .konten
                .values()
                .filter(|x| Some(&x.nummer) != eleventh.as_ref())
                .filter(|x| {
                    x.art == "steuer" && !["nicht fällig", "Folgejahr"].iter().any(|w| x.bezeichnung.contains(w))
                })
                .map(|x| x.nummer.clone())
                .collect();
            let offen: Vec<(String, Betrag)> = sqlx::query_as(
                "select l.konto, sum(case when l.seite = 'soll' then l.betrag else -l.betrag end)
                   from buchungszeile l join buchung b on b.id = l.buchung_id
                  where b.betrieb_id = $1 and l.konto = any($2) and b.datum = $3 and b.erfassung -> 'saldenvortrag' is not null
                    and b.storno_von is null and not exists (select 1 from buchung s where s.storno_von = b.id)
                  group by 1 having sum(case when l.seite = 'soll' then l.betrag else -l.betrag end) <> 0 order by 1",
            )
            .bind(b)
            .bind(&steuerkonten)
            .bind(ab)
            .fetch_all(ctx.db())
            .await?;
            let erstattung = betrag < Betrag::ZERO;
            let net: Betrag = offen.iter().map(|x| x.1).sum();
            let net = if erstattung { net } else { -net };
            // What earlier rows of the bank took of it already (kb: at most up to the balance).
            let used: Betrag = sqlx::query_scalar(
                "select coalesce(sum(abs(u.betrag)), 0) from steuerzahlung s join bankumsatz u on u.id = s.bankumsatz_id
                  where s.art = 'bank' and u.buchungstag >= $1 and (u.betrag > 0) = $2",
            )
            .bind(ab)
            .bind(erstattung)
            .fetch_one(ctx.db())
            .await?;
            let net = net - used;
            // ponytail: the Konto of the Umsatzsteuer of earlier years is not in the Kontenrahmen yet; the person names it.
            if !offen.is_empty() && !period.starts_with(&datum.format("%Y-").to_string()) {
                let k: Vec<&str> = offen.iter().map(|x| x.0.as_str()).collect();
                return Err(validation(
                    format!("the opening values hold the Umsatzsteuer of the year before on {} (net {net}); this amount belongs to the Konto of the Umsatzsteuer of that year", k.join(", ")),
                    format!("Die Umsatzsteuer des Vorjahres steht im Anfangsbestand auf {} (Saldo {}); dieser Betrag gehört auf das Konto für die Umsatzsteuer des Vorjahres.", k.join(", "), decuma_commands::Sprache::De.eur(net)),
                )
                .next("Give that Konto (konto) and a Begründung, and rebook the opening balances to it (buchung.post).")
                .next_de("Gib dieses Konto mit einer Begründung an und buche die Anfangsbestände dorthin um."));
            }
            let gebucht: bool = sqlx::query_scalar(
                "select exists(select 1 from buchungszeile l join buchung x on x.id = l.buchung_id
                  where x.betrieb_id = $1 and l.steuerschluessel is not null
                    and (to_char(l.meldedatum, 'YYYY-MM') = $2 or to_char(l.meldedatum, 'YYYY-\"Q\"Q') = $2))",
            )
            .bind(b)
            .bind(&period)
            .fetch_one(ctx.db())
            .await?;
            let g = zahlung::gegenkonto(betrag.abs(), net, gebucht);
            let seite = if erstattung { Seite::Haben } else { Seite::Soll };
            zeilen.push(zeile(k, seite, betrag.abs()));
            if g.rueckfrage {
                let v = decuma_buchhaltung::eingang::vorgang_anlegen(ctx, b).await?;
                decuma_buchhaltung::reading::ask(
                    ctx,
                    v,
                    (
                        &format!("{}: neither an opening claim nor bookings of the period are there. Is the claim missing in the opening values (the year before), or bookings of this year?", z.bezeichnung),
                        &format!("{}: Es gibt weder einen Anspruch im Anfangsbestand noch Vorgänge des Zeitraums. Fehlt der Anspruch im Anfangsbestand (Vorjahr), oder fehlen Vorgänge dieses Jahres?", z.bezeichnung),
                    ),
                    &[
                        ("opening_claim_missing", "The opening claim is missing", "Der Anspruch im Anfangsbestand fehlt"),
                        ("bookings_missing", "Bookings of this year are missing", "Vorgänge dieses Jahres fehlen"),
                        ("other", "Neither", "Weder noch"),
                    ],
                    // A row of the bank is the payment of one bank line: `bank-<id>-<period>`.
                    z.schluessel.get(5..41).and_then(|u| u.parse().ok()),
                )
                .await?;
            }
        }
        (Some(k), _) => zeilen.push(zeile(k, Seite::Soll, betrag)),
        // A final payment of a previous year against its Rückstellung (kb jahresabschluss/abschlussbuchungen.md,
        // section 9): the Rückstellung up to its amount, an excess on the tax for previous years; an
        // unused rest is released for the Gewerbesteuer and asked for the others, never left silently.
        (None, Some(k)) if z.art == "bescheid" => {
            let k = kplan.konto_der_regel(&k)?;
            // From the latest Saldenvortrag on: the opening values carry the Rückstellung of the year before.
            let betrieb = decuma_buchhaltung::betrieb(ctx, None).await?;
            let ab = decuma_buchhaltung::journal::eroeffnung(ctx, betrieb, Some(datum)).await?;
            let rueckstellung: Betrag = sqlx::query_scalar(
                "select coalesce(sum(case when l.seite = 'haben' then l.betrag else -l.betrag end), 0)
                   from buchungszeile l join buchung b on b.id = l.buchung_id
                  where l.konto = $1 and b.datum <= $2 and ($3::date is null or b.datum >= $3)",
            )
            .bind(&k)
            .bind(datum)
            .bind(ab)
            .fetch_one(ctx.db())
            .await?;
            let a = abschlusszahlung(&w, &kplan, &z.steuerart, betrag, rueckstellung)?;
            zeilen.extend(a.soll.into_iter().map(|(k, b)| zeile(k, Seite::Soll, b)));
            if a.rest > Betrag::ZERO {
                let Some(ertrag) = a.aufloesung else {
                    let de = decuma_commands::Sprache::De;
                    let rest = a.rest;
                    return Err(validation(
                        format!("the payment {betrag} is below the Rückstellung {rueckstellung} on Konto {k}: how is the rest of {rest} released?"),
                        format!(
                            "Die Zahlung über {} ist kleiner als die Rückstellung über {} auf Konto {k}; offen ist, wie der Rest von {} aufgelöst wird.",
                            de.eur(betrag),
                            de.eur(rueckstellung),
                            de.eur(rest)
                        ),
                    )
                    .next("Book the release of the rest by hand, then record the payment with its Konto (konto) and a Begründung.")
                    .next_de("Buche die Auflösung des Rests von Hand und halte die Zahlung dann mit Konto und Begründung fest."));
                };
                aufloesung = Some((a.rueckstellung, ertrag, a.rest));
            }
        }
        (None, Some(k)) => {
            let soli = z.solidaritaetszuschlag.unwrap_or_default();
            zeilen.push(zeile(kplan.konto_der_regel(&k)?, Seite::Soll, betrag - soli));
            if soli > Betrag::ZERO {
                let k = regel("solidaritaetszuschlag")
                    .ok_or_else(|| internal("rule data lack the Konto of the Solidaritätszuschlag"))?;
                zeilen.push(zeile(kplan.konto_der_regel(&k)?, Seite::Soll, soli));
            }
        }
        (None, None) => {
            return Err(validation(
                format!("no Konto is set for a payment of kind {} ({})", z.art, z.steuerart),
                format!("Für diese Zahlung ({}) ist kein Konto festgelegt.", z.bezeichnung),
            )
            .next("Give the Konto of the tax (konto) and a Begründung.")
            .next_de("Gib das Konto an, auf das die Zahlung gehört, mit einer Begründung."));
        }
    }
    zeilen.push(zeile(
        bank.into(),
        if betrag > Betrag::ZERO {
            Seite::Haben
        } else {
            Seite::Soll
        },
        betrag.abs(),
    ));
    let neu = |text: String, zeilen| Neu {
        betrieb: b,
        datum,
        text,
        zeilen,
        belege: vec![beleg],
        vorgang: None,
        storno_von: None,
        korrektur_von: None,
        erfassung: None,
    };
    let (id, _) = journal::buchen(ctx, &kplan, neu(text, zeilen)).await?;
    if let Some((rs, ertrag, rest)) = aufloesung {
        journal::buchen(
            ctx,
            &kplan,
            neu(
                format!("Auflösung der nicht verbrauchten Rückstellung, {}", z.bezeichnung),
                vec![zeile(rs, Seite::Soll, rest), zeile(ertrag, Seite::Haben, rest)],
            ),
        )
        .await?;
    }
    Ok(id)
}

/// The record of a payment, with what it paid (art, Steuerart, Jahr) so that the year-end checks
/// find the final payment of a year: `art = 'bescheid'`, `steuerart`, `jahr` of the Bescheid.
async fn festhalten(
    ctx: &mut Ctx,
    z: &Line,
    gezahlt_am: NaiveDate,
    umsatz: Option<Uuid>,
    buchung: Option<Uuid>,
    konto: Option<&str>,
    begruendung: Option<&str>,
) -> Result<(), Error> {
    let actor = serde_json::to_value(&ctx.actor).map_err(internal)?;
    sqlx::query(
        "insert into steuerzahlung (mandant_id, schluessel, gezahlt_am, bankumsatz_id, buchung_id, actor, erfasst_am,
                                    art, steuerart, jahr, konto, begruendung)
         values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12)",
    )
    .bind(ctx.target.id())
    .bind(&z.schluessel)
    .bind(gezahlt_am)
    .bind(umsatz)
    .bind(buchung)
    .bind(actor)
    .bind(ctx.now)
    .bind(&z.art)
    .bind(&z.steuerart)
    .bind(z.jahr)
    .bind(konto)
    .bind(begruendung)
    .execute(ctx.db())
    .await?;
    Ok(())
}

fn schon_bezahlt() -> Error {
    conflict(
        "this payment is recorded already",
        "Diese Zahlung ist schon festgehalten.",
        "Nothing to do.",
        "Nichts zu tun",
    )
}

async fn vermerken(ctx: &mut Ctx, p: VermerkenPayload) -> Result<Vermerkt, Error> {
    let z = zeile_im_plan(ctx, p.jahr, &p.schluessel).await?;
    if z.zustand == "bezahlt" {
        return Err(schon_bezahlt());
    }
    if z.art == "bank" {
        ctx.decision_item(z.bezeichnung.clone(), z.betrag);
        if !ctx.decides_as_person() {
            return Err(Error::new(
                Code::NeedsHuman,
                "a person confirms the amount the bank shows for a Voranmeldung filed elsewhere",
            )
            .de("Den Betrag laut Bank zu einer außerhalb abgegebenen Voranmeldung bestätigt ein Mensch.")
            .next("Ask a person of the Mandant to reconcile this row.")
            .next_de("Bitte eine Person, diese Zeile abzugleichen."));
        }
        if p.bankumsatz_id.is_none() {
            return Err(validation(
                "this row is booked with its Bankumsatz",
                "Diese Zeile wird mit ihrem Bankumsatz gebucht.",
            )
            .next("Use tax_payment.reconcile with the Bankumsatz.")
            .next_de("Nutze den Abgleich mit dem Bankumsatz."));
        }
    }
    let begruendung = p.begruendung.as_deref().map(str::trim).filter(|g| !g.is_empty());
    if p.konto.is_some() {
        if matches!(ctx.actor, decuma_commands::Actor::Regel { .. }) {
            return Err(
                Error::new(Code::NotAllowed, "a Regel never chooses the Konto of a tax payment")
                    .de("Eine Regel wählt das Konto einer Steuerzahlung nie.")
                    .next("A person or an agent records the payment with the Konto and its Begründung.")
                    .next_de("Die Zahlung mit Konto und Begründung selbst festhalten"),
            );
        }
        if begruendung.is_none() {
            return Err(validation(
                "a Konto given by hand needs a Begründung",
                "Ein selbst gewähltes Konto braucht eine Begründung.",
            )
            .next("Say why the payment goes on this Konto (begruendung).")
            .next_de("Begründung angeben"));
        }
    }
    let buchung = if let Some(b) = p.buchung_id {
        // Booked by hand: linked, never booked twice.
        let da: bool = sqlx::query_scalar("select exists(select 1 from buchung where id = $1)")
            .bind(b)
            .fetch_one(ctx.db())
            .await?;
        if !da {
            return Err(Error::new(Code::NotFound, "no such Buchung").de("Diese Buchung gibt es nicht."));
        }
        Some(b)
    } else if z.art == "anmeldung" {
        // The withheld taxes of a distribution: distribution.post posted their payment.
        sqlx::query_scalar(
            "select buchungen[4] from ausschuettung where zufluss::text = $1 order by erfasst_am limit 1",
        )
        .bind(p.schluessel.trim_start_matches("kapest-"))
        .fetch_optional(ctx.db())
        .await?
    } else if let Some(u) = p.bankumsatz_id {
        let umsatz = decuma_buchhaltung::abgleich::offene(ctx)
            .await?
            .into_iter()
            .find(|x| x.umsatz_id == u)
            .ok_or_else(|| {
                conflict(
                    "this Bankumsatz is linked already",
                    "Dieser Bankumsatz ist schon zugeordnet.",
                    "Undo the link first (bank_transaction.unassign).",
                    "Zuordnung lösen",
                )
            })?;
        if z.art == "bank" && !z.schluessel.starts_with(&format!("bank-{u}-")) {
            return Err(validation(
                "this row is the payment of another Bankumsatz",
                "Diese Zeile gehört zu einem anderen Bankumsatz.",
            ));
        }
        if Some(-umsatz.betrag) != z.betrag {
            return Err(validation(
                format!("the Bankumsatz {} is not the payment {:?}", umsatz.betrag, z.betrag),
                format!(
                    "Der Bankumsatz über {} ist nicht diese Zahlung über {}.",
                    decuma_commands::Sprache::De.eur(umsatz.betrag),
                    z.betrag
                        .map(|b| decuma_commands::Sprache::De.eur(b))
                        .unwrap_or_default()
                ),
            ));
        }
        let bank: String = sqlx::query_scalar("select konto from bankkonto where id = $1")
            .bind(umsatz.bankkonto_id)
            .fetch_one(ctx.db())
            .await?;
        let id = buchen(
            ctx,
            &z,
            umsatz.buchungstag,
            &bank,
            umsatz.beleg_id,
            p.konto.clone(),
            begruendung,
        )
        .await?;
        decuma_buchhaltung::abgleich::an_buchung(ctx, u, id).await?;
        Some(id)
    } else {
        let bk = p.bankkonto_id.ok_or_else(|| {
            validation(
                "name the Bankkonto it was paid from, or the Bankumsatz",
                "Nenne das Bankkonto, von dem gezahlt wurde, oder den Bankumsatz.",
            )
        })?;
        let bank: String = sqlx::query_scalar("select konto from bankkonto where id = $1")
            .bind(bk)
            .fetch_optional(ctx.db())
            .await?
            .ok_or_else(|| Error::new(Code::NotFound, "no such Bankkonto").de("Dieses Bankkonto gibt es nicht."))?;
        let beleg = match p.beleg_id {
            Some(b) => b,
            None => {
                let e = decuma_buchhaltung::journal::EigenbelegEingabe {
                    begruendung:
                        "Zahlung an die Finanzbehörde nach dem Zahlungsplan; der Kontoauszug folgt mit dem Abgleich."
                            .into(),
                    empfaenger: z.empfaenger.clone(),
                    zweck: z.verwendungszweck.clone(),
                };
                let betrag = z.betrag.unwrap_or_default();
                decuma_buchhaltung::journal::eigenbeleg_anlegen(ctx, &e, p.gezahlt_am, betrag, None).await?
            }
        };
        Some(buchen(ctx, &z, p.gezahlt_am, &bank, beleg, p.konto.clone(), begruendung).await?)
    };
    festhalten(
        ctx,
        &z,
        p.gezahlt_am,
        p.bankumsatz_id,
        buchung,
        p.konto.as_deref(),
        begruendung,
    )
    .await?;
    let mut saeumniszuschlag = None;
    if let (Some(f), Some(b)) = (z.faellig.filter(|_| z.art != "bank"), z.betrag) {
        let w = crate::kalender::werte(ctx, "zahlungen", f).await?;
        // With a mandate the payment counts as made on the due day: no Säumniszuschlag.
        let weg = if z.lastschrift {
            zahlung::Weg::Lastschrift
        } else {
            zahlung::Weg::Ueberweisung
        };
        let s = zahlung::saeumniszuschlag(&w, b, f, None, p.gezahlt_am, weg, |d| fristen::verschieben(d, None).0);
        if s.saeumniszuschlag > Betrag::ZERO {
            let de = format!(
                "Gutschrift nach der Schonfrist: zu erwarten ist ein Säumniszuschlag von {} ({} angefangene Monate, 1 Prozent des auf 50 Euro abgerundeten Betrags; § 240 AO).",
                decuma_commands::Sprache::De.eur(s.saeumniszuschlag),
                s.angefangene_monate
            );
            ctx.warn(
                "payment_after_schonfrist",
                &format!(
                    "Credited after the Schonfrist: expect a Säumniszuschlag of {}.",
                    s.saeumniszuschlag
                ),
                &de,
            );
            saeumniszuschlag = Some(s.saeumniszuschlag);
        }
    }
    let zeile = zeile_im_plan(ctx, p.jahr, &p.schluessel).await?;
    Ok(Vermerkt {
        zeile,
        saeumniszuschlag,
    })
}

pub struct Vermerken;

impl Command for Vermerken {
    const NAME: &'static str = "tax_payment.record";
    const DESCRIPTION: &'static str = "Records a row of the payment plan as paid on a day and posts its payment Buchung (the Konto of the tax at Bank, from the rule data) from a Bankkonto or for an imported Bankumsatz, which it links; a Buchung made by hand is linked instead, never booked twice. A row is settled once. A credit after the Schonfrist warns with the Säumniszuschlag to expect.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = VermerkenPayload;
    type Output = Vermerkt;
    async fn handle(p: VermerkenPayload, ctx: &mut Ctx) -> Result<Vermerkt, Error> {
        vermerken(ctx, p).await
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AbgleichenPayload {
    #[serde(rename = "year")]
    pub jahr: i32,
    pub schluessel: String,
    #[serde(rename = "bank_transaction_id", alias = "umsatz_id")]
    pub umsatz_id: Uuid,
    /// For a row not recorded as paid yet: the day of the credit at the Finanzamt.
    #[serde(default)]
    #[serde(rename = "paid_on")]
    pub gezahlt_am: Option<NaiveDate>,
    #[serde(default)]
    pub konto: Option<String>,
    #[serde(default)]
    #[serde(rename = "rationale")]
    pub begruendung: Option<String>,
}

pub struct Abgleichen;

impl Command for Abgleichen {
    const NAME: &'static str = "tax_payment.reconcile";
    const DESCRIPTION: &'static str = "Links an imported Bankumsatz to a row of the payment plan. A row recorded as paid keeps its Buchung and gains the Bankumsatz (nothing is booked again); an open row is recorded as paid with its payment Buchung for the Bankumsatz. A second link is refused.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = AbgleichenPayload;
    type Output = Vermerkt;
    async fn handle(p: AbgleichenPayload, ctx: &mut Ctx) -> Result<Vermerkt, Error> {
        let z = zeile_im_plan(ctx, p.jahr, &p.schluessel).await?;
        if z.zustand == "offen" {
            // A row from a bank line carries its day.
            let gezahlt_am = p.gezahlt_am.or(z.faellig.filter(|_| z.art == "bank")).ok_or_else(|| {
                validation(
                    "give the day of the credit at the Finanzamt (gezahlt_am)",
                    "Gib den Tag der Gutschrift bei der Finanzbehörde an.",
                )
            })?;
            return vermerken(
                ctx,
                VermerkenPayload {
                    jahr: p.jahr,
                    schluessel: p.schluessel,
                    gezahlt_am,
                    bankkonto_id: None,
                    beleg_id: None,
                    bankumsatz_id: Some(p.umsatz_id),
                    buchung_id: None,
                    konto: p.konto,
                    begruendung: p.begruendung,
                },
            )
            .await;
        }
        if z.bankumsatz_id.is_some() {
            return Err(conflict(
                "a Bankumsatz is linked to this payment already",
                "Dieser Zahlung ist schon ein Bankumsatz zugeordnet.",
                "Undo that link first (bank_transaction.unassign).",
                "Zuordnung lösen",
            ));
        }
        let b = z.buchung_id.ok_or_else(|| {
            conflict(
                "this payment was recorded without a Buchung",
                "Diese Zahlung wurde ohne Buchung festgehalten.",
                "Link the Bankumsatz in the Abgleich of the bank.",
                "Bankumsatz im Bankabgleich zuordnen",
            )
        })?;
        decuma_buchhaltung::abgleich::an_buchung(ctx, p.umsatz_id, b).await?;
        Ok(Vermerkt {
            zeile: zeile_im_plan(ctx, p.jahr, &p.schluessel).await?,
            saeumniszuschlag: None,
        })
    }
}

pub struct EmpfaengerSetzen;

impl Command for EmpfaengerSetzen {
    const NAME: &'static str = "tax_payment.set_recipient";
    const DESCRIPTION: &'static str = "Records the recipient of a Steuerart from a day: Finanzamt or Gemeinde, the holiday Land of the recipient, whether a SEPA-Lastschriftmandat exists. With a mandate the rows of the plan are collected on the due day and no Säumniszuschlag is computed. The mandate itself is given outside the portal, for the Gewerbesteuer separately to the Gemeinde.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = Empfaenger;
    type Output = Vec<Empfaenger>;
    async fn handle(e: Empfaenger, ctx: &mut Ctx) -> Result<Vec<Empfaenger>, Error> {
        if !matches!(e.stelle.as_str(), "finanzamt" | "gemeinde") {
            return Err(validation(
                "stelle is finanzamt or gemeinde",
                "Die Stelle ist Finanzamt oder Gemeinde.",
            ));
        }
        if !steuerarten(ctx).await?.contains(&e.steuerart.as_str()) {
            return Err(validation(
                "steuerart: not a tax this Mandant pays (tax_payment.plan lists them under taxes)",
                "Diese Steuerart zahlt der Mandant nicht.",
            ));
        }
        let actor = serde_json::to_value(&ctx.actor).map_err(internal)?;
        sqlx::query(
            "insert into pflicht_angabe (mandant_id, id, schluessel, wert, actor, am) values ($1, $2, $3, $4, $5, $6)",
        )
        .bind(ctx.target.id())
        .bind(Uuid::new_v4())
        .bind(format!("empfaenger:{}", e.steuerart))
        .bind(serde_json::to_value(&e).map_err(internal)?)
        .bind(actor)
        .bind(ctx.now)
        .execute(ctx.db())
        .await?;
        if e.sepa_mandat {
            ctx.warn(
                "mandat_gesondert",
                "The SEPA-Lastschriftmandat is given separately, not through the ELSTER form; for the Gewerbesteuer to the Gemeinde.",
                "Das SEPA-Lastschriftmandat erteilst du gesondert, nicht mit dem ELSTER-Formular; für die Gewerbesteuer der Gemeinde.",
            );
        }
        let heute = ctx.heute();
        let alle = empfaenger_alle(ctx).await?;
        let mut v: Vec<Empfaenger> = vec![];
        for x in &alle {
            if !v.iter().any(|y| y.steuerart == x.steuerart)
                && let Some(y) = empfaenger_am(&alle, &x.steuerart, heute.max(e.gueltig_ab))
            {
                v.push(y.clone());
            }
        }
        Ok(v)
    }
}

// ---------- what the Bescheide still bring ----------

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AusblickPayload {
    /// The running year; the Abschlusszahlungen are those of the year before.
    #[serde(rename = "year")]
    pub jahr: i32,
    /// The difference between the projected Körperschaftsteuer and the fixed Vorauszahlungen above
    /// which the Hinweis "Anpassung vorbereiten" appears; set by the Mandant, no built-in value.
    #[serde(default)]
    pub schwelle: Option<Betrag>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Erwartet {
    pub steuerart: String,
    pub konto: String,
    /// The Steuerrückstellung of the Jahresabschluss: the Abschlusszahlung to expect.
    pub rueckstellung: Betrag,
    /// The Abschlusszahlung of a confirmed Jahresbescheid, once there is one.
    pub laut_bescheid: Option<Betrag>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Hochrechnung {
    /// The result before taxes on income booked from 1 January to `bis`.
    pub bis: NaiveDate,
    pub ergebnis_bisher: Betrag,
    #[serde(rename = "months")]
    pub monate: u32,
    /// Converted to twelve months: a figure of the books.
    pub ergebnis_jahr: Betrag,
    pub koerperschaftsteuer: Betrag,
    /// The Körperschaftsteuer-Vorauszahlungen fixed for the year (confirmed Vorauszahlungsbescheid).
    pub vorauszahlungen: Betrag,
    #[serde(rename = "difference")]
    pub differenz: Betrag,
    /// The assumptions the person confirms.
    pub annahmen: Vec<String>,
    /// "Anpassung vorbereiten" above the threshold.
    #[serde(rename = "notice")]
    pub hinweis: Option<String>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Ausblick {
    #[serde(rename = "year")]
    pub jahr: i32,
    pub abschlusszahlungen: Vec<Erwartet>,
    pub hochrechnung: Option<Hochrechnung>,
    /// A natürliche Person: the estimate of the year from her books and her statements
    /// (tax_payment.set_estimate_input), with the monthly reserve beside the Vorauszahlungen.
    pub income_tax: Option<crate::schaetzung::IncomeTaxEstimate>,
    /// Why the income tax estimate is withheld, with the next step.
    pub income_tax_question: Option<crate::schaetzung::EstimateQuestion>,
    /// A natürliche Person: her statements for the year, also while a question withholds the
    /// estimate (so they can be changed or taken back).
    pub estimate_inputs: Vec<crate::schaetzung::StoredInput>,
}

async fn ausblick(ctx: &mut Ctx, p: AusblickPayload) -> Result<Ausblick, Error> {
    use decuma_buchhaltung::journal;
    let vorjahr_ende = NaiveDate::from_ymd_opt(p.jahr - 1, 12, 31)
        .ok_or_else(|| validation("no such year", "Dieses Jahr gibt es nicht."))?;
    let b = decuma_buchhaltung::betrieb(ctx, None).await?;
    // A year before the rule data has no Rückstellungen to read.
    let kplan = journal::plan(ctx, b, vorjahr_ende, true).await.ok();
    let w = crate::kalender::werte(ctx, "zahlungen", vorjahr_ende).await.ok();
    // The Rückstellungen of the year before, from its opening on (kb jahresabschluss/abschlussbuchungen.md, section 9).
    let ab = journal::eroeffnung(ctx, b, Some(vorjahr_ende)).await?;
    let bescheide: Vec<Uuid> = sqlx::query_scalar(
        "select b.id from bescheid b join bescheid_bestaetigung c on c.bescheid_id = b.id where b.jahr = $1 and b.art = 'jahresbescheid'",
    )
    .bind(p.jahr - 1)
    .fetch_all(ctx.db())
    .await?;
    let mut laut: Vec<(String, Betrag)> = vec![];
    for id in bescheide {
        let x = crate::bescheide::laden(ctx, id).await?;
        laut.extend(
            x.zahlungen
                .iter()
                .filter(|z| z.bezeichnung.starts_with("Abschluss"))
                .map(|z| (z.steuer.clone(), z.betrag)),
        );
    }
    let mut abschlusszahlungen = vec![];
    for s in ["koerperschaftsteuer", "solidaritaetszuschlag", "gewerbesteuer"] {
        let (Some(kplan), Some(w)) = (&kplan, &w) else {
            break;
        };
        let Some(r) = w.text_opt(&format!("konto_bescheid_{s}")) else {
            continue;
        };
        let konto = kplan.konto_der_regel(&r)?;
        let rueckstellung: Betrag = sqlx::query_scalar(
            "select coalesce(sum(case when l.seite = 'haben' then l.betrag else -l.betrag end), 0)
               from buchungszeile l join buchung b on b.id = l.buchung_id
              where b.betrieb_id = $4 and l.konto = $1 and b.datum <= $2 and ($3::date is null or b.datum >= $3)",
        )
        .bind(&konto)
        .bind(vorjahr_ende)
        .bind(ab)
        .bind(b)
        .fetch_one(ctx.db())
        .await?;
        let laut_bescheid = laut.iter().find(|(x, _)| x == s).map(|(_, b)| *b);
        if rueckstellung.is_zero() && laut_bescheid.is_none() {
            continue;
        }
        abschlusszahlungen.push(Erwartet {
            steuerart: s.into(),
            konto,
            rueckstellung,
            laut_bescheid,
        });
    }
    // The projection of the running year: the result before taxes on income booked so far,
    // converted to twelve months, times the rate of the Körperschaftsteuer of the rule data.
    let heute = ctx.heute();
    let jan = NaiveDate::from_ymd_opt(p.jahr, 1, 1).unwrap_or(heute);
    // A natürliche Person owes no Körperschaftsteuer: her estimate is the income tax one (#207).
    let person = sqlx::query_scalar::<_, String>("select mandantenart from mandant")
        .fetch_one(ctx.db())
        .await?
        == "natuerliche_person";
    // The projection is one of the Körperschaftsteuer: none for a Mandant that owes none (a
    // Personengesellschaft; the natürliche Person has her income tax estimate).
    let kst_pflichtig = steuerarten(ctx).await?.contains(&"koerperschaftsteuer");
    let (income_tax, income_tax_question, estimate_inputs) = if person {
        let inputs = crate::schaetzung::inputs(ctx, p.jahr).await?;
        match crate::schaetzung::schaetzung(ctx, p.jahr, p.schwelle).await? {
            Ok(x) => (x, None, inputs),
            Err(q) => (None, Some(q), inputs),
        }
    } else {
        (None, None, vec![])
    };
    let hochrechnung = if kst_pflichtig && heute.year() == p.jahr && heute.month() > 1 {
        let bis = heute;
        let plan = journal::plan(ctx, b, bis, true).await?;
        let konten: Vec<String> = plan
            .konten
            .values()
            .filter(|k| matches!(k.art.as_str(), "ertrag" | "aufwand") && k.position.as_deref() != Some("guv.14"))
            .map(|k| k.nummer.clone())
            .collect();
        let saldo: Betrag = sqlx::query_scalar(
            "select coalesce(sum(case when l.seite = 'haben' then l.betrag else -l.betrag end), 0)
               from buchungszeile l join buchung b on b.id = l.buchung_id
              where b.betrieb_id = $1 and b.datum between $2 and $3 and l.konto = any($4)",
        )
        .bind(b)
        .bind(jan)
        .bind(bis)
        .bind(&konten)
        .fetch_one(ctx.db())
        .await?;
        // Whole months passed (the running month counts once it began).
        let monate = bis.month();
        let ergebnis_jahr = (saldo * Betrag::from(12) / Betrag::from(monate)).round_dp(2);
        match crate::antrag::kst_satz(ctx, p.jahr).await {
            Ok(satz) => {
                let kst = (ergebnis_jahr.max(Betrag::ZERO) * satz / Betrag::from(100)).round_dp(2);
                let plan_j = plan_lesen(ctx, p.jahr).await?;
                let vz: Betrag = plan_j
                    .zeilen
                    .iter()
                    .filter(|z| z.steuerart == "koerperschaftsteuer" && z.art == "vorauszahlung")
                    .filter_map(|z| Some(z.betrag? - z.solidaritaetszuschlag.unwrap_or_default()))
                    .sum();
                let differenz = kst - vz;
                let sp = ctx.sprache;
                let hinweis = p.schwelle.filter(|s| differenz.abs() > *s).map(|_| {
                    sp.pick(
                        "The projected tax differs from the fixed Vorauszahlungen by more than your threshold: prepare an Anpassung. That depends on your case.",
                        "Die hochgerechnete Steuer weicht um mehr als deine Schwelle von den festgesetzten Vorauszahlungen ab: Anpassung vorbereiten. Das hängt von deinem Fall ab.",
                    )
                    .to_string()
                });
                Some(Hochrechnung {
                    bis,
                    ergebnis_bisher: saldo,
                    monate,
                    ergebnis_jahr,
                    koerperschaftsteuer: kst,
                    vorauszahlungen: vz,
                    differenz,
                    annahmen: vec![
                        sp.pick(
                            "A figure of the books: the result booked so far, converted to twelve months.",
                            "Eine Zahl aus den Büchern: das bisher gebuchte Ergebnis, auf zwölf Monate hochgerechnet.",
                        )
                        .into(),
                        sp.pick(
                            "Without additions, deductions and loss carried forward; in an unusual year it depends on your case.",
                            "Ohne Hinzurechnungen, Kürzungen und Verlustvortrag; in einem ungewöhnlichen Jahr hängt sie von deinem Fall ab.",
                        )
                        .into(),
                    ],
                    hinweis,
                })
            }
            Err(_) => None,
        }
    } else {
        None
    };
    Ok(Ausblick {
        jahr: p.jahr,
        abschlusszahlungen,
        hochrechnung,
        income_tax,
        income_tax_question,
        estimate_inputs,
    })
}

pub struct AusblickLesen;

impl Command for AusblickLesen {
    const NAME: &'static str = "tax_payment.outlook";
    const DESCRIPTION: &'static str = "What the Bescheide still bring: the Abschlusszahlungen to expect for the year before (its Steuerrückstellungen, beside the Bescheid once confirmed), and the projection of the running year's Körperschaftsteuer from the books against the fixed Vorauszahlungen, with the Hinweis to prepare an Anpassung above the threshold the Mandant gives. For a natürliche Person instead the estimate of Einkommensteuer, Solidaritätszuschlag, Kirchensteuer and Gewerbesteuer from the completed months of her Betriebe (or her forecast) and the statements of tax_payment.set_estimate_input, each step with its norm and each assumption named, with the Vorauszahlungen still due on their dates and the estimated final payment per creditor spread over the months to December. An estimate, not a Bescheid.";
    const KIND: Kind = Kind::Query;
    type Payload = AusblickPayload;
    type Output = Ausblick;
    async fn handle(p: AusblickPayload, ctx: &mut Ctx) -> Result<Ausblick, Error> {
        ausblick(ctx, p).await
    }
}

/// The period in the key of a row from a bank line (`bank-<bank_transaction_id>-2026-04`).
fn bank_period(key: &str) -> Option<&str> {
    key.strip_prefix("bank-").filter(|k| k.len() == 44)?.get(37..)
}
