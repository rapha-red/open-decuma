//! Books 3: the Mahnwesen. Levels the Mandant sets, the case of one overdue Rechnung, the
//! Mahnung as a draft with its PDF, sending through the mail port, the interest of § 288 BGB by
//! the formula of kb `buchfuehrung/mahnung-und-verzug.md`, and the guard that holds a Mahnung
//! while a payment that may belong to the Rechnung waits (ADR 0029).

use chrono::{Datelike, Duration, NaiveDate};
use decuma_commands::liste::{Liste, Listenabfrage, Spalten};
use decuma_commands::{Code, Command, Ctx, Error, Freigabeklasse, Kind, Sprache};
use decuma_core::{Betrag, Uuid};
use rust_decimal::RoundingStrategy;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::automatik::{Ausgelassen, Posten};
use crate::eingang::Leer;
use crate::partner::Kundenart;
use crate::pdf::{BREITE, Dokument, RAND};
use crate::rechnung::{self, AndererWeg, RechnungDatei, Rechnungszeile, Roh, Zustellung, betrag_text, datum_text};
use crate::{actor_json, internal, json, not_found, validation};

#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Stufe {
    /// Days after the due date.
    pub tage: i32,
    #[serde(rename = "subject")]
    pub betreff: String,
    pub text: String,
    /// The Mandant's own amount; the law names none, so there is no default.
    #[serde(default)]
    pub gebuehr: Option<Betrag>,
}

#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MahnEinstellungen {
    pub stufen: Vec<Stufe>,
    pub verzugszinsen: bool,
    #[serde(default)]
    #[serde(rename = "sender_email")]
    pub absender_email: Option<String>,
    pub vor_dem_senden_bestaetigen: bool,
    pub automatisch_erstellen: bool,
    // Internal: kb mahnung-und-verzug.md, its convention as default.
    /// A convention the law leaves open: interest from the day after the Mahnung was received
    /// (false, the default) or from that day (true).
    #[serde(default)]
    pub zinsbeginn_am_zugangstag: bool,
    /// 365 days also in a leap year (default: 366 in a leap year).
    #[serde(default)]
    pub jahr_365: bool,
    /// The lump sum of § 288 Abs. 5 BGB counts as costs in the allocation of § 367 BGB.
    #[serde(default = "ja")]
    pub pauschale_als_kosten: bool,
    /// Claim the lump sum in the Mahnung (debtor no consumer); never booked by itself.
    #[serde(default)]
    pub pauschale_fordern: bool,
    /// Rechnungen to consumers name the 30-day rule (§ 286 Abs. 3 Satz 1 BGB).
    #[serde(default)]
    pub hinweis_30_tage: bool,
}

fn ja() -> bool {
    true
}

const PLATZHALTER: [&str; 9] = [
    "kunde",
    "nummer",
    "rechnungsdatum",
    "faellig_am",
    "offen",
    "gebuehr",
    "zinsen",
    "summe",
    "stufe",
];

impl Default for MahnEinstellungen {
    fn default() -> Self {
        Self {
            stufen: vec![Stufe {
                tage: 14,
                betreff: "Zahlungserinnerung zur Rechnung {nummer}".into(),
                text: "Guten Tag,\n\nunsere Rechnung {nummer} vom {rechnungsdatum} war am {faellig_am} fällig. Offen sind noch {offen} EUR. Bitte überweisen Sie den Betrag von {summe} EUR.\n\nMit freundlichen Grüßen".into(),
                gebuehr: None,
            }],
            verzugszinsen: false,
            absender_email: None,
            vor_dem_senden_bestaetigen: true,
            automatisch_erstellen: false,
            zinsbeginn_am_zugangstag: false,
            jahr_365: false,
            pauschale_als_kosten: true,
            pauschale_fordern: false,
            hinweis_30_tage: false,
        }
    }
}

pub(crate) async fn einstellungen(ctx: &mut Ctx) -> Result<MahnEinstellungen, Error> {
    let v: Option<Value> = sqlx::query_scalar("select einstellungen from mahnwesen")
        .fetch_optional(ctx.db())
        .await?;
    Ok(v.map(serde_json::from_value)
        .transpose()
        .map_err(internal)?
        .unwrap_or_default())
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct HinweisNorm {
    pub text: String,
    pub norm: String,
    pub quelle_url: String,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Basiszins {
    pub satz: Betrag,
    #[serde(rename = "valid_from")]
    pub gueltig_ab: NaiveDate,
    pub quelle_url: String,
    pub abgerufen_am: NaiveDate,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Beispiele {
    pub gebuehr: String,
    pub text: String,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Mahnwesen {
    #[serde(flatten)]
    pub einstellungen: MahnEinstellungen,
    pub platzhalter: Vec<String>,
    #[serde(rename = "examples")]
    pub beispiele: Beispiele,
    #[serde(rename = "notices")]
    pub hinweise: Vec<HinweisNorm>,
    pub basiszins: Option<Basiszins>,
    /// Why the automatic drafts are paused (`downgrade`), else null; the settings above stay.
    #[serde(rename = "paused_by")]
    pub pausiert_durch: Option<String>,
}

async fn mahnwesen(ctx: &mut Ctx) -> Result<Mahnwesen, Error> {
    let einstellungen = einstellungen(ctx).await?;
    let pausiert_durch = pause(ctx).await?.0;
    let heute = ctx.heute();
    let basiszins = zinsdaten(ctx, heute).await.ok().and_then(|z| {
        z.satz(heute).map(|(ab, satz)| Basiszins {
            satz,
            gueltig_ab: ab,
            quelle_url: z.quelle_url.clone(),
            abgerufen_am: z.abgerufen_am,
        })
    });
    let h = |text: &str, norm: &str, url: &str| HinweisNorm {
        text: text.into(),
        norm: norm.into(),
        quelle_url: url.into(),
    };
    // kb buchfuehrung/mahnung-und-verzug.md, "Ergebnis" and "Folgen für die Software".
    Ok(Mahnwesen {
        einstellungen,
        pausiert_durch,
        platzhalter: PLATZHALTER.iter().map(|p| format!("{{{p}}}")).collect(),
        beispiele: Beispiele {
            gebuehr: "5.00".into(),
            text: MahnEinstellungen::default().stufen[0].text.clone(),
        },
        hinweise: vec![
            h(
                "Verzugszinsen gibt es nur während des Verzugs: Basiszinssatz plus 5 Prozentpunkte, bei Entgeltforderungen ohne Beteiligung eines Verbrauchers plus 9 Prozentpunkte.",
                "§ 286, § 288 Abs. 1 und 2 BGB",
                "https://www.gesetze-im-internet.de/bgb/__288.html",
            ),
            h(
                "Mahnkosten sind nur als Schaden aus dem Verzug ersatzfähig; das Gesetz nennt keinen Betrag. Kosten vor Eintritt des Verzugs, etwa der ersten Mahnung, sind kein Verzugsschaden.",
                "§ 280 Abs. 1 und 2, § 286 BGB",
                "https://www.gesetze-im-internet.de/bgb/__280.html",
            ),
            h(
                "Verzugszinsen und Mahngebühren sind Schadensersatz: ohne Umsatzsteuer, in keiner Kennzahl der Voranmeldung.",
                "Abschnitt 1.3 Abs. 6 UStAE",
                "https://www.bundesfinanzministerium.de/Content/DE/Downloads/BMF_Schreiben/Steuerarten/Umsatzsteuer/Umsatzsteuer-Anwendungserlass/Umsatzsteuer-Anwendungserlass-aktuell.pdf?__blob=publicationFile",
            ),
            h(
                "Von Zinsen sind keine Verzugszinsen zu zahlen.",
                "§ 289 Satz 1 BGB",
                "https://www.gesetze-im-internet.de/bgb/__289.html",
            ),
        ],
        basiszins,
    })
}

pub struct EinstellungenLesen;

impl Command for EinstellungenLesen {
    const NAME: &'static str = "dunning.settings";
    const DESCRIPTION: &'static str = "The Mahnwesen of the Mandant: levels, fees, interest, confirmation and automatic drafts, with what may be charged under the law and the Basiszinssatz of today.";
    const KIND: Kind = Kind::Query;
    type Payload = Leer;
    type Output = Mahnwesen;
    async fn handle(_: Leer, ctx: &mut Ctx) -> Result<Mahnwesen, Error> {
        mahnwesen(ctx).await
    }
}

pub struct Einstellen;

impl Command for Einstellen {
    const NAME: &'static str = "dunning.configure";
    const DESCRIPTION: &'static str = "Set the Mahnwesen: 1 to 4 levels (days after the due date, subject, text with placeholders, optional fee), optional interest, sender, confirmation before sending, automatic drafts.";
    // Administration (security review of api-fix): it sets what the installation later mails
    // customers by itself, with its text and Reply-To.
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::Administration);
    type Payload = MahnEinstellungen;
    type Output = Mahnwesen;
    async fn handle(e: MahnEinstellungen, ctx: &mut Ctx) -> Result<Mahnwesen, Error> {
        if e.stufen.is_empty() || e.stufen.len() > 4 {
            return Err(validation("1 to 4 levels", "1 bis 4 Stufen."));
        }
        let mut vorher = 0;
        for s in &e.stufen {
            if s.tage < 1 || s.tage <= vorher {
                return Err(validation(
                    "the days of the levels are 1 or more and increase",
                    "Die Tage der Stufen sind mindestens 1 und steigen.",
                ));
            }
            vorher = s.tage;
            if s.gebuehr.is_some_and(|g| g < Betrag::ZERO) {
                return Err(validation("a fee is not negative", "Eine Gebühr ist nicht negativ."));
            }
            for teil in [&s.text, &s.betreff] {
                for (i, _) in teil.match_indices('{') {
                    let name = teil[i + 1..].split('}').next().unwrap_or_default();
                    if !PLATZHALTER.contains(&name) {
                        return Err(validation(
                            format!("unknown placeholder {{{name}}}; known: {}", PLATZHALTER.join(", ")),
                            format!(
                                "Unbekannter Platzhalter {{{name}}}; bekannt: {}",
                                PLATZHALTER.join(", ")
                            ),
                        ));
                    }
                }
            }
        }
        // Verzug arises by the first Mahnung (§ 286 Abs. 1 BGB, the only way this build uses):
        // its own cost is incurred before Verzug and is no Verzugsschaden (§ 280 Abs. 2 BGB).
        if e.stufen[0].gebuehr.is_some_and(|g| g > Betrag::ZERO) {
            ctx.warn(
                "fee_before_arrears",
                "The first level carries a fee: Verzug begins with this Mahnung, so its cost is no damage from Verzug (§ 280 Abs. 2, § 286 Abs. 1 BGB).",
                "Die erste Stufe hat eine Gebühr: der Verzug beginnt erst mit dieser Mahnung, ihre Kosten sind daher kein Verzugsschaden (§ 280 Abs. 2, § 286 Abs. 1 BGB).",
            );
        }
        sqlx::query(
            "insert into mahnwesen (mandant_id, einstellungen) values ($1, $2)
             on conflict (mandant_id) do update set einstellungen = $2",
        )
        .bind(ctx.target.id())
        .bind(json(&e)?)
        .execute(ctx.db())
        .await?;
        if e.automatisch_erstellen {
            crate::serie::takt_melden(ctx).await?;
        }
        mahnwesen(ctx).await
    }
}

/// The stop action of the Mahnwesen: no more automatic drafts; the levels, open Mahnfälle and
/// drafts stay as they are.
pub struct Ausschalten;

impl Command for Ausschalten {
    const NAME: &'static str = "dunning.disable";
    const ANHALTEN: bool = true;
    const DESCRIPTION: &'static str =
        "Switch the automatic Mahnung drafts off; the settings, open Mahnfälle and drafts stay.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = Leer;
    type Output = Mahnwesen;
    async fn handle(_: Leer, ctx: &mut Ctx) -> Result<Mahnwesen, Error> {
        sqlx::query(
            "update mahnwesen set einstellungen = jsonb_set(einstellungen, '{automatisch_erstellen}', 'false')
             where mandant_id = $1",
        )
        .bind(ctx.target.id())
        .execute(ctx.db())
        .await?;
        mahnwesen(ctx).await
    }
}

// ---------- interest ----------

/// The Basiszinssatz entries of the rule data (art `zins`, kennung `basiszins`).
pub struct Zinsdaten {
    pub eintraege: Vec<(NaiveDate, Betrag)>,
    pub aufschlag_verbraucher: Betrag,
    pub aufschlag_unternehmer: Betrag,
    /// § 288 Abs. 5 BGB.
    pub pauschale: Option<Betrag>,
    pub quelle_url: String,
    pub abgerufen_am: NaiveDate,
}

impl Zinsdaten {
    /// The rate in effect on a day: the newest entry from that day back, for six months only
    /// (§ 247 Abs. 1 BGB: it changes on 1 January and 1 July).
    pub fn satz(&self, tag: NaiveDate) -> Option<(NaiveDate, Betrag)> {
        self.eintraege
            .iter()
            .rev()
            .find(|(ab, _)| *ab <= tag)
            .filter(|(ab, _)| tag < ab.checked_add_months(chrono::Months::new(6)).unwrap_or(*ab))
            .copied()
    }
}

#[derive(Deserialize)]
pub struct ZinsEintrag {
    pub schluessel: String,
    pub satz: Betrag,
}

pub(crate) async fn zinsdaten(ctx: &mut Ctx, tag: NaiveDate) -> Result<Zinsdaten, Error> {
    let v = crate::regeln::version(ctx, "zins", "basiszins", tag).await?;
    Zinsdaten::aus(v.eintraege()?, v.quelle_url.clone(), v.abgerufen_am)
}

impl Zinsdaten {
    /// From the entries of the rule file (art `zins`, kennung `basiszins`).
    pub fn aus(e: Vec<ZinsEintrag>, quelle_url: String, abgerufen_am: NaiveDate) -> Result<Zinsdaten, Error> {
        let get = |k: &str| {
            e.iter()
                .find(|x| x.schluessel == k)
                .map(|x| x.satz)
                .ok_or_else(|| internal(format!("zins basiszins has no {k}")))
        };
        let mut eintraege: Vec<(NaiveDate, Betrag)> = e
            .iter()
            .filter_map(|x| x.schluessel.parse::<NaiveDate>().ok().map(|d| (d, x.satz)))
            .collect();
        eintraege.sort();
        Ok(Zinsdaten {
            eintraege,
            aufschlag_verbraucher: get("aufschlag_verbraucher")?,
            aufschlag_unternehmer: get("aufschlag_unternehmer")?,
            pauschale: get("pauschale").ok(),
            quelle_url,
            abgerufen_am,
        })
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
pub struct Abschnitt {
    pub von: NaiveDate,
    pub bis: NaiveDate,
    pub tage: i64,
    pub basiszins: Option<Betrag>,
    pub aufschlag: Betrag,
    pub satz: Option<Betrag>,
    pub grundlage: Betrag,
    #[serde(rename = "amount")]
    pub betrag: Option<Betrag>,
}

// The conventions of kb buchfuehrung/mahnung-und-verzug.md (Mandant settings, ADR 0029).
const ZINS_HINWEIS: &str = "Zinsberechnung: erster Zinstag der Tag nach dem Ereignis, das den Verzug auslöst (Zahlungstermin, Ablauf der 30 Tage oder Zugang der Mahnung, hier ihr Versandtag), letzter Zinstag der Tag der Zahlung oder der Mahnung, Tage einschließlich, Jahr mit 365 Tagen (366 im Schaltjahr), je Abschnitt kaufmännisch auf Cent gerundet; eine Zahlung tilgt zuerst Kosten, dann Zinsen, dann die Hauptforderung (§ 367 Abs. 1 BGB).";

/// One payment allocated by § 367 Abs. 1 BGB: costs, then interest, then the main claim.
#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
pub struct Anrechnung {
    #[serde(rename = "date")]
    pub datum: NaiveDate,
    #[serde(rename = "payment")]
    pub zahlung: Betrag,
    pub kosten: Betrag,
    pub zinsen: Betrag,
    pub hauptforderung: Betrag,
}

#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
pub struct Zinsaufstellung {
    /// None when a section has no Basiszinssatz in the rule data.
    #[serde(rename = "amount")]
    pub betrag: Option<Betrag>,
    pub ab: Option<NaiveDate>,
    pub abschnitte: Vec<Abschnitt>,
    #[serde(rename = "notice")]
    pub hinweis: String,
    /// The payments in Verzug as allocated (a proposal; § 366 Abs. 1 BGB: a payment the payer
    /// assigned to this Rechnung).
    #[serde(default)]
    pub anrechnung: Vec<Anrechnung>,
    /// What remains open after the allocation: main claim, interest, costs.
    #[serde(default)]
    pub hauptforderung: Option<Betrag>,
    #[serde(default)]
    pub zinsen_offen: Option<Betrag>,
    #[serde(default)]
    pub kosten_offen: Betrag,
}

/// What starts the Verzug of a Rechnung (§ 286 BGB; kb buchfuehrung/mahnung-und-verzug.md).
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Verzugslage {
    pub faellig: NaiveDate,
    /// The due date was agreed as a calendar date (§ 286 Abs. 2 Nr. 1 BGB).
    #[serde(default)]
    pub kalendertermin: bool,
    /// Receipt of the Rechnung (the product takes the day of its delivery).
    #[serde(default)]
    pub zugang_rechnung: Option<NaiveDate>,
    #[serde(default)]
    pub verbraucher: bool,
    /// The Rechnung pointed a consumer to the 30-day rule (§ 286 Abs. 3 Satz 1 Halbsatz 2 BGB).
    #[serde(default)]
    pub hinweis_30_tage: bool,
    /// Receipt of the first Mahnung after the due date (the day of sending).
    #[serde(default)]
    pub mahnung_zugang: Option<NaiveDate>,
}

/// The first day of Verzug and of interest, and why: the earliest of the calendar date, the
/// 30-day rule (for a consumer only with the note) and the Mahnung; each from the day after the
/// event (§ 187 Abs. 1, § 188 Abs. 1 BGB as the kb applies them). `ereignistag`: the Mandant's
/// convention to count interest from the day the Mahnung was received.
pub fn verzugsbeginn(v: &Verzugslage, ereignistag: bool) -> Option<(NaiveDate, &'static str)> {
    let tag = Duration::days(1);
    let mut k: Vec<(NaiveDate, &'static str)> = vec![];
    if v.kalendertermin {
        k.push((v.faellig + tag, "kalendertermin"));
    }
    if let Some(z) = v.zugang_rechnung
        && (!v.verbraucher || v.hinweis_30_tage)
    {
        k.push((z.max(v.faellig) + Duration::days(31), "dreissig_tage"));
    }
    if let Some(m) = v.mahnung_zugang.filter(|m| *m >= v.faellig) {
        k.push((if ereignistag { m } else { m + tag }, "mahnung"));
    }
    k.into_iter().min()
}

/// Interest per section of kb `buchfuehrung/mahnung-und-verzug.md`: Betrag x (Basiszinssatz +
/// Aufschlag) x Tage / Tage des Jahres; a new section on each 1 January and 1 July and after
/// each payment; each section rounded to the cent. From `ab` to `bis`, both inclusive. A payment
/// pays the costs incurred by its day first, then the interest so far, then the main claim (§ 367
/// Abs. 1 BGB); only the main claim bears interest (§ 289 Satz 1 BGB). `jahr_365`: the Mandant's
/// convention of 365 days also in a leap year.
#[allow(clippy::too_many_arguments)]
pub fn zinsen(
    grundlage: Betrag,
    zahlungen: &[(NaiveDate, Betrag)],
    ab: NaiveDate,
    bis: NaiveDate,
    aufschlag: Betrag,
    daten: &Zinsdaten,
    kosten: &[(NaiveDate, Betrag)],
    jahr_365: bool,
) -> Zinsaufstellung {
    let mut abschnitte = vec![];
    let mut anrechnung = vec![];
    let mut von = ab;
    let mut rest = grundlage
        - zahlungen
            .iter()
            .filter(|(d, _)| *d < ab)
            .map(|(_, b)| *b)
            .sum::<Betrag>();
    let (mut zinsen_offen, mut kosten_bezahlt) = (Betrag::ZERO, Betrag::ZERO);
    while von <= bis && rest > Betrag::ZERO {
        let halbjahr_ende = if von.month() <= 6 {
            NaiveDate::from_ymd_opt(von.year(), 6, 30)
        } else {
            NaiveDate::from_ymd_opt(von.year(), 12, 31)
        }
        .expect("date");
        let zahlung = zahlungen
            .iter()
            .map(|(d, _)| *d)
            .filter(|d| *d >= von && *d <= bis)
            .min();
        let ende = [Some(halbjahr_ende), Some(bis), zahlung]
            .into_iter()
            .flatten()
            .min()
            .expect("end");
        let tage = (ende - von).num_days() + 1;
        let jahrestage = if !jahr_365 && NaiveDate::from_ymd_opt(von.year(), 2, 29).is_some() {
            366
        } else {
            365
        };
        let basis = daten.satz(von).map(|(_, s)| s);
        let satz = basis.map(|b| b + aufschlag);
        let betrag = satz.map(|s| {
            (rest * s / Betrag::ONE_HUNDRED * Betrag::from(tage) / Betrag::from(jahrestage))
                .round_dp_with_strategy(2, RoundingStrategy::MidpointAwayFromZero)
        });
        zinsen_offen += betrag.unwrap_or_default();
        abschnitte.push(Abschnitt {
            von,
            bis: ende,
            tage,
            basiszins: basis,
            aufschlag,
            satz,
            grundlage: rest,
            betrag,
        });
        for (d, z) in zahlungen.iter().filter(|(d, _)| *d == ende) {
            let faellige_kosten: Betrag = kosten.iter().filter(|(k, _)| k <= d).map(|(_, b)| *b).sum();
            let k = (*z).min(faellige_kosten - kosten_bezahlt).max(Betrag::ZERO);
            let zi = (*z - k).min(zinsen_offen);
            let h = (*z - k - zi).min(rest);
            kosten_bezahlt += k;
            zinsen_offen -= zi;
            rest -= h;
            anrechnung.push(Anrechnung {
                datum: *d,
                zahlung: *z,
                kosten: k,
                zinsen: zi,
                hauptforderung: h,
            });
        }
        von = ende + Duration::days(1);
    }
    let betrag = abschnitte.iter().map(|a| a.betrag).sum::<Option<Betrag>>();
    let kosten_bis: Betrag = kosten.iter().filter(|(k, _)| *k <= bis).map(|(_, b)| *b).sum();
    let hinweis = if jahr_365 {
        ZINS_HINWEIS.replace("Jahr mit 365 Tagen (366 im Schaltjahr)", "Jahr mit 365 Tagen")
    } else {
        ZINS_HINWEIS.to_string()
    };
    Zinsaufstellung {
        hinweis: if betrag.is_none() {
            format!(
                "{hinweis} Für einen Zeitraum liegt der Basiszinssatz noch nicht vor; diese Zinsen werden nach der Aktualisierung berechnet."
            )
        } else {
            hinweis
        },
        zinsen_offen: betrag.map(|_| zinsen_offen),
        betrag,
        ab: Some(ab),
        abschnitte,
        anrechnung,
        hauptforderung: Some(rest),
        kosten_offen: kosten_bis - kosten_bezahlt,
    }
}

fn keine_zinsen(hinweis: &str) -> Zinsaufstellung {
    Zinsaufstellung {
        betrag: Some(Betrag::ZERO),
        ab: None,
        abschnitte: vec![],
        hinweis: hinweis.into(),
        anrechnung: vec![],
        hauptforderung: None,
        zinsen_offen: Some(Betrag::ZERO),
        kosten_offen: Betrag::ZERO,
    }
}

// ---------- the case ----------

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct Mahnung {
    pub mahnung_id: Uuid,
    #[serde(rename = "invoice_id")]
    pub rechnung_id: Uuid,
    #[serde(rename = "level")]
    pub stufe: i32,
    #[serde(rename = "state")]
    pub zustand: String,
    #[serde(rename = "subject")]
    pub betreff: String,
    pub text: String,
    pub offen: Betrag,
    pub gebuehr: Betrag,
    pub gebuehren_bisher: Betrag,
    pub zinsen: Zinsaufstellung,
    #[serde(rename = "total")]
    pub summe: Betrag,
    #[serde(rename = "file")]
    pub datei: RechnungDatei,
    #[serde(rename = "dispatch")]
    pub zustellung: Option<Zustellung>,
    #[serde(rename = "created_at")]
    pub erstellt_am: chrono::DateTime<chrono::Utc>,
    #[serde(rename = "created_by")]
    pub erstellt_von: Value,
    #[serde(rename = "sent_on")]
    pub gesendet_am: Option<NaiveDate>,
}

type MahnRow = (
    Uuid,
    Uuid,
    i32,
    String,
    String,
    String,
    Betrag,
    Betrag,
    Betrag,
    Value,
    Betrag,
    Vec<u8>,
    chrono::DateTime<chrono::Utc>,
    Value,
    Option<NaiveDate>,
);

async fn mahnungen(ctx: &mut Ctx, rechnung: Option<Uuid>) -> Result<Vec<Mahnung>, Error> {
    let rows: Vec<MahnRow> = sqlx::query_as(
        "select id, rechnung_id, stufe, zustand, betreff, text, offen, gebuehr, gebuehren_bisher, zinsen, summe, datei,
           erstellt_am, erstellt_von, gesendet_am from mahnung where $1::uuid is null or rechnung_id = $1
         order by erstellt_am desc, id",
    )
    .bind(rechnung)
    .fetch_all(ctx.db())
    .await?;
    let zust = rechnung::zustellungen(ctx).await?;
    rows.into_iter()
        .map(|r| {
            Ok(Mahnung {
                zustellung: zust.iter().rfind(|z| z.1 == Some(r.0)).map(|z| z.2.clone()),
                mahnung_id: r.0,
                rechnung_id: r.1,
                stufe: r.2,
                zustand: r.3,
                betreff: r.4,
                text: r.5,
                offen: r.6,
                gebuehr: r.7,
                gebuehren_bisher: r.8,
                zinsen: serde_json::from_value(r.9).map_err(internal)?,
                summe: r.10,
                datei: RechnungDatei {
                    art: "pdf".into(),
                    hash: hex::encode(&r.11),
                    medientyp: "application/pdf".into(),
                    name: format!("mahnung-{}.pdf", r.2),
                },
                erstellt_am: r.12,
                erstellt_von: r.13,
                gesendet_am: r.14,
            })
        })
        .collect()
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct NaechsteStufe {
    #[serde(rename = "level")]
    pub stufe: i32,
    #[serde(rename = "due_from")]
    pub faellig_ab: NaiveDate,
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct Aussetzung {
    #[serde(rename = "reason")]
    pub grund: String,
    pub am: chrono::DateTime<chrono::Utc>,
    pub von: Value,
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct Bankdaten {
    pub stand: Option<NaiveDate>,
    pub alt: bool,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Verzug {
    /// The first day of Verzug and interest.
    pub ab: NaiveDate,
    /// kalendertermin, dreissig_tage or mahnung (§ 286 Abs. 2 Nr. 1, Abs. 3, Abs. 1 BGB).
    #[serde(rename = "reason")]
    pub grund: String,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Mahnfall {
    /// Since when and why the Kunde is in Verzug; null while not.
    pub verzug: Option<Verzug>,
    /// § 288 Abs. 5 BGB for a debtor who is no consumer, once in Verzug: a proposal.
    pub pauschale: Option<Betrag>,
    /// Costs still open after the allocation (fees, the lump sum where claimed as costs).
    pub kosten_offen: Betrag,
    #[serde(rename = "invoice")]
    pub rechnung: Rechnungszeile,
    #[serde(rename = "state")]
    pub zustand: String,
    #[serde(rename = "level")]
    pub stufe: i32,
    #[serde(rename = "next_level")]
    pub naechste_stufe: Option<NaechsteStufe>,
    pub offen: Betrag,
    pub gebuehren: Betrag,
    pub zinsen: Zinsaufstellung,
    /// The whole claim: `offen`, `gebuehren` and the interest (none counts as zero).
    pub total_claim: Betrag,
    #[serde(rename = "draft")]
    pub entwurf: Option<Mahnung>,
    pub mahnungen: Vec<Mahnung>,
    pub aussetzung: Option<Aussetzung>,
    pub bankdaten: Bankdaten,
    #[serde(rename = "question")]
    pub rueckfrage: Option<crate::eingang::Rueckfrage>,
    #[serde(skip)]
    roh: Option<Box<Roh>>,
}

/// The Stand of the bank data: per open Bankkonto the last imported booking day, the oldest of
/// them; an open account without an imported line leaves it missing, and a payment recorded by
/// hand never counts (kb buchfuehrung/mahnung-und-verzug.md, "Vor dem Mahnen: Stand der
/// Bankdaten"; catalog op-verzug-012, -013).
async fn bankdaten_stand(ctx: &mut Ctx) -> Result<Option<NaiveDate>, Error> {
    Ok(sqlx::query_scalar(
        "select case when bool_or(s is null) then null else min(s) end from (select (select max(buchungstag) \
         from bankumsatz u where u.bankkonto_id = k.id) s from bankkonto k where k.geschlossen_am is null) x",
    )
    .fetch_one(ctx.db())
    .await?)
}

async fn faelle(ctx: &mut Ctx, nur: Option<Uuid>) -> Result<Vec<Mahnfall>, Error> {
    let e = einstellungen(ctx).await?;
    let lage = rechnung::lage(ctx).await?;
    let zeilen = rechnung::zeilen(ctx).await?;
    let alle = mahnungen(ctx, nur).await?;
    let aussetzungen: Vec<(Uuid, String, chrono::DateTime<chrono::Utc>, Value)> =
        sqlx::query_as("select rechnung_id, grund, am, von from mahnfall_aussetzung where aufgehoben_am is null")
            .fetch_all(ctx.db())
            .await?;
    let stand_bank = bankdaten_stand(ctx).await?;
    let heute = ctx.heute();
    let daten = zinsdaten(ctx, heute).await.ok();
    let mut out = vec![];
    for r in lage
        .roh
        .iter()
        .filter(|r| r.ausgestellt_am.is_some() && !matches!(r.art.as_str(), "storno" | "berichtigung"))
    {
        if nur.is_some_and(|n| n != r.id) {
            continue;
        }
        let s = lage.stand(r);
        let ms: Vec<Mahnung> = alle.iter().filter(|m| m.rechnung_id == r.id).cloned().collect();
        if nur.is_none() && s.zustand != "ueberfaellig" && ms.is_empty() {
            continue;
        }
        let geliefert: Vec<&Mahnung> = ms.iter().filter(|m| m.zustand == "gesendet").collect();
        let stufe = geliefert.len() as i32;
        let aussetzung = aussetzungen.iter().find(|a| a.0 == r.id).map(|a| Aussetzung {
            grund: a.1.clone(),
            am: a.2,
            von: a.3.clone(),
        });
        let faellig = r.faellig_am.unwrap_or(heute);
        let zustand = if matches!(s.zustand, "bezahlt" | "storniert") {
            "erledigt"
        } else if aussetzung.is_some() {
            "ausgesetzt"
        } else if stufe as usize >= e.stufen.len() {
            "alle_stufen_gesendet"
        } else {
            "offen"
        };
        let naechste_stufe = (zustand == "offen").then(|| NaechsteStufe {
            stufe: stufe + 1,
            faellig_ab: faellig + Duration::days(e.stufen[stufe as usize].tage.into()),
        });
        let kundenart = r.kunde.as_ref().and_then(|k| k.kundenart);
        let erste = geliefert.iter().filter_map(|m| m.gesendet_am).min();
        let verbraucher = kundenart == Some(Kundenart::Verbraucher);
        let lage_verzug = Verzugslage {
            faellig,
            kalendertermin: r.zahlungstermin_vereinbart,
            zugang_rechnung: s
                .zustellungen
                .iter()
                .find(|z| z.zustand != "zurueckgewiesen")
                .map(|z| z.datum),
            verbraucher,
            hinweis_30_tage: r.hinweise.iter().any(|h| h.code == "verzug_30_tage"),
            mahnung_zugang: erste,
        };
        let verzug = verzugsbeginn(&lage_verzug, e.zinsbeginn_am_zugangstag).filter(|(ab, _)| *ab <= heute);
        let pauschale = daten
            .as_ref()
            .and_then(|d| d.pauschale)
            .filter(|_| !verbraucher && verzug.is_some());
        let mut kosten: Vec<(NaiveDate, Betrag)> = geliefert
            .iter()
            .filter_map(|m| m.gesendet_am.map(|d| (d, m.gebuehr)))
            .collect();
        if let (Some(p), Some((ab, _)), true, true) = (pauschale, verzug, e.pauschale_fordern, e.pauschale_als_kosten) {
            kosten.push((ab, p));
        }
        let zinsen = match (e.verzugszinsen, verzug.map(|v| v.0), &daten) {
            (false, _, _) => keine_zinsen("Verzugszinsen sind im Mahnwesen ausgeschaltet."),
            (true, None, _) => keine_zinsen("Verzugszinsen laufen erst mit dem Verzug: ab dem Tag nach einem vereinbarten Zahlungstermin, nach Ablauf von 30 Tagen nach Fälligkeit und Zugang der Rechnung (bei Verbrauchern nur mit Hinweis in der Rechnung) oder nach Zugang einer Mahnung (§ 286 BGB)."),
            (true, Some(_), None) => Zinsaufstellung {
                betrag: None,
                ab: None,
                abschnitte: vec![],
                hinweis: "Für heute liegt der Basiszinssatz noch nicht vor; die Zinsen werden nach der Aktualisierung berechnet.".into(),
                anrechnung: vec![],
                hauptforderung: None,
                zinsen_offen: None,
                kosten_offen: Betrag::ZERO,
            },
            (true, Some(ab), Some(d)) => {
                let aufschlag = if kundenart == Some(Kundenart::Verbraucher) {
                    d.aufschlag_verbraucher
                } else {
                    d.aufschlag_unternehmer
                };
                let zahlungen = zahlungen_des_postens(ctx, r.posten_id()).await?;
                let brutto = rechnung::summen(&r.positionen).brutto;
                zinsen(brutto, &zahlungen, ab, heute, aufschlag, d, &kosten, e.jahr_365)
            }
        };
        let rueckfrage = offene_rueckfrage(ctx, r.id).await?;
        let gebuehren: Betrag = geliefert.iter().map(|m| m.gebuehr).sum();
        let gefordert = pauschale.filter(|_| e.pauschale_fordern).unwrap_or_default();
        // § 367 BGB: after an allocation the main claim and the costs are what it leaves open.
        let (offen, kosten_offen) = if zinsen.anrechnung.is_empty() {
            (s.offen, gebuehren + gefordert)
        } else {
            let extra = if e.pauschale_als_kosten {
                Betrag::ZERO
            } else {
                gefordert
            };
            (zinsen.hauptforderung.unwrap_or(s.offen), zinsen.kosten_offen + extra)
        };
        out.push(Mahnfall {
            verzug: verzug.map(|(ab, g)| Verzug { ab, grund: g.into() }),
            pauschale,
            kosten_offen,
            rechnung: zeilen
                .iter()
                .find(|z| z.rechnung_id == r.id)
                .cloned()
                .ok_or_else(|| internal("row"))?,
            zustand: zustand.into(),
            stufe,
            naechste_stufe,
            offen,
            gebuehren,
            total_claim: offen + gebuehren + zinsen.betrag.unwrap_or_default(),
            zinsen,
            entwurf: ms.iter().find(|m| m.zustand == "entwurf").cloned(),
            mahnungen: ms,
            aussetzung,
            bankdaten: Bankdaten {
                stand: stand_bank,
                alt: stand_bank.is_none_or(|d| d < faellig),
            },
            rueckfrage,
            roh: Some(Box::new(r.clone())),
        });
    }
    Ok(out)
}

async fn zahlungen_des_postens(ctx: &mut Ctx, posten: Option<Uuid>) -> Result<Vec<(NaiveDate, Betrag)>, Error> {
    Ok(sqlx::query_as(
        "select z.datum, z.betrag from zahlung z where z.posten_id = $1
           and not exists (select 1 from buchung s where s.storno_von = z.buchung_id) order by z.datum",
    )
    .bind(posten)
    .fetch_all(ctx.db())
    .await?)
}

async fn offene_rueckfrage(ctx: &mut Ctx, rechnung: Uuid) -> Result<Option<crate::eingang::Rueckfrage>, Error> {
    let id: Option<(Uuid, Uuid)> = sqlx::query_as(
        "select id, vorgang_id from rueckfrage where art = 'zahlung_vor_mahnung' and zustand = 'offen' and bezug->>'rechnung_id' = $1",
    )
    .bind(rechnung.to_string())
    .fetch_optional(ctx.db())
    .await?;
    let Some((id, vorgang)) = id else { return Ok(None) };
    let v = crate::eingang::vorgang(ctx, vorgang).await?;
    Ok(v.rueckfragen.into_iter().find(|r| r.rueckfrage_id == id))
}

pub(crate) async fn fall(ctx: &mut Ctx, rechnung: Uuid) -> Result<Mahnfall, Error> {
    rechnung::roh(ctx, rechnung).await?;
    faelle(ctx, Some(rechnung)).await?.pop().ok_or_else(|| {
        Error::new(Code::Conflict, "an Entwurf or a Stornorechnung has no Mahnung case")
            .de("Ein Entwurf oder eine Stornorechnung hat keinen Mahnfall.")
    })
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MahnfallId {
    #[serde(rename = "invoice_id")]
    pub rechnung_id: Uuid,
}

pub struct FallLesen;

impl Command for FallLesen {
    const NAME: &'static str = "dunning_case.get";
    const DESCRIPTION: &'static str = "The Mahnung case of one Rechnung: level, next level with its day, remainder, fees, interest, the draft, the history, suspension, the date of the last bank data and a waiting question.";
    const KIND: Kind = Kind::Query;
    type Payload = MahnfallId;
    type Output = Mahnfall;
    async fn handle(p: MahnfallId, ctx: &mut Ctx) -> Result<Mahnfall, Error> {
        fall(ctx, p.rechnung_id).await
    }
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct MahnSchritt {
    pub code: String,
    pub text: String,
    #[serde(rename = "date")]
    pub datum: Option<NaiveDate>,
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct Mahnzeile {
    #[serde(rename = "invoice_id")]
    pub rechnung_id: Uuid,
    #[serde(rename = "number")]
    pub nummer: Option<String>,
    #[serde(rename = "customer_id")]
    pub kunde_id: Uuid,
    #[serde(rename = "customer")]
    pub kunde: String,
    #[serde(rename = "due_on")]
    pub faellig_am: Option<NaiveDate>,
    pub tage_ueberfaellig: i64,
    #[serde(rename = "level")]
    pub stufe: String,
    #[serde(rename = "state")]
    pub zustand: String,
    #[serde(rename = "next_step")]
    pub naechster_schritt: MahnSchritt,
    pub offen: Betrag,
    pub gebuehren: Betrag,
    pub zinsen: Betrag,
}

fn zeile(f: &Mahnfall, heute: NaiveDate, en: bool) -> Mahnzeile {
    let t = |e: &str, d: &str| if en { e.to_string() } else { d.to_string() };
    let (code, text, datum) = match (f.zustand.as_str(), &f.rueckfrage, &f.entwurf, &f.naechste_stufe) {
        ("ausgesetzt", ..) => ("ausgesetzt", t("Suspended", "Ausgesetzt"), None),
        ("alle_stufen_gesendet", ..) => (
            "alle_stufen_gesendet",
            t("All levels sent", "Alle Stufen gesendet"),
            None,
        ),
        ("erledigt", ..) => ("keiner", t("Settled", "Erledigt"), None),
        (_, Some(_), ..) => (
            "rueckfrage",
            t(
                "A payment may belong: answer the Rückfrage",
                "Eine Zahlung könnte dazugehören: Rückfrage beantworten",
            ),
            None,
        ),
        (_, _, Some(_), _) => ("mahnung_senden", t("Send the Mahnung", "Mahnung senden"), None),
        (_, _, _, Some(n)) if n.faellig_ab <= heute => (
            "mahnung_erstellen",
            if en {
                format!("Create level {}", n.stufe)
            } else {
                format!("Stufe {} erstellen", n.stufe)
            },
            Some(n.faellig_ab),
        ),
        (_, _, _, Some(n)) => (
            "warten",
            if en {
                format!("Level {} on {}", n.stufe, n.faellig_ab)
            } else {
                format!("Stufe {} am {}", n.stufe, datum_text(n.faellig_ab))
            },
            Some(n.faellig_ab),
        ),
        _ => ("keiner", String::new(), None),
    };
    Mahnzeile {
        rechnung_id: f.rechnung.rechnung_id,
        nummer: f.rechnung.nummer.clone(),
        kunde_id: f.rechnung.kunde_id,
        kunde: f.rechnung.kunde.clone(),
        faellig_am: f.rechnung.faellig_am,
        tage_ueberfaellig: f.rechnung.faellig_am.map_or(0, |d| (heute - d).num_days().max(0)),
        stufe: f.stufe.to_string(),
        zustand: f.zustand.clone(),
        naechster_schritt: MahnSchritt {
            code: code.into(),
            text,
            datum,
        },
        offen: f.offen,
        gebuehren: f.gebuehren,
        zinsen: f.zinsen.betrag.unwrap_or_default(),
    }
}

const MAHNLISTE: Spalten = Spalten {
    text: &["number", "customer"],
    datum: Some("due_on"),
    kategorien: &["level", "customer_id", "state"],
    sortierbar: &["due_on", "tage_ueberfaellig", "offen"],
    csv: Some(&[
        "number",
        "customer",
        "due_on",
        "tage_ueberfaellig",
        "level",
        "state",
        "offen",
        "gebuehren",
        "zinsen",
    ]),
};

#[derive(Serialize, schemars::JsonSchema)]
pub struct MahnListe {
    #[serde(flatten)]
    pub liste: Liste<Mahnzeile>,
    #[serde(rename = "total_open")]
    pub summe_offen: Betrag,
    pub summe_gebuehren: Betrag,
    pub summe_zinsen: Betrag,
    #[serde(rename = "summe")]
    pub summe: Betrag,
}

pub struct ListeAbfrage;

impl Command for ListeAbfrage {
    const NAME: &'static str = "dunning_notice.list";
    const DESCRIPTION: &'static str = "Overdue Rechnungen and open Mahnung cases: due date, days overdue, level, next step with its day, remainder, fees and interest; sums over the filtered rows.";
    const KIND: Kind = Kind::Query;
    const COLUMNS: Option<&'static decuma_commands::liste::Spalten> = Some(&MAHNLISTE);
    type Payload = Listenabfrage;
    type Output = MahnListe;
    async fn handle(q: Listenabfrage, ctx: &mut Ctx) -> Result<MahnListe, Error> {
        let heute = ctx.heute();
        let en = ctx.sprache == Sprache::En;
        let zeilen: Vec<Mahnzeile> = faelle(ctx, None)
            .await?
            .iter()
            .filter(|f| f.zustand != "erledigt")
            .map(|f| zeile(f, heute, en))
            .collect();
        let (_, idx) = q.auswahl(&zeilen, &MAHNLISTE)?;
        let (mut o, mut g, mut z) = (Betrag::ZERO, Betrag::ZERO, Betrag::ZERO);
        for i in idx {
            o += zeilen[i].offen;
            g += zeilen[i].gebuehren;
            z += zeilen[i].zinsen;
        }
        Ok(MahnListe {
            liste: q.anwenden(zeilen, &MAHNLISTE)?,
            summe_offen: o,
            summe_gebuehren: g,
            summe_zinsen: z,
            summe: o + g + z,
        })
    }
}

// ---------- creating and sending ----------

fn konflikt(en: String, de: String, rechnung: Uuid) -> Error {
    Error::new(Code::Conflict, en)
        .de(de)
        .next(format!("Open the case: #/einnahmen/mahnungen/{rechnung}"))
        .next_de(format!("Zum Mahnfall: #/einnahmen/mahnungen/{rechnung}"))
}

/// An open credit Bankumsatz that may pay the Rechnung: the amount of the remainder, its number
/// in the reference, or the Kunde's name as the other side. Those answered "gehört nicht dazu"
/// for this Rechnung no longer hold it.
async fn passende_zahlung(ctx: &mut Ctx, f: &Mahnfall) -> Result<Option<(Uuid, Betrag, NaiveDate, String)>, Error> {
    type Umsatz = (Uuid, Betrag, NaiveDate, Option<String>, Option<String>);
    let rows: Vec<Umsatz> = sqlx::query_as(
        "select u.id, u.betrag, u.buchungstag, u.name, u.verwendungszweck from bankumsatz u
         where u.betrag > 0
           and not exists (select 1 from zuordnung z where z.umsatz_id = u.id
             and not exists (select 1 from zuordnung_loesung l where l.zuordnung_id = z.id))
           and not exists (select 1 from rueckfrage r where r.art = 'zahlung_vor_mahnung' and r.antwort = 'gehoert_nicht_dazu'
             and r.bezug->>'rechnung_id' = $1 and r.bezug->>'umsatz_id' = u.id::text)
         order by u.buchungstag, u.id",
    )
    .bind(f.rechnung.rechnung_id.to_string())
    .fetch_all(ctx.db())
    .await?;
    let ohne = |s: &str| {
        s.to_lowercase()
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect::<String>()
    };
    let nummer = f.rechnung.nummer.as_deref().map(ohne).unwrap_or_default();
    let kunde = f.rechnung.kunde.to_lowercase();
    Ok(rows
        .into_iter()
        .find(|(_, b, _, name, zweck)| {
            *b == f.offen
                || (!nummer.is_empty() && zweck.as_deref().is_some_and(|z| ohne(z).contains(&nummer)))
                || (!kunde.is_empty() && name.as_deref().is_some_and(|n| n.to_lowercase().contains(&kunde)))
        })
        .map(|(id, b, d, name, _)| (id, b, d, name.unwrap_or_default())))
}

fn zahlung_wartet(vorgang: Uuid) -> Error {
    Error::new(
        Code::Conflict,
        "a payment that may belong to this Rechnung waits; the Mahnung is held",
    )
    .de("Eine Zahlung, die zu dieser Rechnung gehören könnte, wartet; die Mahnung wird zurückgehalten.")
    .next(format!("Answer the Rückfrage about the payment: #/eingang/{vorgang}"))
    .next_de("Rückfrage zur Zahlung beantworten")
}

/// Holds the Mahnung when a payment may belong: raises the Rückfrage `zahlung_vor_mahnung` in a
/// transaction of its own, so it stays although the Command is refused.
async fn zahlung_pruefen(ctx: &mut Ctx, f: &Mahnfall) -> Result<(), Error> {
    if let Some(r) = &f.rueckfrage {
        let v: Uuid = sqlx::query_scalar("select vorgang_id from rueckfrage where id = $1")
            .bind(r.rueckfrage_id)
            .fetch_one(ctx.db())
            .await?;
        return Err(zahlung_wartet(v));
    }
    let Some((umsatz, betrag, tag, name)) = passende_zahlung(ctx, f).await? else {
        return Ok(());
    };
    let nummer = f.rechnung.nummer.clone().unwrap_or_default();
    let betrieb = f
        .roh
        .as_ref()
        .map(|r| r.betrieb_id)
        .ok_or_else(|| internal("case without Rechnung"))?;
    let vorgang = Uuid::new_v4();
    // A dry run answers as the Command would, without raising the Rückfrage.
    if ctx.dry_run {
        return Err(zahlung_wartet(vorgang));
    }
    let actor = actor_json(ctx)?;
    let m = ctx.target.id();
    let mut tx = decuma_commands::begin(&ctx.pool, ctx.target).await?;
    sqlx::query(
        "insert into vorgang (mandant_id, id, betrieb_id, zustand, erstellt_am, erstellt_von, geaendert_am)
         values ($1, $2, $3, 'rueckfrage', $4, $5, $4)",
    )
    .bind(m)
    .bind(vorgang)
    .bind(betrieb)
    .bind(ctx.now)
    .bind(actor)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "insert into rueckfrage (mandant_id, id, vorgang_id, art, antworten, zustand, erstellt_am, bezug)
         values ($1, $2, $3, 'zahlung_vor_mahnung', $4, 'offen', $5, $6)",
    )
    .bind(m)
    .bind(Uuid::new_v4())
    .bind(vorgang)
    .bind(json!(["gehoert_dazu", "gehoert_nicht_dazu"]))
    .bind(ctx.now)
    .bind(json!({
        "rechnung_id": f.rechnung.rechnung_id.to_string(),
        "umsatz_id": umsatz.to_string(),
        "frage_de": format!("Gehört dieser Zahlungseingang zur Rechnung {nummer}?"),
        "frage_en": format!("Does this payment belong to Rechnung {nummer}?"),
        "zeile": format!("{name}, {} EUR am {}", betrag_text(betrag), datum_text(tag)),
        "betrag": betrag.to_string(),
    }))
    .execute(&mut *tx)
    .await?;
    sqlx::query("insert into bankumsatz_vorgang (mandant_id, umsatz_id, vorgang_id) values ($1, $2, $3)")
        .bind(m)
        .bind(umsatz)
        .bind(vorgang)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Err(zahlung_wartet(vorgang))
}

fn einsetzen(t: &str, werte: &[(&str, String)]) -> String {
    werte
        .iter()
        .fold(t.to_string(), |s, (k, v)| s.replace(&format!("{{{k}}}"), v))
}

pub(crate) async fn erstellen(ctx: &mut Ctx, rechnung_id: Uuid) -> Result<Mahnung, Error> {
    let f = fall(ctx, rechnung_id).await?;
    let nr = f.rechnung.nummer.clone().unwrap_or_default();
    let heute = ctx.heute();
    let k = |en: String, de: String| konflikt(en, de, rechnung_id);
    match f.zustand.as_str() {
        "erledigt" => {
            return Err(k(
                format!("Rechnung {nr} is paid or cancelled; no Mahnung"),
                format!("Die Rechnung {nr} ist bezahlt oder storniert; keine Mahnung."),
            ));
        }
        "ausgesetzt" => {
            return Err(k(
                format!("the case of {nr} is suspended"),
                format!("Der Mahnfall {nr} ist ausgesetzt."),
            ));
        }
        "alle_stufen_gesendet" => return Err(k("every level is sent".into(), "Alle Stufen sind gesendet.".into())),
        _ => {}
    }
    if f.rechnung.zustand != "ueberfaellig" {
        return Err(k(
            format!("Rechnung {nr} is not overdue (sent and past its due date)"),
            format!("Die Rechnung {nr} ist nicht überfällig (gesendet und nach Fälligkeit)."),
        ));
    }
    if f.entwurf.is_some() {
        return Err(k(
            "a draft of the next level exists".into(),
            "Ein Entwurf der nächsten Stufe liegt schon vor.".into(),
        ));
    }
    let n = f.naechste_stufe.clone().ok_or_else(|| internal("no next level"))?;
    if n.faellig_ab > heute {
        return Err(k(
            format!("level {} falls due on {}", n.stufe, n.faellig_ab),
            format!("Stufe {} ist ab {} fällig.", n.stufe, datum_text(n.faellig_ab)),
        ));
    }
    zahlung_pruefen(ctx, &f).await?;
    if f.bankdaten.alt {
        let d = f.bankdaten.stand.map(datum_text).unwrap_or_else(|| "keine".into());
        ctx.warn(
            "bank_details_old",
            &format!("the last bank data is from {d}, before the due date; a payment may be missing"),
            &format!("Die letzten Bankdaten sind vom {d}, vor der Fälligkeit; eine Zahlung könnte fehlen."),
        );
    }
    let e = einstellungen(ctx).await?;
    let stufe = &e.stufen[(n.stufe - 1) as usize];
    let gebuehr = stufe.gebuehr.unwrap_or_default();
    let zinsen = f.zinsen.zinsen_offen.or(f.zinsen.betrag).unwrap_or_default();
    let summe = f.offen + f.kosten_offen + gebuehr + zinsen;
    let r = f.roh.as_ref().ok_or_else(|| internal("case without Rechnung"))?;
    let werte = [
        ("kunde", f.rechnung.kunde.clone()),
        ("nummer", nr.clone()),
        ("rechnungsdatum", r.rechnungsdatum.map(datum_text).unwrap_or_default()),
        ("faellig_am", r.faellig_am.map(datum_text).unwrap_or_default()),
        ("offen", betrag_text(f.offen)),
        ("gebuehr", betrag_text(gebuehr)),
        ("zinsen", betrag_text(zinsen)),
        ("summe", betrag_text(summe)),
        ("stufe", n.stufe.to_string()),
    ];
    let betreff = einsetzen(&stufe.betreff, &werte);
    let text = einsetzen(&stufe.text, &werte);
    let a = r.absender.clone().unwrap_or_default();
    let kunde = r.kunde.clone().ok_or_else(|| internal("issued without Kunde"))?;
    let logo = rechnung::logo(ctx, r.betrieb_id).await?;
    let mut d = Dokument::neu(logo, rechnung::fuss(&a));
    rechnung::kopf(
        &mut d,
        &a,
        &kunde,
        &[
            ("Datum".into(), datum_text(heute)),
            ("Rechnungsnummer".into(), nr.clone()),
            ("Rechnungsdatum".into(), werte[2].1.clone()),
            ("Fällig seit".into(), werte[3].1.clone()),
        ],
    );
    d.text(RAND, d.y, 14.0, true, &betreff);
    d.weiter(10.0, 60.0);
    rechnung::freitext(&mut d, &text);
    d.weiter(20.0, 80.0);
    let zeile = |d: &mut Dokument, l: &str, b: Betrag, fett: bool| {
        d.weiter(14.0, 60.0);
        d.text(RAND, d.y, 9.0, fett, l);
        d.rechts(BREITE - RAND, d.y, 9.0, fett, &betrag_text(b));
    };
    zeile(&mut d, &format!("Offener Betrag der Rechnung {nr}"), f.offen, false);
    if f.kosten_offen + gebuehr > Betrag::ZERO {
        let l = if f.pauschale.is_some_and(|_| e.pauschale_fordern) {
            "Mahngebühren und Verzugspauschale (§ 288 Abs. 5 BGB), offen"
        } else {
            "Mahngebühren, offen"
        };
        zeile(&mut d, l, f.kosten_offen + gebuehr, false);
    }
    for ab in &f.zinsen.abschnitte {
        let satz = ab
            .satz
            .map(|s| s.normalize().to_string().replace('.', ","))
            .unwrap_or_default();
        zeile(
            &mut d,
            &format!(
                "Verzugszinsen {} bis {} ({} Tage, {satz} % auf {})",
                datum_text(ab.von),
                datum_text(ab.bis),
                ab.tage,
                betrag_text(ab.grundlage)
            ),
            ab.betrag.unwrap_or_default(),
            false,
        );
    }
    let gezahlt: Betrag = f.zinsen.anrechnung.iter().map(|a| a.zinsen).sum();
    if gezahlt > Betrag::ZERO {
        zeile(
            &mut d,
            "Durch Zahlungen getilgte Zinsen (§ 367 Abs. 1 BGB)",
            -gezahlt,
            false,
        );
    }
    zeile(&mut d, "Zu zahlen (EUR)", summe, true);
    let hash = rechnung::ablegen(ctx, d.fertig()).await?;
    let id = Uuid::new_v4();
    sqlx::query(
        "insert into mahnung (mandant_id, id, rechnung_id, stufe, zustand, betreff, text, offen, gebuehr, gebuehren_bisher,
           zinsen, summe, datei, erstellt_am, erstellt_von) values ($1, $2, $3, $4, 'entwurf', $5, $6, $7, $8, $9, $10, $11, $12, $13, $14)",
    )
    .bind(ctx.target.id())
    .bind(id)
    .bind(rechnung_id)
    .bind(n.stufe)
    .bind(&betreff)
    .bind(&text)
    .bind(f.offen)
    .bind(gebuehr)
    .bind(f.gebuehren)
    .bind(json(&f.zinsen)?)
    .bind(summe)
    .bind(&hash)
    .bind(ctx.now)
    .bind(actor_json(ctx)?)
    .execute(ctx.db())
    .await?;
    eine(ctx, id).await
}

async fn eine(ctx: &mut Ctx, id: Uuid) -> Result<Mahnung, Error> {
    let rechnung: Option<Uuid> = sqlx::query_scalar("select rechnung_id from mahnung where id = $1")
        .bind(id)
        .fetch_optional(ctx.db())
        .await?;
    let r = rechnung.ok_or_else(|| not_found("Mahnung", "Diese Mahnung"))?;
    mahnungen(ctx, Some(r))
        .await?
        .into_iter()
        .find(|m| m.mahnung_id == id)
        .ok_or_else(|| not_found("Mahnung", "Diese Mahnung"))
}

pub struct Erstellen;

impl Command for Erstellen {
    const NAME: &'static str = "dunning_notice.create";
    const DESCRIPTION: &'static str = "Create the Mahnung of the next level of an overdue Rechnung as a draft with text, amounts and PDF. Held (conflict, question) while a payment that may belong waits; warns bankdaten_alt when the last bank data is older than the due date.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = MahnfallId;
    type Output = Mahnung;
    async fn handle(p: MahnfallId, ctx: &mut Ctx) -> Result<Mahnung, Error> {
        erstellen(ctx, p.rechnung_id).await
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MahnungSenden {
    pub mahnung_id: Uuid,
    /// The second confirmation when the last bank data is older than the due date.
    #[serde(default)]
    pub bankdaten_alt_bestaetigt: bool,
}

pub(crate) async fn senden(ctx: &mut Ctx, p: MahnungSenden) -> Result<Mahnung, Error> {
    let m = eine(ctx, p.mahnung_id).await?;
    if !matches!(m.zustand.as_str(), "entwurf" | "nicht_zugestellt") {
        return Err(konflikt(
            format!("this Mahnung is {}", m.zustand),
            format!("Diese Mahnung ist {}.", m.zustand),
            m.rechnung_id,
        ));
    }
    let f = fall(ctx, m.rechnung_id).await?;
    if f.zustand != "offen" {
        return Err(konflikt(
            format!("the case is {}; nothing is sent", f.zustand),
            format!("Der Mahnfall ist {}; nichts wird gesendet.", f.zustand),
            m.rechnung_id,
        ));
    }
    zahlung_pruefen(ctx, &f).await?;
    if f.bankdaten.alt && !p.bankdaten_alt_bestaetigt {
        let d = f.bankdaten.stand.map(datum_text).unwrap_or_else(|| "keine".into());
        return Err(Error::new(
            Code::Conflict,
            format!(
                "the last bank data is from {d}, before the due date; confirm once more that no payment is missing"
            ),
        )
        .de(format!(
            "Die letzten Bankdaten sind vom {d}, vor der Fälligkeit; bestätige noch einmal, dass keine Zahlung fehlt."
        ))
        .next("Import the bank statement first, or send again with bankdaten_alt_bestaetigt.")
        .next_de("Erst den Kontoauszug importieren, oder erneut mit bankdaten_alt_bestaetigt senden."));
    }
    if !rechnung::mail_konfiguriert(ctx) {
        return Err(rechnung::ohne_mailserver());
    }
    let r = f.roh.as_ref().ok_or_else(|| internal("case without Rechnung"))?;
    let k = r.kunde.clone().ok_or_else(|| internal("issued without Kunde"))?;
    let an = k.email_rechnung.clone().ok_or_else(|| {
        validation(
            "the Kunde has no e-mail for invoices",
            "Der Kunde hat keine E-Mail-Adresse für Rechnungen.",
        )
        .next("Enter the e-mail address of the Kunde.")
        .next_de("E-Mail-Adresse beim Kunden eintragen")
    })?;
    let mut a = r.absender.clone().unwrap_or_default();
    let e = einstellungen(ctx).await?;
    if e.absender_email.is_some() {
        a.email = e.absender_email.clone();
    }
    let bytes = rechnung::datei_lesen(ctx, &rechnung::hash_hex(&m.datei.hash)?).await?;
    let z = rechnung::zustellen(
        ctx,
        (None, Some(m.mahnung_id)),
        &an,
        m.betreff.clone(),
        m.text.clone(),
        &a,
        (m.datei.name.clone(), bytes),
    )
    .await?;
    let (zustand, am) = if z.zustand == "zurueckgewiesen" {
        ("nicht_zugestellt", None)
    } else {
        ("gesendet", Some(z.datum))
    };
    sqlx::query("update mahnung set zustand = $2, gesendet_am = $3 where id = $1")
        .bind(m.mahnung_id)
        .bind(zustand)
        .bind(am)
        .execute(ctx.db())
        .await?;
    eine(ctx, m.mahnung_id).await
}

pub struct Senden;

impl Command for Senden {
    const NAME: &'static str = "dunning_notice.send";
    const DESCRIPTION: &'static str = "Send a Mahnung by e-mail with its PDF. A rejected mail leaves it nicht_zugestellt (no delivered level); bank data older than the due date needs bankdaten_alt_bestaetigt.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::ExternalCommunication);
    const FREIGABE_ORT: Option<&'static str> = Some("#/einnahmen/mahnungen");
    type Payload = MahnungSenden;
    type Output = Mahnung;
    async fn handle(p: MahnungSenden, ctx: &mut Ctx) -> Result<Mahnung, Error> {
        senden(ctx, p).await
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MahnungMarkieren {
    pub mahnung_id: Uuid,
    #[serde(rename = "date")]
    pub datum: NaiveDate,
    pub weg: AndererWeg,
}

pub struct AlsGesendetMarkieren;

impl Command for AlsGesendetMarkieren {
    const NAME: &'static str = "dunning_notice.mark_as_sent";
    const DESCRIPTION: &'static str = "Mark a Mahnung as sent outside the product, with day and way.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = MahnungMarkieren;
    type Output = Mahnung;
    async fn handle(p: MahnungMarkieren, ctx: &mut Ctx) -> Result<Mahnung, Error> {
        let m = eine(ctx, p.mahnung_id).await?;
        if !matches!(m.zustand.as_str(), "entwurf" | "nicht_zugestellt") {
            return Err(konflikt(
                format!("this Mahnung is {}", m.zustand),
                format!("Diese Mahnung ist {}.", m.zustand),
                m.rechnung_id,
            ));
        }
        let erstellt = ctx.zeitzone().tag(m.erstellt_am);
        let z = rechnung::anders_gesendet(ctx, p.datum, p.weg, Some(erstellt))?;
        rechnung::zustellung_schreiben(ctx, (None, Some(m.mahnung_id)), &z).await?;
        sqlx::query("update mahnung set zustand = 'gesendet', gesendet_am = $2 where id = $1")
            .bind(m.mahnung_id)
            .bind(p.datum)
            .execute(ctx.db())
            .await?;
        eine(ctx, m.mahnung_id).await
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MahnungId {
    pub mahnung_id: Uuid,
}

pub struct Verwerfen;

impl Command for Verwerfen {
    const NAME: &'static str = "dunning_notice.discard";
    const ANHALTEN: bool = true;
    const DESCRIPTION: &'static str = "Drop the draft of a Mahnung.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = MahnungId;
    type Output = Mahnung;
    async fn handle(p: MahnungId, ctx: &mut Ctx) -> Result<Mahnung, Error> {
        let m = eine(ctx, p.mahnung_id).await?;
        if m.zustand != "entwurf" {
            return Err(konflikt(
                "only a draft is dropped".into(),
                "Nur ein Entwurf wird verworfen.".into(),
                m.rechnung_id,
            ));
        }
        sqlx::query("update mahnung set zustand = 'verworfen' where id = $1")
            .bind(p.mahnung_id)
            .execute(ctx.db())
            .await?;
        eine(ctx, p.mahnung_id).await
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AussetzenPayload {
    #[serde(rename = "invoice_id")]
    pub rechnung_id: Uuid,
    #[serde(default)]
    #[serde(rename = "reason")]
    pub grund: Option<String>,
}

pub struct Aussetzen;

impl Command for Aussetzen {
    const NAME: &'static str = "dunning_case.suspend";
    const ANHALTEN: bool = true;
    const DESCRIPTION: &'static str = "Suspend the Mahnung case of a Rechnung, with a required reason.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = AussetzenPayload;
    type Output = Mahnfall;
    async fn handle(p: AussetzenPayload, ctx: &mut Ctx) -> Result<Mahnfall, Error> {
        let grund = p
            .grund
            .map(|g| g.trim().to_string())
            .filter(|g| !g.is_empty())
            .ok_or_else(|| {
                validation("a suspension needs a reason", "Zum Aussetzen gehört ein Grund.")
                    .next("Give the reason (grund).")
                    .next_de("Grund angeben.")
            })?;
        let f = fall(ctx, p.rechnung_id).await?;
        if f.aussetzung.is_none() {
            sqlx::query(
                "insert into mahnfall_aussetzung (mandant_id, id, rechnung_id, grund, am, von) values ($1, $2, $3, $4, $5, $6)",
            )
            .bind(ctx.target.id())
            .bind(Uuid::new_v4())
            .bind(p.rechnung_id)
            .bind(grund)
            .bind(ctx.now)
            .bind(actor_json(ctx)?)
            .execute(ctx.db())
            .await?;
        }
        fall(ctx, p.rechnung_id).await
    }
}

pub struct Fortsetzen;

impl Command for Fortsetzen {
    const NAME: &'static str = "dunning_case.resume";
    const DESCRIPTION: &'static str = "Resume a suspended Mahnung case.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = MahnfallId;
    type Output = Mahnfall;
    async fn handle(p: MahnfallId, ctx: &mut Ctx) -> Result<Mahnfall, Error> {
        sqlx::query(
            "update mahnfall_aussetzung set aufgehoben_am = $2 where rechnung_id = $1 and aufgehoben_am is null",
        )
        .bind(p.rechnung_id)
        .bind(ctx.now)
        .execute(ctx.db())
        .await?;
        fall(ctx, p.rechnung_id).await
    }
}

/// The Rechnungen whose next level has fallen due, with that day.
async fn faellig_liste(ctx: &mut Ctx) -> Result<Vec<(Uuid, NaiveDate)>, Error> {
    let heute = ctx.heute();
    Ok(faelle(ctx, None)
        .await?
        .iter()
        .filter(|f| {
            f.zustand == "offen"
                && f.entwurf.is_none()
                && f.rueckfrage.is_none()
                && f.rechnung.zustand == "ueberfaellig"
        })
        .filter_map(|f| {
            f.naechste_stufe
                .as_ref()
                .map(|n| (f.rechnung.rechnung_id, n.faellig_ab))
        })
        .filter(|(_, tag)| *tag <= heute)
        .collect())
}

/// Why the automatic Mahnwesen is paused and from which day levels count again.
async fn pause(ctx: &mut Ctx) -> Result<(Option<String>, Option<NaiveDate>), Error> {
    Ok(sqlx::query_as("select pausiert_durch, ab from mahnwesen")
        .fetch_optional(ctx.db())
        .await?
        .unwrap_or_default())
}

/// The Rechnungen whose next level falls due today (for the automatic drafts of the clock), and
/// whether the clock also sends them. Paused: none; levels that fell due while paused are not
/// caught up.
pub(crate) async fn faellige(ctx: &mut Ctx) -> Result<(Vec<Uuid>, bool), Error> {
    let e = einstellungen(ctx).await?;
    let (pausiert, ab) = pause(ctx).await?;
    if !e.automatisch_erstellen || pausiert.is_some() {
        return Ok((vec![], false));
    }
    let ids = faellig_liste(ctx)
        .await?
        .into_iter()
        .filter(|(_, tag)| ab.is_none_or(|a| *tag >= a))
        .map(|(id, _)| id)
        .collect();
    Ok((ids, !e.vor_dem_senden_bestaetigen))
}

const MAHNWESEN_NAME: &str = "Automatisches Mahnwesen";

/// Pauses the automatic drafts with the reason; the settings stay as they are.
pub async fn pausieren_alle(ctx: &mut Ctx, grund: &str) -> Result<Vec<Posten>, Error> {
    if !einstellungen(ctx).await?.automatisch_erstellen || pause(ctx).await?.0.is_some() {
        return Ok(vec![]);
    }
    sqlx::query("update mahnwesen set pausiert_durch = $1, pausiert_durch_am = $2")
        .bind(grund)
        .bind(ctx.now)
        .execute(ctx.db())
        .await?;
    Ok(vec![Posten {
        art: "mahnwesen".into(),
        id: None,
        name: MAHNWESEN_NAME.into(),
        ausgelassen: vec![],
    }])
}

/// The automatic Mahnwesen when paused with the reason, and the levels that fell due meanwhile.
pub async fn pausierte(ctx: &mut Ctx, grund: Option<&str>) -> Result<Vec<Posten>, Error> {
    let (durch, ab) = pause(ctx).await?;
    if !durch.is_some_and(|g| grund.is_none_or(|x| x == g)) {
        return Ok(vec![]);
    }
    let ctx_heute = ctx.heute();
    Ok(vec![Posten {
        art: "mahnwesen".into(),
        id: None,
        name: MAHNWESEN_NAME.into(),
        ausgelassen: faellig_liste(ctx)
            .await?
            .into_iter()
            .filter(|(_, tag)| *tag < ctx_heute && ab.is_none_or(|a| *tag >= a))
            .map(|(id, datum)| Ausgelassen { datum, bezug: Some(id) })
            .collect(),
    }])
}

/// Drafts again from today on; levels that fell due meanwhile are not caught up.
pub async fn fortsetzen_alle(ctx: &mut Ctx, grund: &str) -> Result<(), Error> {
    let heute = ctx.heute();
    sqlx::query(
        "update mahnwesen set pausiert_durch = null, pausiert_durch_am = null, ab = greatest(coalesce(ab, $2), $2)
         where pausiert_durch = $1",
    )
    .bind(grund)
    .bind(heute)
    .execute(ctx.db())
    .await?;
    Ok(())
}
