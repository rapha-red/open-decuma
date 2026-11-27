//! The Anlagenverzeichnis (kb jahresabschluss/anlagenverzeichnis-und-afa.md): the treatment of a
//! purchase by its cost and the choice of the year, the useful life with its origin, the Abgang,
//! the registers and the Anlagenspiegel of § 284 Abs. 3 HGB. Pure; the Commands feed it records.

use chrono::NaiveDate;
use decuma_buchhaltung::anlage::{self, Behandlung, Grenzen, Wahl};
use decuma_core::Betrag;
use serde::{Deserialize, Serialize};

use crate::afa::{self, Herkunft, Linear, Vorschlag, Zeitanteil};
use crate::regeln::Regeln;

/// What the product asks before it books a treatment (a Rückfrage, never a default).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, schemars::JsonSchema)]
#[serde(tag = "question", rename_all = "snake_case")]
pub enum Frage {
    /// Sofortabzug or Sammelposten for the Wirtschaftsjahr is not chosen yet (§ 6 Abs. 2a Satz 5 EStG).
    WahlDesJahres,
    /// Whether the asset can be used on its own (§ 6 Abs. 2 Satz 2 EStG): the person decides.
    SelbstaendigNutzbar,
    /// The year already has the other choice; it holds for every asset of the year.
    WahlFestgelegt { wahl: String },
    /// The useful life: a deviation from the proposal (or no proposal) needs years and a reason.
    Nutzungsdauer,
}

/// The Anschaffungskosten of a purchase: without the deductible Vorsteuer, with it when it is not
/// deductible (§ 9b Abs. 1 EStG).
pub fn anschaffungskosten(netto: Betrag, steuer: Betrag, vorsteuerabzug: bool) -> Betrag {
    if vorsteuerabzug { netto } else { netto + steuer }
}

/// The treatment of an abnutzbares bewegliches asset. `wahl`: the choice of the year, if made;
/// `selbstaendig`: the person's answer; `gewuenscht`: the treatment asked for (Sofortabzug or
/// Sammelposten), checked against the choice of the year.
pub fn behandeln(
    ak: Betrag,
    wahl: Option<Wahl>,
    selbstaendig: Option<bool>,
    gewuenscht: Option<Wahl>,
    g: &Grenzen,
) -> Result<Behandlung, Frage> {
    if ak > g.sammelposten {
        return Ok(Behandlung::Anlage);
    }
    match selbstaendig {
        None => return Err(Frage::SelbstaendigNutzbar),
        // Not usable on its own: written off together with the asset it belongs to.
        Some(false) => return Ok(Behandlung::Anlage),
        Some(true) => {}
    }
    if let (Some(w), Some(x)) = (wahl, gewuenscht)
        && w != x
        && ak > g.aufwand
    {
        return Err(Frage::WahlFestgelegt {
            wahl: match w {
                Wahl::Sofortabzug => "sofortabzug",
                Wahl::Sammelposten => "sammelposten",
            }
            .into(),
        });
    }
    anlage::einordnen(ak, wahl.or(gewuenscht), g).map_err(|_| Frage::WahlDesJahres)
}

/// The useful life to use: the person's input (years, origin, reason), else the proposal. A
/// deviation from the proposal, or an asset without one, is the person's own estimate with a
/// reason; nothing is set without it.
pub fn nutzungsdauer(
    vorschlag: Option<&Vorschlag>,
    eingabe: Option<(u32, Herkunft, &str)>,
) -> Result<(u32, Herkunft, bool), Frage> {
    match (vorschlag, eingabe) {
        (Some(v), None) => Ok((v.jahre, Herkunft::von(v), false)),
        (Some(v), Some((j, _, _))) if j == v.jahre => Ok((j, Herkunft::von(v), false)),
        (_, Some((j, Herkunft::EigeneSchaetzung, grund))) if j > 0 && !grund.trim().is_empty() => {
            Ok((j, Herkunft::EigeneSchaetzung, vorschlag.is_some()))
        }
        (None, Some((j, h @ Herkunft::Tabelle, grund))) if j > 0 && !grund.trim().is_empty() => Ok((j, h, false)),
        _ => Err(Frage::Nutzungsdauer),
    }
}

/// A building's purchase without the split of its cost onto Grund und Boden: none of its lines is
/// on the Konto of Grund und Boden and the person did not say it holds none (H 7.3 EStH,
/// Kaufpreisaufteilung; no Restwertmethode).
pub fn aufteilung_fehlt(linien: &[&str], grund_und_boden: Option<&str>, ohne_grund_und_boden: bool) -> bool {
    !ohne_grund_und_boden && !grund_und_boden.is_some_and(|l| linien.contains(&l))
}

// Internal: kb anlagenverzeichnis-und-afa.md, "Anlagen im Bau und geleistete Anzahlungen"
/// An Anlage im Bau or an Anzahlung completed into the Konto of its kind: it entered its position
/// by an Umbuchung on the day of completion (`lieferung`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ImBau {
    /// The Konto im Bau or of the Anzahlung.
    pub konto: String,
    /// The day of the first cost on it.
    pub zugang: NaiveDate,
}

/// An Anlage of the Verzeichnis as the computations read it.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Anlage {
    #[serde(rename = "name")]
    pub bezeichnung: String,
    pub konto: String,
    #[serde(rename = "treatment", alias = "behandlung")]
    pub behandlung: String,
    #[serde(rename = "acquisition_cost", alias = "anschaffungskosten")]
    pub anschaffungskosten: Betrag,
    pub lieferung: NaiveDate,
    #[serde(default)]
    #[serde(rename = "years")]
    pub jahre: Option<u32>,
    #[serde(default)]
    pub voll_im_ersten_jahr: bool,
    #[serde(default)]
    pub abgang: Option<NaiveDate>,
    /// How the share of the year of the Abgang is counted: the person's answer, no default.
    #[serde(default)]
    pub zeitanteil: Option<Zeitanteil>,
    /// A building: the yearly rate in percent (§ 7 Abs. 4 EStG) instead of a useful life.
    #[serde(default)]
    pub satz: Option<Betrag>,
    /// The Konto of its Abschreibung (the kind's); none: Abschreibungen auf Sachanlagen.
    #[serde(default)]
    pub afa_konto: Option<String>,
    #[serde(default)]
    pub nachtraege: Vec<afa::Nachtrag>,
    /// Completed from an Anlage im Bau (lieferung is the day of completion).
    #[serde(default)]
    pub im_bau: Option<ImBau>,
    /// Left this position by an Umbuchung on this day (the Anlage im Bau after completion).
    #[serde(default)]
    pub umgebucht_am: Option<NaiveDate>,
}

impl Anlage {
    pub fn behandlung(&self) -> Behandlung {
        match self.behandlung.as_str() {
            "gwg" => Behandlung::Gwg,
            "sammelposten" => Behandlung::Sammelposten,
            "aufwand" => Behandlung::Aufwand,
            _ => Behandlung::Anlage,
        }
    }
    pub fn linear(&self) -> Option<Linear> {
        Some(Linear {
            anschaffungskosten: self.anschaffungskosten,
            lieferung: self.lieferung,
            jahre: if self.satz.is_some() {
                self.jahre.unwrap_or(0)
            } else {
                self.jahre?
            },
            voll_im_ersten_jahr: self.voll_im_ersten_jahr,
        })
    }
    /// The cost with the nachträgliche Anschaffungskosten up to the Stichtag of `jahr`.
    pub fn ak_bis(&self, jahr: i32, wj_monat: u32) -> Betrag {
        self.anschaffungskosten
            + self
                .nachtraege
                .iter()
                .filter(|n| afa::wj_jahr(n.datum, wj_monat) <= jahr)
                .map(|n| n.betrag)
                .sum::<Betrag>()
    }
    /// The parts for the Anlagenspiegel per position: a completed Anlage im Bau is also the entry
    /// of its Konto im Bau up to the Umbuchung.
    pub fn teile(&self) -> Vec<Anlage> {
        let mut out = vec![self.clone()];
        if let Some(b) = &self.im_bau {
            out.push(Anlage {
                konto: b.konto.clone(),
                lieferung: b.zugang,
                jahre: None,
                satz: None,
                nachtraege: vec![],
                im_bau: None,
                umgebucht_am: Some(self.lieferung),
                abgang: None,
                ..self.clone()
            });
        }
        out
    }
    /// The Konto that holds the Anlage at a day (the Konto im Bau before completion).
    pub fn konto_am(&self, tag: NaiveDate) -> &str {
        match &self.im_bau {
            Some(b) if tag < self.lieferung => &b.konto,
            _ => &self.konto,
        }
    }
    /// The Abschreibung of a Wirtschaftsjahr (a GWG in full in its year, a pool by fifths from the
    /// rule data, an Anlage by its plan; in the year of an Abgang the share up to it).
    pub fn afa(&self, jahr: i32, r: &Regeln, wj_monat: u32, rundung_fuenftel: anlage::Rundung) -> Betrag {
        let erstes = afa::wj_jahr(self.lieferung, wj_monat);
        if let Some(a) = self.abgang
            && afa::wj_jahr(a, wj_monat) < jahr
            && self.behandlung() == Behandlung::Anlage
        {
            return Betrag::ZERO;
        }
        match self.behandlung() {
            Behandlung::Gwg => {
                if jahr == erstes {
                    self.anschaffungskosten
                } else {
                    Betrag::ZERO
                }
            }
            // § 6 Abs. 2a Satz 3 EStG: an Abgang does not reduce the pool.
            Behandlung::Sammelposten => anlage::aufloesung(self.anschaffungskosten, erstes, jahr, rundung_fuenftel),
            Behandlung::Aufwand => Betrag::ZERO,
            Behandlung::Anlage => {
                let Some(l) = self.linear() else { return Betrag::ZERO };
                match self.abgang.filter(|a| afa::wj_jahr(*a, wj_monat) == jahr) {
                    // Without the person's answer nothing is computed for the year of the Abgang.
                    Some(a) => match self.zeitanteil {
                        Some(z) => afa::bis_abgang(&l, self.satz, &self.nachtraege, wj_monat, r.rundung, a, z).0,
                        None => Betrag::ZERO,
                    },
                    None => afa::im_jahr(
                        &afa::plan_voll(&l, self.satz, &self.nachtraege, wj_monat, r.rundung),
                        jahr,
                    ),
                }
            }
        }
    }
    /// Abschreibungen accumulated up to the Stichtag of `jahr`.
    pub fn kumuliert(&self, jahr: i32, r: &Regeln, wj_monat: u32, f: anlage::Rundung) -> Betrag {
        let erstes = afa::wj_jahr(self.lieferung, wj_monat);
        (erstes..=jahr).map(|j| self.afa(j, r, wj_monat, f)).sum()
    }
}

/// The Abgang of an Anlage: the Abschreibung of its year up to the day and the book value left,
/// which are expense, and the proceeds without Umsatzsteuer, which are income. When a share of a
/// year is due, its unit is a parameter: the amount is offered to the person to confirm.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, schemars::JsonSchema)]
pub struct Abgang {
    /// None while the way of counting is not answered.
    pub afa: Option<Betrag>,
    pub restbuchwert: Option<Betrag>,
    pub ertrag: Betrag,
    /// A Rückfrage without a preselected answer: how the share of the year is counted.
    #[serde(rename = "question")]
    pub frage: bool,
}

/// No product default (verdict 6 of 2026-11-25): a share of a year is computed only with the
/// person's own setting `z`; without it the Abgang asks and nothing is booked. `satz` and
/// `nachtraege` as in the plan (a building, nachträgliche Anschaffungskosten).
#[allow(clippy::too_many_arguments)]
pub fn abgang(
    a: &Linear,
    satz: Option<Betrag>,
    nachtraege: &[afa::Nachtrag],
    wj_monat: u32,
    r: &Regeln,
    tag: NaiveDate,
    erloes: Betrag,
    z: Option<Zeitanteil>,
) -> Abgang {
    let bis = |z| afa::bis_abgang(a, satz, nachtraege, wj_monat, r.rundung, tag, z);
    // Whatever the unit, nothing is left to share when the year starts at book value zero.
    let (null, rest0) = bis(Zeitanteil::MonateOhneAbgangsmonat);
    let (mit, _) = bis(Zeitanteil::MonateMitAbgangsmonat);
    if null.is_zero() && mit.is_zero() {
        return Abgang {
            afa: Some(Betrag::ZERO),
            restbuchwert: Some(rest0),
            ertrag: erloes,
            frage: false,
        };
    }
    match z {
        Some(z) => {
            let (afa, rest) = bis(z);
            Abgang {
                afa: Some(afa),
                restbuchwert: Some(rest),
                ertrag: erloes,
                frage: false,
            }
        }
        None => Abgang {
            afa: None,
            restbuchwert: None,
            ertrag: erloes,
            frage: true,
        },
    }
}

/// The candidates of every unit of the share, for the Rückfrage.
pub fn abgang_kandidaten(
    a: &Linear,
    satz: Option<Betrag>,
    nachtraege: &[afa::Nachtrag],
    wj_monat: u32,
    r: &Regeln,
    tag: NaiveDate,
) -> Vec<(Zeitanteil, Betrag)> {
    [
        Zeitanteil::MonateOhneAbgangsmonat,
        Zeitanteil::MonateMitAbgangsmonat,
        Zeitanteil::Tage,
    ]
    .into_iter()
    .map(|z| (z, afa::bis_abgang(a, satz, nachtraege, wj_monat, r.rundung, tag, z).0))
    .collect()
}

/// Which register an asset belongs to (R 5.4 Abs. 1 EStR; § 6 Abs. 2 Satz 4 EStG): (Bestandsverzeichnis,
/// Verzeichnis der geringwertigen Wirtschaftsgüter). GWG, pool and the expense limit stay out of
/// the Bestandsverzeichnis; the list of GWG holds those above the expense limit.
pub fn verzeichnisse(b: Behandlung) -> (bool, bool) {
    match b {
        Behandlung::Anlage => (true, false),
        Behandlung::Gwg => (false, true),
        Behandlung::Sammelposten | Behandlung::Aufwand => (false, false),
    }
}

/// One row of the Anlagenspiegel (§ 284 Abs. 3 HGB), per position of the Anlagevermögen.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Spiegelzeile {
    pub position: String,
    pub anschaffungskosten_beginn: Betrag,
    pub zugaenge: Betrag,
    pub abgaenge: Betrag,
    /// Umbuchungen (§ 284 Abs. 3 Satz 2 HGB): an Anlage im Bau completed, minus in its row, plus in
    /// the row of its kind; over all rows they sum to zero.
    #[serde(default)]
    pub umbuchungen: Betrag,
    pub anschaffungskosten_ende: Betrag,
    pub abschreibungen_beginn: Betrag,
    pub abschreibungen_jahr: Betrag,
    pub abschreibungen_abgaenge: Betrag,
    pub abschreibungen_ende: Betrag,
    pub buchwert_ende: Betrag,
    pub buchwert_vorjahr: Betrag,
}

/// The Anlagenspiegel of the Wirtschaftsjahr `jahr` for the assets of one position. A GWG shows as
/// an Abgang in its year only with the setting of the Mandant `gwg_als_abgang` (default no; kb
/// anlagenverzeichnis-und-afa.md: one setting for this Anlagenspiegel and the one of the E-Bilanz,
/// no Rückfrage; book value and result are the same either way).
pub fn spiegel(
    position: &str,
    anlagen: &[Anlage],
    jahr: i32,
    r: &Regeln,
    wj_monat: u32,
    f: anlage::Rundung,
    gwg_als_abgang: bool,
) -> Spiegelzeile {
    let mut z = Spiegelzeile {
        position: position.into(),
        ..Default::default()
    };
    for a in anlagen.iter().filter(|a| a.behandlung() != Behandlung::Aufwand) {
        let zugang = afa::wj_jahr(a.lieferung, wj_monat);
        let weg = a
            .abgang
            .map(|t| afa::wj_jahr(t, wj_monat))
            .or_else(|| (a.behandlung() == Behandlung::Gwg && gwg_als_abgang).then_some(zugang));
        let umgebucht = a.umgebucht_am.map(|t| afa::wj_jahr(t, wj_monat));
        if zugang > jahr || weg.is_some_and(|w| w < jahr) || umgebucht.is_some_and(|u| u < jahr) {
            continue;
        }
        let vor = a.kumuliert(jahr - 1, r, wj_monat, f);
        let jetzt = a.afa(jahr, r, wj_monat, f);
        if zugang == jahr && a.im_bau.is_some() {
            z.umbuchungen += a.anschaffungskosten;
        } else if zugang == jahr {
            z.zugaenge += a.anschaffungskosten;
        } else {
            z.anschaffungskosten_beginn += a.ak_bis(jahr - 1, wj_monat);
            z.abschreibungen_beginn += vor;
        }
        z.zugaenge += a.ak_bis(jahr, wj_monat) - a.ak_bis(jahr - 1, wj_monat);
        z.abschreibungen_jahr += jetzt;
        if weg == Some(jahr) {
            z.abgaenge += a.ak_bis(jahr, wj_monat);
            z.abschreibungen_abgaenge += vor + jetzt;
        }
        if umgebucht == Some(jahr) {
            z.umbuchungen -= a.anschaffungskosten;
        }
    }
    z.anschaffungskosten_ende = z.anschaffungskosten_beginn + z.zugaenge - z.abgaenge + z.umbuchungen;
    z.abschreibungen_ende = z.abschreibungen_beginn + z.abschreibungen_jahr - z.abschreibungen_abgaenge;
    z.buchwert_ende = z.anschaffungskosten_ende - z.abschreibungen_ende;
    z.buchwert_vorjahr = z.anschaffungskosten_beginn - z.abschreibungen_beginn;
    z
}
