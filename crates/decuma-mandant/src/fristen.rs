//! Fristen of a Mandant's Meldungen, computed on read from the rule data (`regelwerk/frist-*.toml`,
//! the kennung is the Meldungsart), the master data valid on the date and the instance clock.
//! Nothing is stored and no Event is emitted (ADR 0026).
//!
//! The end of a Frist is `tage_nach_ablauf` days after the last day of the Meldezeitraum, with a
//! Dauerfristverlängerung `monate` later (same day of the month, from the unshifted end), then moved
//! past Saturdays, Sundays and the statewide holidays of the Land of the Finanzamt (§ 108 Abs. 3 AO).
//! kb: umsatzsteuer/voranmeldungszeitraum-und-fristen.md, umsatzsteuer/dauerfristverlaengerung.md,
//! fristen/feiertage-und-fristverschiebung.md.
//!
//! Open points, not built: holidays of single municipalities and one-off holidays by ordinance
//! (not applied, the hint says so; kb: a holiday left out only makes the shown Frist earlier); the
//! place of the Finanzkasse for the payment (the Land of the Finanzamt is used, the hint says so);
//! a switch to quarterly that starts inside a quarter (the period runs to the end of that quarter).

use chrono::{Datelike, Days, Months, NaiveDate, Weekday};
use decuma_commands::{Code, Command, Ctx, Error, Kind, Sprache};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::internal;
use crate::mandant::Voranmeldungszeitraum;

pub const UMSATZSTEUER_VORANMELDUNG: &str = "umsatzsteuer_voranmeldung";
pub const ZUSAMMENFASSENDE_MELDUNG: &str = "zusammenfassende_meldung";

/// The Land of the Finanzamt; its holidays move a Frist.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "UPPERCASE")]
pub enum Land {
    Bw,
    By,
    Be,
    Bb,
    Hb,
    Hh,
    He,
    Mv,
    Ni,
    Nw,
    Rp,
    Sl,
    Sn,
    St,
    Sh,
    Th,
}

/// A Meldezeitraum: first and last day.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Zeitraum {
    pub von: NaiveDate,
    pub bis: NaiveDate,
}

impl Zeitraum {
    /// `2026-12` for a month, `2026-Q4` for a quarter.
    pub fn kennung(&self) -> String {
        if self.von.month() == self.bis.month() {
            format!("{}-{:02}", self.von.year(), self.von.month())
        } else {
            format!("{}-Q{}", self.bis.year(), (self.bis.month() - 1) / 3 + 1)
        }
    }
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct ZeitraumInfo {
    pub von: NaiveDate,
    pub bis: NaiveDate,
    pub kennung: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, schemars::JsonSchema)]
pub struct Verschiebung {
    /// The day the end moved past.
    #[serde(rename = "date")]
    pub datum: NaiveDate,
    /// sonnabend, sonntag or feiertag.
    #[serde(rename = "reason")]
    pub grund: String,
    pub feiertag: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Feiertagspruefung {
    /// The statewide holidays of the Land of the Finanzamt were applied.
    Landesfeiertage,
    /// Only Saturday and Sunday moved the end: no Land, or no holiday data for the date.
    OhneFeiertagspruefung,
    /// The holidays of every Land were applied (Zusammenfassende Meldung, filed with the
    /// Bundeszentralamt für Steuern).
    Bundesfeiertage,
    /// Not moved at all (a Frist of the HGB or GmbHG): the day stands; a neutral mark, no text.
    VerschiebungNichtAngewandt,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Lage {
    Offen,
    Heute,
    Abgelaufen,
    /// The Meldung of the Frist is transmitted (by any way, also recorded as filed elsewhere).
    Erledigt,
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct Frist {
    pub meldungsart: String,
    #[serde(rename = "period")]
    pub zeitraum: ZeitraumInfo,
    pub dauerfristverlaengerung: bool,
    /// Last day for filing, after the shift.
    #[serde(rename = "due_on", alias = "abgabe_bis")]
    pub abgabe_bis: NaiveDate,
    /// Last day for payment, after the shift; none where the payment follows a Bescheid
    /// (Einkommensteuererklärung).
    #[serde(rename = "payment_until")]
    pub zahlung_bis: Option<NaiveDate>,
    // Internal: kb fristen/feiertage-und-fristverschiebung.md, "Folgen für die Software"
    /// The last day of the Schonfrist of a payment by transfer (§ 240 Abs. 3 AO): paid by then, no
    /// Säumniszuschlag. Not a Frist of its own; none without a payment or for cash and cheque.
    #[serde(rename = "schonfrist_until", alias = "schonfrist_bis")]
    pub schonfrist_bis: Option<NaiveDate>,
    /// The days the end of the filing Frist moved past.
    #[serde(rename = "postponed", alias = "verschoben")]
    pub verschoben: Vec<Verschiebung>,
    pub feiertagspruefung: Feiertagspruefung,
    /// Tooltip of the mark: what was and was not checked, in the caller's language.
    #[serde(rename = "notice")]
    pub hinweis: String,
    pub lage: Lage,
    /// Days from today to `abgabe_bis`, negative when passed.
    pub tage: i64,
    /// The consequence when the Frist is today or passed, in the caller's language.
    pub folge: Option<String>,
    /// The same consequence for a Meldung without an amount to pay (nil or a refund), where the
    /// rule data word one; else `folge` holds for both.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub folge_ohne_zahllast: Option<String>,
    pub norm: String,
    pub quelle_url: String,
    /// The granted Antrag auf Fristverlängerung this day comes from (§ 109 Abs. 1 AO).
    #[serde(default)]
    pub antrag_id: Option<decuma_core::Uuid>,
    /// The Bescheid an Einspruchsfrist belongs to.
    #[serde(default)]
    pub bescheid_id: Option<decuma_core::Uuid>,
    /// The Anlagen filed with a yearly return (Anlage G, S, EÜR); they have no Frist of their own.
    pub anlagen: Vec<String>,
    /// Whether the duty to file depends on a fact not recorded yet (the Gewerbeertrag of the year,
    /// § 25 Abs. 1 GewStDV): listed until it is known.
    pub conditional: bool,
    /// The amount to pay where the Frist is a payment of a known amount (a Vorauszahlung).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub amount: Option<decuma_core::Betrag>,
    /// A voluntary application, not a duty (an exemption, a Statusfeststellung): missing it costs only
    /// an effect, said in `folge`.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub voluntary: bool,
    /// The day the reminder goes out at the latest, whatever the person's lead time (a payment without
    /// SEPA-Lastschriftmandat: the second business day before the due day).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remind_on: Option<NaiveDate>,
}

impl Frist {
    /// The Meldung is filed: no consequence of a passed Frist is shown, with or without an amount.
    pub fn clear_consequence(&mut self) {
        self.folge = None;
        self.folge_ohne_zahllast = None;
    }
}

/// One entry of the Fristen or holiday rule data (one shape for both files).
#[derive(Clone, Deserialize, Default)]
pub struct Eintrag {
    pub schluessel: String,
    #[serde(default)]
    pub tage_nach_ablauf: Option<u64>,
    #[serde(default)]
    pub monate: Option<u32>,
    /// A limit in Euro (Zusammenfassende Meldung: Warenlieferungen per quarter).
    #[serde(default)]
    pub betrag: Option<decuma_core::Betrag>,
    /// Dauerfristverlängerung: the days the month runs from, as candidates while the rule is
    /// unsettled: `unverschoben` (the end before § 108 Abs. 3 AO) and `verschoben` (after it).
    #[serde(default)]
    pub beginn: Vec<String>,
    #[serde(default)]
    pub norm: Option<String>,
    #[serde(default)]
    pub de: Option<String>,
    #[serde(default)]
    pub en: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub tage: Vec<Tag>,
    #[serde(default)]
    pub nicht_geprueft: Vec<String>,
}

#[derive(Clone, Deserialize)]
pub struct Tag {
    pub datum: NaiveDate,
    pub name: String,
}

/// The Fristen rule data of one Meldungsart, as loaded.
pub struct Regel {
    pub quelle_url: String,
    pub eintraege: Vec<Eintrag>,
}

/// The holiday rule data, as loaded: its range and entries (per Land, plus `bund`).
#[derive(Clone)]
pub struct Kalender {
    pub ab: NaiveDate,
    pub bis: NaiveDate,
    pub eintraege: Vec<Eintrag>,
}

fn eintrag<'a>(e: &'a [Eintrag], s: &str) -> Result<&'a Eintrag, Error> {
    e.iter()
        .find(|e| e.schluessel == s)
        .ok_or_else(|| Error::new(Code::Internal, format!("the Fristen rule data lack the entry {s}")))
}

fn land_code(l: Land) -> String {
    serde_json::to_value(l)
        .ok()
        .and_then(|v| v.as_str().map(String::from))
        .unwrap_or_default()
}

impl Kalender {
    fn deckt(&self, d: NaiveDate) -> bool {
        self.ab <= d && d <= self.bis
    }
    /// `land` "bund": a holiday in the entry "bund" or in every Land (nationwide).
    fn feiertag(&self, land: &str, d: NaiveDate) -> Option<&str> {
        if land == "bund" {
            fn tag(e: &Eintrag, d: NaiveDate) -> Option<&str> {
                e.tage.iter().find(|t| t.datum == d).map(|t| t.name.as_str())
            }
            let mut laender = self.eintraege.iter().filter(|e| e.schluessel != "bund");
            return self
                .eintraege
                .iter()
                .filter(|e| e.schluessel == "bund")
                .find_map(|e| tag(e, d))
                .or_else(|| {
                    let erster = tag(laender.next()?, d)?;
                    laender.all(|e| tag(e, d).is_some()).then_some(erster)
                });
        }
        self.eintraege
            .iter()
            .filter(|e| e.schluessel == "bund" || e.schluessel == land)
            .flat_map(|e| &e.tage)
            .find(|t| t.datum == d)
            .map(|t| t.name.as_str())
    }
}

/// A business day of the banks by the product rule (kb verwaltung/steuerzahlungen-und-vorauszahlungen.md,
/// "Folgen für die Software"; § 675n Abs. 1 BGB): Monday to Friday without the holidays of `land`
/// and without 24 and 31 December; the business days of each bank are not known, so rather too early.
pub fn geschaeftstag(d: NaiveDate, kalender: Option<(&Kalender, Land)>) -> bool {
    !matches!(d.weekday(), Weekday::Sat | Weekday::Sun)
        && !(d.month() == 12 && matches!(d.day(), 24 | 31))
        && kalender.is_none_or(|(k, l)| k.feiertag(&land_code(l), d).is_none())
}

/// Moves `d` past Saturdays, Sundays and the holidays of `land` (none: weekends only).
pub fn verschieben(d: NaiveDate, kalender: Option<(&Kalender, Land)>) -> (NaiveDate, Vec<Verschiebung>) {
    verschieben_in(d, kalender.map(|(k, l)| (k, land_code(l))))
}

/// `code` "bund": the nationwide holidays only.
fn verschieben_in(mut d: NaiveDate, kalender: Option<(&Kalender, String)>) -> (NaiveDate, Vec<Verschiebung>) {
    let mut v = Vec::new();
    loop {
        let (grund, feiertag) = match d.weekday() {
            Weekday::Sat => ("sonnabend", None),
            Weekday::Sun => ("sonntag", None),
            _ => match kalender.as_ref().and_then(|(k, l)| k.feiertag(l, d)) {
                Some(n) => ("feiertag", Some(n.to_string())),
                None => return (d, v),
            },
        };
        v.push(Verschiebung {
            datum: d,
            grund: grund.into(),
            feiertag,
        });
        d = d + Days::new(1);
    }
}

/// The Frist of the Zusammenfassende Meldung for a Meldezeitraum ending on `ende` (rule data
/// `frist.zusammenfassende_meldung`): no Dauerfristverlängerung, moved over nationwide holidays only.
pub fn zm_frist(ende: NaiveDate, regel: &Regel, kalender: &Kalender) -> Result<NaiveDate, Error> {
    let tage = eintrag(&regel.eintraege, "abgabe")?
        .tage_nach_ablauf
        .unwrap_or_default();
    Ok(verschieben_in(ende + Days::new(tage), Some((kalender, "bund".into()))).0)
}

/// One Meldung of the Zusammenfassende Meldung: its months (first days) and the last day of its period.
pub type ZmMeldung = (Vec<NaiveDate>, NaiveDate);

/// The Meldezeiträume of one quarter of a quarterly filer of the Zusammenfassende Meldung, from its
/// Warenlieferungen and Dreiecksgeschäfte per month (`monate`: first day of the month, sum of the
/// Bemessungsgrundlagen; § 18a Abs. 1 Satz 2 and 3 UStG): over the limit in a month, the months up
/// to it are reported together after that month, the later ones each on its own. Returns the month
/// of the crossing and per Meldung its months (first days) and the day of its end. The earlier
/// quarters are below the limit (the caller checks them).
pub fn zm_quartal(
    monate: &[(NaiveDate, decuma_core::Betrag)],
    regel: &Regel,
) -> Result<(Option<NaiveDate>, Vec<ZmMeldung>), Error> {
    let grenze = eintrag(&regel.eintraege, "grenze_warenlieferungen")?
        .betrag
        .ok_or_else(|| internal("grenze_warenlieferungen"))?;
    let ende = |m: NaiveDate| m + Months::new(1) - Days::new(1);
    let mut summe = decuma_core::Betrag::ZERO;
    let mut ueber = None;
    let mut meldungen: Vec<ZmMeldung> = vec![(vec![], NaiveDate::MIN)];
    for (m, b) in monate {
        summe += *b;
        meldungen.last_mut().expect("one Meldung").0.push(*m);
        if ueber.is_some() || summe > grenze {
            ueber.get_or_insert(*m);
            meldungen.last_mut().expect("one Meldung").1 = ende(*m);
            meldungen.push((vec![], NaiveDate::MIN));
        }
    }
    meldungen.retain(|(ms, _)| !ms.is_empty());
    if let Some(last) = meldungen.last_mut().filter(|m| m.1 == NaiveDate::MIN) {
        // Not crossed: the quarter is the Meldezeitraum.
        let e = last.0[0];
        let q = NaiveDate::from_ymd_opt(e.year(), e.month0() / 3 * 3 + 1, 1).ok_or_else(|| internal("quarter"))?;
        last.1 = q + Months::new(3) - Days::new(1);
    }
    Ok((ueber, meldungen))
}

/// The last day of the Schonfrist of a payment due on `faelligkeit` (§ 240 Abs. 3 Satz 1 AO): three
/// days, counted by § 108 Abs. 1 AO with § 188 Abs. 1 BGB, the end moved by § 108 Abs. 3 AO
/// (Bundesfinanzhof, V B 16/09, 17/09; kb fristen/feiertage-und-fristverschiebung.md,
/// "Zahlungsschonfrist"). None for cash and cheque (§ 240 Abs. 3 Satz 2, § 224 Abs. 2 Nr. 1 AO).
pub fn schonfrist(
    faelligkeit: NaiveDate,
    bar_oder_scheck: bool,
    kalender: Option<(&Kalender, Land)>,
) -> Option<NaiveDate> {
    (!bar_oder_scheck).then(|| verschieben(faelligkeit + Days::new(3), kalender).0)
}

/// The Frist of a Zusammenfassende Meldung for its Meldezeitraum as an entry of the Fristen (rule
/// data `frist.zusammenfassende_meldung`, [`zm_frist`]): filing only, no payment, no
/// Dauerfristverlängerung, moved past Saturdays, Sundays and nationwide holidays. `kennung` names
/// the Meldezeitraum (`2026-Q4`, `2026-05`, or the months reported together).
pub async fn zm_frist_der_meldung(ctx: &mut Ctx, zeitraum: Zeitraum, kennung: String) -> Result<Frist, Error> {
    let regel = regel(ctx, ZUSAMMENFASSENDE_MELDUNG, zeitraum.bis).await?;
    let kalender = kalender(ctx).await?;
    let e = &regel.eintraege;
    let roh = zeitraum.bis + Days::new(eintrag(e, "abgabe")?.tage_nach_ablauf.unwrap_or_default());
    let kal = kalender.iter().find(|k| k.deckt(roh) && k.deckt(roh + Days::new(7)));
    let (abgabe_bis, verschoben) = match kal {
        Some(k) => (
            zm_frist(zeitraum.bis, &regel, k)?,
            verschieben_in(roh, Some((k, "bund".into()))).1,
        ),
        None => verschieben(roh, None),
    };
    let s = ctx.sprache;
    let (feiertagspruefung, hinweis) = match kal {
        Some(_) => (
            Feiertagspruefung::Bundesfeiertage,
            s.pick(
                "Saturday, Sunday and nationwide public holidays considered.",
                "Sonnabend, Sonntag und bundesweite Feiertage berücksichtigt.",
            )
            .to_string(),
        ),
        None => (
            Feiertagspruefung::OhneFeiertagspruefung,
            s.pick(
                "Saturday and Sunday considered.",
                "Sonnabend und Sonntag berücksichtigt.",
            )
            .to_string(),
        ),
    };
    let heute = ctx.heute();
    let lage = lage_am(heute, abgabe_bis);
    let folge = match lage {
        Lage::Offen | Lage::Erledigt => None,
        Lage::Heute => Some(eintrag(e, "folge_heute")?),
        Lage::Abgelaufen => Some(eintrag(e, "folge_abgelaufen")?),
    }
    .map(|f| {
        s.pick(f.en.as_deref().unwrap_or_default(), f.de.as_deref().unwrap_or_default())
            .to_string()
    });
    let norm: Vec<&str> = ["abgabe", "verschiebung"]
        .iter()
        .filter_map(|k| e.iter().find(|x| x.schluessel == *k)?.norm.as_deref())
        .collect();
    Ok(Frist {
        meldungsart: ZUSAMMENFASSENDE_MELDUNG.into(),
        zeitraum: ZeitraumInfo {
            von: zeitraum.von,
            bis: zeitraum.bis,
            kennung,
        },
        dauerfristverlaengerung: false,
        abgabe_bis,
        zahlung_bis: None,
        schonfrist_bis: None,
        verschoben,
        feiertagspruefung,
        hinweis,
        lage,
        tage: (abgabe_bis - heute).num_days(),
        folge,
        folge_ohne_zahllast: None,
        norm: norm.join(", "),
        quelle_url: regel.quelle_url,
        antrag_id: None,
        bescheid_id: None,
        anlagen: vec![],
        conditional: false,
        amount: None,
        voluntary: false,
        remind_on: None,
    })
}

/// The Frist of one Meldezeitraum from rule data and master data; pure, for the query, the engine
/// and the golden tests.
#[allow(clippy::too_many_arguments)]
pub fn berechnen(
    meldungsart: &str,
    zeitraum: Zeitraum,
    regel: &Regel,
    kalender: &[Kalender],
    land: Option<Land>,
    dauerfristverlaengerung: bool,
    heute: NaiveDate,
    s: Sprache,
) -> Result<Frist, Error> {
    let e = &regel.eintraege;
    let dfv = eintrag(e, "dauerfristverlaengerung")?;
    let roh = |schluessel: &str| -> Result<NaiveDate, Error> {
        let tage = eintrag(e, schluessel)?.tage_nach_ablauf.unwrap_or_default();
        Ok(zeitraum.bis + Days::new(tage))
    };
    let (abgabe_ohne, zahlung_ohne) = (roh("abgabe")?, roh("zahlung")?);
    let monate = Months::new(dfv.monate.unwrap_or_default());
    // Holidays count only where the Land is known and the holiday data cover the days.
    let kal = kalender
        .iter()
        .find(|k| {
            let bis = if dauerfristverlaengerung {
                abgabe_ohne.max(zahlung_ohne) + monate
            } else {
                abgabe_ohne.max(zahlung_ohne)
            };
            k.deckt(if dauerfristverlaengerung {
                abgabe_ohne.min(zahlung_ohne) + monate
            } else {
                abgabe_ohne.min(zahlung_ohne)
            }) && k.deckt(bis)
        })
        .zip(land);
    // The ends by each candidate start of the extension: the earlier tells the user when to act,
    // the later judges lateness (ADR 0026, owner decision 2026-11-24).
    let enden = |d: NaiveDate| -> (NaiveDate, NaiveDate, Vec<Verschiebung>) {
        if !dauerfristverlaengerung {
            let (x, v) = verschieben(d, kal);
            return (x, x, v);
        }
        let mut c: Vec<(NaiveDate, Vec<Verschiebung>)> = dfv
            .beginn
            .iter()
            .map(|b| if b == "verschoben" { verschieben(d, kal).0 } else { d })
            .chain(dfv.beginn.is_empty().then_some(d))
            .map(|start| verschieben(start + monate, kal))
            .collect();
        c.sort_by_key(|(x, _)| *x);
        let spaet = c.last().map(|x| x.0).unwrap_or(d);
        let (frueh, v) = c.swap_remove(0);
        (frueh, spaet, v)
    };
    let (abgabe_bis, abgabe_spaet, verschoben) = enden(abgabe_ohne);
    let (zahlung_bis, _, _) = enden(zahlung_ohne);
    let kal = kal.filter(|(k, _)| k.deckt(abgabe_bis) && k.deckt(zahlung_bis));
    let (feiertagspruefung, hinweis) = pruefung(kal, land, s);
    let lage = lage_am(heute, abgabe_spaet);
    let text = |f: &Eintrag| {
        s.pick(f.en.as_deref().unwrap_or_default(), f.de.as_deref().unwrap_or_default())
            .to_string()
    };
    let schluessel = match lage {
        Lage::Offen | Lage::Erledigt => None,
        Lage::Heute => Some("folge_heute"),
        Lage::Abgelaufen => Some("folge_abgelaufen"),
    };
    let folge = schluessel.map(|k| eintrag(e, k)).transpose()?.map(text);
    let folge_ohne_zahllast = schluessel
        .and_then(|k| e.iter().find(|x| x.schluessel == format!("{k}_ohne_zahllast")))
        .map(text);
    let mut norm: Vec<&str> = ["abgabe", "zahlung"]
        .iter()
        .filter_map(|k| e.iter().find(|x| x.schluessel == *k)?.norm.as_deref())
        .collect();
    if dauerfristverlaengerung {
        norm.extend(dfv.norm.as_deref());
    }
    norm.extend(
        e.iter()
            .find(|x| x.schluessel == "verschiebung")
            .and_then(|x| x.norm.as_deref()),
    );
    Ok(Frist {
        meldungsart: meldungsart.into(),
        zeitraum: ZeitraumInfo {
            von: zeitraum.von,
            bis: zeitraum.bis,
            kennung: zeitraum.kennung(),
        },
        dauerfristverlaengerung,
        abgabe_bis,
        zahlung_bis: Some(zahlung_bis),
        schonfrist_bis: schonfrist(zahlung_bis, false, kal),
        verschoben,
        feiertagspruefung,
        hinweis,
        lage,
        tage: if heute > abgabe_bis {
            (abgabe_spaet - heute).num_days()
        } else {
            (abgabe_bis - heute).num_days()
        },
        folge,
        folge_ohne_zahllast,
        norm: norm.join(", "),
        quelle_url: regel.quelle_url.clone(),
        antrag_id: None,
        bescheid_id: None,
        anlagen: vec![],
        conditional: false,
        amount: None,
        voluntary: false,
        remind_on: None,
    })
}

/// Which holidays moved a Frist, and the tooltip of its mark.
fn pruefung(kal: Option<(&Kalender, Land)>, land: Option<Land>, s: Sprache) -> (Feiertagspruefung, String) {
    match kal {
        Some((k, l)) => {
            let land = k.eintraege.iter().find(|e| e.schluessel == land_code(l));
            let name = land.and_then(|e| e.name.clone()).unwrap_or_else(|| land_code(l));
            // `nicht_geprueft` stays internal (ADR 0039): a holiday left out only makes the shown
            // Frist earlier, the safe side.
            (
                Feiertagspruefung::Landesfeiertage,
                s.pick(
                    &format!("Statewide public holidays of {name} considered, with the Land of the Finanzamt."),
                    &format!("Gesetzliche Feiertage in {name} berücksichtigt, nach dem Land des Finanzamts."),
                )
                .to_string(),
            )
        }
        None if land.is_none() => (
            Feiertagspruefung::OhneFeiertagspruefung,
            s.pick(
                "Saturday and Sunday considered. Enter the Land of the Finanzamt under Steuern > Einstellungen to consider its holidays too.",
                "Sonnabend und Sonntag berücksichtigt. Trag das Land des Finanzamts unter Steuern > Einstellungen ein, dann gelten auch seine Feiertage.",
            )
            .to_string(),
        ),
        None => (
            Feiertagspruefung::OhneFeiertagspruefung,
            s.pick(
                "Saturday and Sunday considered.",
                "Sonnabend und Sonntag berücksichtigt.",
            )
            .to_string(),
        ),
    }
}

pub fn lage_am(heute: NaiveDate, d: NaiveDate) -> Lage {
    match heute.cmp(&d) {
        std::cmp::Ordering::Less => Lage::Offen,
        std::cmp::Ordering::Equal => Lage::Heute,
        std::cmp::Ordering::Greater => Lage::Abgelaufen,
    }
}

/// Fristen of Meldungen whose rules live in a crate this one cannot depend on (the
/// Einkommensteuererklärung of `decuma-privat`); the server registers the function and
/// `frist.list` lists what it returns for the year.
pub struct WeitereFristen(pub FristenFn);

/// A granted Fristverlängerung: the Frist of (meldungsart, kennung) ends on `bis`, naming the Antrag.
pub struct Fristanpassung {
    pub meldungsart: String,
    pub kennung: String,
    pub bis: NaiveDate,
    pub antrag_id: decuma_core::Uuid,
}
pub struct Fristanpassungen(pub AnpassungenFn);
pub type AnpassungenFn = for<'a> fn(&'a mut Ctx) -> decuma_commands::BoxFuture<'a, Result<Vec<Fristanpassung>, Error>>;
pub type FristenFn = for<'a> fn(&'a mut Ctx, i32) -> decuma_commands::BoxFuture<'a, Result<Vec<Frist>, Error>>;

/// A Frist on a fixed day of rule data (the Einkommensteuererklärung), moved past Saturdays,
/// Sundays and the statewide holidays of the Land of the Finanzamt like every Frist (§ 108 Abs. 3
/// AO). `folge` gives the consequence for a Frist today or passed.
pub async fn feste_frist(
    ctx: &mut Ctx,
    meldungsart: &str,
    zeitraum: Zeitraum,
    roh: NaiveDate,
    norm: &str,
    quelle_url: &str,
    folge: impl Fn(Lage) -> Option<String>,
) -> Result<Frist, Error> {
    let verlauf = Verlauf::laden(ctx).await?;
    let kalender = kalender(ctx).await?;
    let land = verlauf.am("finanzamt_land", roh);
    let kal = kalender.iter().find(|k| k.deckt(roh)).zip(land);
    let (abgabe_bis, verschoben) = verschieben(roh, kal);
    let (feiertagspruefung, hinweis) = pruefung(kal.filter(|(k, _)| k.deckt(abgabe_bis)), land, ctx.sprache);
    let heute = ctx.heute();
    let lage = lage_am(heute, abgabe_bis);
    Ok(Frist {
        meldungsart: meldungsart.into(),
        zeitraum: ZeitraumInfo {
            von: zeitraum.von,
            bis: zeitraum.bis,
            kennung: zeitraum.von.year().to_string(),
        },
        dauerfristverlaengerung: false,
        abgabe_bis,
        zahlung_bis: None,
        schonfrist_bis: None,
        verschoben,
        feiertagspruefung,
        hinweis,
        lage,
        tage: (abgabe_bis - heute).num_days(),
        folge: folge(lage),
        folge_ohne_zahllast: None,
        norm: norm.into(),
        quelle_url: quelle_url.into(),
        antrag_id: None,
        bescheid_id: None,
        anlagen: vec![],
        conditional: false,
        amount: None,
        voluntary: false,
        remind_on: None,
    })
}

/// Due days of the Sozialversicherung (§ 23 Abs. 1 Satz 2 SGB IV, § 28f Abs. 3 SGB IV; kb
/// lohn/sozialversicherung-beitraege.md, "Bankarbeitstag"): a Bankarbeitstag is Monday to Friday,
/// not a statutory holiday at the seat of the Einzugsstelle's Hauptverwaltung and not 24 or 31
/// December. Counted backwards from the month's end, a missing holiday makes the day later than it
/// is; so a day is computed only when the holiday data of that Land cover the month completely
/// (no holiday of the Land left out), else the caller is refused.
#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct SvTermine {
    /// Third-last Bankarbeitstag of the month: the contributions are due.
    #[serde(rename = "due")]
    pub faellig: NaiveDate,
    /// The Beitragsnachweis must be there at the start (0:00) of the fifth-last Bankarbeitstag,
    /// that is by the end (24:00) of this calendar day.
    pub beitragsnachweis_bis: NaiveDate,
}

pub fn sv_termine(monat: NaiveDate, kalender: &[Kalender], sitz: Land) -> Result<SvTermine, Error> {
    let erster = monat.with_day(1).unwrap();
    let letzter = monatsende(erster);
    let land = land_code(sitz);
    let k = kalender
        .iter()
        .find(|k| k.deckt(erster) && k.deckt(letzter))
        .filter(|k| {
            k.eintraege
                .iter()
                .any(|e| e.schluessel == land && e.nicht_geprueft.is_empty())
        })
        .ok_or_else(|| {
            Error::new(
                Code::Conflict,
                format!(
                    "No complete public holidays of the Land {land} are on record for {}-{:02}; the due day of the contributions is not computed.",
                    erster.year(),
                    erster.month()
                ),
            )
            .de(format!(
                "Für {}-{:02} liegen die Feiertage des Landes {land} nicht vollständig vor; der Fälligkeitstag der Beiträge wird nicht berechnet.",
                erster.year(),
                erster.month()
            ))
            .next("Take the due day from the published dates of the Einzugsstelle.")
            .next_de("Fälligkeitstag aus den veröffentlichten Terminen der Einzugsstelle übernehmen")
        })?;
    let mut tage = Vec::new();
    let mut d = letzter;
    while tage.len() < 5 {
        let frei = matches!(d.weekday(), Weekday::Sat | Weekday::Sun)
            || (d.month() == 12 && (d.day() == 24 || d.day() == 31))
            || k.feiertag(&land, d).is_some();
        if !frei {
            tage.push(d);
        }
        d = d.pred_opt().unwrap();
    }
    Ok(SvTermine {
        faellig: tage[2],
        beitragsnachweis_bis: tage[4].pred_opt().unwrap(),
    })
}

fn monatsende(d: NaiveDate) -> NaiveDate {
    (d.with_day(1).unwrap() + Months::new(1)).pred_opt().unwrap()
}

/// The Voranmeldungszeiträume that begin in `jahr`, each by the value valid on its first day, or
/// on the last day of its first month when the value starts inside that month (a business that
/// began then). A quarter whose earlier months have no period of their own is the whole calendar
/// quarter (D-274: a quarterly period stated in November is the fourth quarter, not December).
/// `befreit` and months without a value yield none.
pub fn zeitraeume(jahr: i32, am: impl Fn(NaiveDate) -> Option<Voranmeldungszeitraum>) -> Vec<Zeitraum> {
    let mut out: Vec<Zeitraum> = Vec::new();
    let mut m = NaiveDate::from_ymd_opt(jahr, 1, 1).unwrap();
    while m.year() == jahr {
        let (von, bis) = match am(m).or_else(|| am(monatsende(m))) {
            Some(Voranmeldungszeitraum::Monat) => (m, monatsende(m)),
            // ponytail: a switch inside a quarter runs to the quarter's end; the kb does not cover it.
            Some(Voranmeldungszeitraum::Quartal) => {
                let anfang = NaiveDate::from_ymd_opt(jahr, (m.month() - 1) / 3 * 3 + 1, 1).unwrap();
                let frei = out.last().is_none_or(|z| z.bis < anfang);
                (if frei { anfang } else { m }, monatsende(anfang + Months::new(2)))
            }
            _ => {
                m = m + Months::new(1);
                continue;
            }
        };
        out.push(Zeitraum { von, bis });
        m = bis + Days::new(1);
    }
    out
}

/// The master data with a valid-from date of the Mandant, newest first: read once per query.
pub async fn stammdaten_verlauf(ctx: &mut Ctx) -> Result<std::sync::Arc<Vec<(String, NaiveDate, Value)>>, Error> {
    const KEY: &str = "decuma_mandant::stammdaten_verlauf";
    if let Some(v) = ctx.memo::<std::sync::Arc<Vec<(String, NaiveDate, Value)>>>(KEY) {
        return Ok((*v).clone());
    }
    let v = std::sync::Arc::new(
        sqlx::query_as("select feld, gueltig_ab, wert from stammdaten_stand order by gueltig_ab desc")
            .fetch_all(ctx.db())
            .await?,
    );
    ctx.memo_put(KEY.into(), v.clone());
    Ok(v)
}

/// The master data with a valid-from date of the Mandant.
struct Verlauf(std::sync::Arc<Vec<(String, NaiveDate, Value)>>);

impl Verlauf {
    async fn laden(ctx: &mut Ctx) -> Result<Self, Error> {
        Ok(Self(stammdaten_verlauf(ctx).await?))
    }
    fn am<T: serde::de::DeserializeOwned>(&self, feld: &str, d: NaiveDate) -> Option<T> {
        self.0
            .iter()
            .find(|(f, ab, _)| f == feld && *ab <= d)
            .and_then(|(_, _, w)| serde_json::from_value(w.clone()).ok())
    }
}

async fn regel(ctx: &mut Ctx, meldungsart: &str, d: NaiveDate) -> Result<Regel, Error> {
    let r = decuma_regelwerk::gueltig_lesen(ctx, "frist", meldungsart, d).await?;
    let (quelle_url, inhalt) = r.map(|r| (r.quelle_url, r.inhalt)).ok_or_else(|| {
        Error::new(
            Code::NotFound,
            format!("no Fristen rule data of {meldungsart} for a period ending {d}"),
        )
        .de(format!(
            "Keine Fristenregel für {meldungsart} und einen Zeitraum bis {}.",
            Sprache::De.tag(d)
        ))
        .next("Fristen exist from 2026; take the Frist from the official tax calendar.")
        .next_de("Fristen gibt es ab 2026; entnimm die Frist dem Steuerkalender der Verwaltung.")
    })?;
    Ok(Regel {
        quelle_url,
        eintraege: serde_json::from_value(inhalt).map_err(internal)?,
    })
}

pub async fn kalender(ctx: &mut Ctx) -> Result<Vec<Kalender>, Error> {
    // Read once per query (#31).
    const KEY: &str = "decuma_mandant::fristen::kalender";
    if let Some(k) = ctx.memo::<Vec<Kalender>>(KEY) {
        return Ok((*k).clone());
    }
    let k = kalender_lesen(ctx).await?;
    ctx.memo_put(KEY.into(), k.clone());
    Ok(k)
}

async fn kalender_lesen(ctx: &mut Ctx) -> Result<Vec<Kalender>, Error> {
    let rows: Vec<(NaiveDate, Option<NaiveDate>, Value)> = sqlx::query_as(
        "select gueltig_ab, gueltig_bis, inhalt from regelwerk_version where art = 'frist' and kennung = 'feiertage'",
    )
    .fetch_all(ctx.db())
    .await?;
    rows.into_iter()
        .map(|(ab, bis, inhalt)| {
            Ok(Kalender {
                ab,
                bis: bis.unwrap_or(NaiveDate::MAX),
                eintraege: serde_json::from_value(inhalt).map_err(internal)?,
            })
        })
        .collect()
}

async fn mit_daten(
    ctx: &mut Ctx,
    verlauf: &Verlauf,
    kalender: &[Kalender],
    meldungsart: &str,
    zeitraum: Zeitraum,
) -> Result<Frist, Error> {
    let regel = regel(ctx, meldungsart, zeitraum.bis).await?;
    let dfv = verlauf.am("dauerfristverlaengerung", zeitraum.von).unwrap_or(false);
    let land = verlauf.am("finanzamt_land", zeitraum.bis);
    berechnen(
        meldungsart,
        zeitraum,
        &regel,
        kalender,
        land,
        dfv,
        ctx.heute(),
        ctx.sprache,
    )
}

/// The Frist of one Meldung of the Mandant in `ctx` (for the Meldung engine, e.g. the warning
/// `frist_expired` with `folge`).
pub async fn frist_der_meldung(ctx: &mut Ctx, meldungsart: &str, zeitraum: Zeitraum) -> Result<Frist, Error> {
    let verlauf = Verlauf::laden(ctx).await?;
    let kalender = kalender(ctx).await?;
    mit_daten(ctx, &verlauf, &kalender, meldungsart, zeitraum).await
}

/// The Frist of a Meldungsart and period with the Land given by the caller (payroll: the Land of
/// the Betriebsstätte, its Finanzamt), without a Dauerfristverlängerung.
pub async fn frist_mit_land(
    ctx: &mut Ctx,
    meldungsart: &str,
    zeitraum: Zeitraum,
    land: Option<Land>,
) -> Result<Frist, Error> {
    let regel = regel(ctx, meldungsart, zeitraum.bis).await?;
    let kalender = kalender(ctx).await?;
    berechnen(
        meldungsart,
        zeitraum,
        &regel,
        &kalender,
        land,
        false,
        ctx.heute(),
        ctx.sprache,
    )
}

#[derive(Deserialize, schemars::JsonSchema)]
#[schemars(rename = "FristenListePayload")]
#[serde(deny_unknown_fields)]
pub struct ListePayload {
    /// Default: the year of today.
    #[serde(default)]
    #[serde(rename = "year")]
    pub jahr: Option<i32>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct FristenListe {
    #[serde(rename = "year")]
    pub jahr: i32,
    pub fristen: Vec<Frist>,
}

/// Lines of a key a Kleinunternehmer declares too (reverse charge, Erwerb) in the period.
pub async fn meldet_trotzdem(ctx: &mut Ctx, z: Zeitraum) -> Result<bool, Error> {
    Ok(sqlx::query_scalar(
        "select exists(select 1 from buchungszeile l where l.meldedatum between $1 and $2
           and l.steuerschluessel in (
             select e->>'schluessel' from regelwerk_version r, jsonb_array_elements(r.inhalt) e
             where r.art = 'steuerschluessel' and (e->>'erklaerung_auch_kleinunternehmer')::boolean))",
    )
    .bind(z.von)
    .bind(z.bis)
    .fetch_one(ctx.db())
    .await?)
}

pub struct Liste;

impl Command for Liste {
    const NAME: &'static str = "frist.list";
    const DESCRIPTION: &'static str = "The Fristen of the Umsatzsteuer-Voranmeldung for the periods of a year (with the Schonfrist of the payment), of the Zusammenfassende Meldungen with a reportable turnover, of the Einkommensteuererklärung of that Veranlagungsjahr, and the yearly returns of that year by Rechtsform (Körperschaftsteuer-, Gewerbesteuer-, Feststellungs-, Einkommensteuer- and Umsatzsteuererklärung, with their Anlagen; a missing fact is a warning annual_return_question naming the Command to state it), the Vorauszahlungen of tax_payment.plan with an amount (meldungsart vorauszahlung, kennung the key of the row), computed from rule data, master data and today.";
    const KIND: Kind = Kind::Query;
    type Payload = ListePayload;
    type Output = FristenListe;
    async fn handle(p: ListePayload, ctx: &mut Ctx) -> Result<FristenListe, Error> {
        let jahr = p.jahr.unwrap_or(ctx.heute().year());
        if !(2000..=2100).contains(&jahr) {
            return Err(Error::new(Code::Validation, "jahr is a year").de("jahr ist ein Jahr."));
        }
        let verlauf = Verlauf::laden(ctx).await?;
        let kalender = kalender(ctx).await?;
        let mut fristen = Vec::new();
        for z in zeitraeume(jahr, |d| verlauf.am("voranmeldungszeitraum", d)) {
            // A Kleinunternehmer has no Voranmeldung and no Frist for it, except a period with tax
            // he declares too (§ 19 Abs. 1 Satz 2, § 18 Abs. 4a UStG; kb kleinunternehmer-19-ustg.md).
            if verlauf.am::<bool>("kleinunternehmer", z.von) == Some(true)
                && verlauf.am::<bool>("kleinunternehmer", z.bis) == Some(true)
                && !meldet_trotzdem(ctx, z).await?
            {
                continue;
            }
            fristen.push(mit_daten(ctx, &verlauf, &kalender, UMSATZSTEUER_VORANMELDUNG, z).await?);
        }
        if let Ok(w) = ctx.services.get::<WeitereFristen>() {
            fristen.extend((w.0)(ctx, jahr).await?);
        }
        if let Ok(a) = ctx.services.get::<Fristanpassungen>() {
            let heute = ctx.heute();
            for x in (a.0)(ctx).await? {
                for f in fristen
                    .iter_mut()
                    .filter(|f| f.meldungsart == x.meldungsart && f.zeitraum.kennung == x.kennung)
                {
                    f.abgabe_bis = x.bis;
                    f.lage = lage_am(heute, x.bis);
                    f.tage = (x.bis - heute).num_days();
                    f.verschoben.clear();
                    f.antrag_id = Some(x.antrag_id);
                }
            }
        }
        for f in &mut fristen {
            if erledigt(ctx, f).await? {
                f.lage = Lage::Erledigt;
                f.clear_consequence();
            }
        }
        Ok(FristenListe { jahr, fristen })
    }
}

/// The Meldung of a Frist is transmitted: one row in `uebermittelt`, whichever way it went
/// (ERiC, by hand, recorded as filed elsewhere). The Einkommensteuererklärung of spouses with
/// Einzelveranlagung is two Meldungen (`-a`, `-b`): both. Other Fristen (Einspruchsfrist) leave the
/// list at their own step.
async fn erledigt(ctx: &mut Ctx, f: &Frist) -> Result<bool, Error> {
    let praefix = match f.meldungsart.as_str() {
        UMSATZSTEUER_VORANMELDUNG => "ustva",
        ZUSAMMENFASSENDE_MELDUNG => "zm",
        "einkommensteuer" => "est",
        "umsatzsteuererklaerung" => "ust",
        "koerperschaftsteuererklaerung" => "kst",
        "gewerbesteuererklaerung" => "gewst",
        _ => return Ok(false),
    };
    // The transmitted Meldungen are read once per query, not once per Frist (#31).
    const KEY: &str = "decuma_mandant::fristen::uebermittelt";
    let alle = match ctx.memo::<std::collections::BTreeSet<String>>(KEY) {
        Some(a) => a,
        None => {
            let a: std::collections::BTreeSet<String> = sqlx::query_scalar("select distinct meldung from uebermittelt")
                .fetch_all(ctx.db())
                .await?
                .into_iter()
                .collect();
            ctx.memo_put(KEY.into(), a.clone());
            std::sync::Arc::new(a)
        }
    };
    let m = format!("{praefix}-{}", f.zeitraum.kennung);
    Ok(alle.contains(&m) || (alle.contains(&format!("{m}-a")) && alle.contains(&format!("{m}-b"))))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(s: &str) -> NaiveDate {
        s.parse().unwrap()
    }

    fn daten() -> (Regel, Kalender) {
        let alle = decuma_regelwerk::inhalte(&decuma_regelwerk::eingebaut());
        let get = |k: &str| alle.iter().find(|v| v.1 == k).expect(k).clone();
        let r = get(UMSATZSTEUER_VORANMELDUNG);
        let f = get("feiertage");
        (
            Regel {
                quelle_url: String::new(),
                eintraege: serde_json::from_value(r.3).unwrap(),
            },
            Kalender {
                ab: f.2,
                bis: d("2027-12-31"),
                eintraege: serde_json::from_value(f.3).unwrap(),
            },
        )
    }

    fn monat(j: i32, m: u32) -> Zeitraum {
        let von = NaiveDate::from_ymd_opt(j, m, 1).unwrap();
        Zeitraum {
            von,
            bis: monatsende(von),
        }
    }

    fn quartal(j: i32, q: u32) -> Zeitraum {
        let von = NaiveDate::from_ymd_opt(j, q * 3 - 2, 1).unwrap();
        Zeitraum {
            von,
            bis: monatsende(NaiveDate::from_ymd_opt(j, q * 3, 1).unwrap()),
        }
    }

    /// kb fristen/feiertage-und-fristverschiebung.md, table "Anwendung": every Voranmeldung of
    /// 2026 and 2027, without and with Dauerfristverlängerung, for any Finanzamt.
    const ANWENDUNG: [(&str, &str, &str); 24] = [
        ("2026-01", "2026-02-10", "2026-03-10"),
        ("2026-02", "2026-03-10", "2026-04-10"),
        ("2026-03", "2026-04-10", "2026-05-11"),
        ("2026-04", "2026-05-11", "2026-06-10"),
        ("2026-05", "2026-06-10", "2026-07-10"),
        ("2026-06", "2026-07-10", "2026-08-10"),
        ("2026-07", "2026-08-10", "2026-09-10"),
        ("2026-08", "2026-09-10", "2026-10-12"),
        ("2026-09", "2026-10-12", "2026-11-10"),
        ("2026-10", "2026-11-10", "2026-12-10"),
        ("2026-11", "2026-12-10", "2027-01-11"),
        ("2026-12", "2027-01-11", "2027-02-10"),
        ("2027-01", "2027-02-10", "2027-03-10"),
        ("2027-02", "2027-03-10", "2027-04-12"),
        ("2027-03", "2027-04-12", "2027-05-10"),
        ("2027-04", "2027-05-10", "2027-06-10"),
        ("2027-05", "2027-06-10", "2027-07-12"),
        ("2027-06", "2027-07-12", "2027-08-10"),
        ("2027-07", "2027-08-10", "2027-09-10"),
        ("2027-08", "2027-09-10", "2027-10-11"),
        ("2027-09", "2027-10-11", "2027-11-10"),
        ("2027-10", "2027-11-10", "2027-12-10"),
        ("2027-11", "2027-12-10", "2028-01-10"),
        ("2027-12", "2028-01-10", "2028-02-10"),
    ];

    #[test]
    fn golden_monthly_and_quarterly_with_and_without_dfv_for_every_land() {
        let (r, k) = daten();
        let heute = d("2026-01-01");
        let laender: Vec<Land> = k
            .eintraege
            .iter()
            .filter(|e| e.schluessel != "bund")
            .map(|e| serde_json::from_value(Value::String(e.schluessel.clone())).unwrap())
            .collect();
        assert_eq!(laender.len(), 16);
        for (zr, ohne, mit) in ANWENDUNG {
            let (j, m) = (zr[..4].parse().unwrap(), zr[5..].parse().unwrap());
            let mut zeitraeume = vec![monat(j, m)];
            if m % 3 == 0 {
                zeitraeume.push(quartal(j, m / 3));
            }
            for z in zeitraeume {
                for &land in &laender {
                    for (dfv, soll) in [(false, ohne), (true, mit)] {
                        let f = berechnen(
                            "x",
                            z,
                            &r,
                            std::slice::from_ref(&k),
                            Some(land),
                            dfv,
                            heute,
                            Sprache::De,
                        )
                        .unwrap();
                        assert_eq!(
                            (f.abgabe_bis, f.zahlung_bis),
                            (d(soll), Some(d(soll))),
                            "{zr} {land:?} dfv {dfv}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn periods_follow_the_voranmeldungszeitraum_valid_on_their_first_day() {
        let quartal_ab_juli = |t: NaiveDate| {
            Some(if t < d("2026-07-01") {
                Voranmeldungszeitraum::Monat
            } else {
                Voranmeldungszeitraum::Quartal
            })
        };
        let z: Vec<String> = zeitraeume(2026, quartal_ab_juli)
            .iter()
            .map(Zeitraum::kennung)
            .collect();
        assert_eq!(
            z,
            [
                "2026-01", "2026-02", "2026-03", "2026-04", "2026-05", "2026-06", "2026-Q3", "2026-Q4"
            ]
        );
        assert!(zeitraeume(2026, |_| Some(Voranmeldungszeitraum::Befreit)).is_empty());
    }

    #[test]
    fn a_quarterly_period_stated_inside_a_quarter_is_the_whole_quarter() {
        // D-274: "Jedes Quartal" answered on 24 November 2026 gave "Voranmeldung Dezember 2026".
        let ab = |von: &'static str, v: Voranmeldungszeitraum| move |t: NaiveDate| (t >= d(von)).then_some(v);
        let k = |z: Vec<Zeitraum>| z.iter().map(Zeitraum::kennung).collect::<Vec<_>>();
        assert_eq!(
            k(zeitraeume(2026, ab("2026-11-24", Voranmeldungszeitraum::Quartal))),
            ["2026-Q4"]
        );
        assert_eq!(
            k(zeitraeume(2026, ab("2026-01-01", Voranmeldungszeitraum::Quartal))),
            ["2026-Q1", "2026-Q2", "2026-Q3", "2026-Q4"]
        );
        // A monthly period that begins inside a month includes that month.
        assert_eq!(
            k(zeitraeume(2026, ab("2026-11-24", Voranmeldungszeitraum::Monat))),
            ["2026-11", "2026-12"]
        );
    }
}
