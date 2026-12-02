//! Geringwertige Wirtschaftsgüter and Sammelposten (Books 4 block 3, verdict 5a; kb
//! buchfuehrung/hardware-gwg-nutzungsdauer.md, § 6 Abs. 2 and 2a EStG): how an acquisition is
//! treated by its net cost and the choice of the year, and the yearly dissolution of the pools.
//! Pure rules; the limits are rule data (`grenze` `gwg`).

use decuma_core::Betrag;
use rust_decimal::RoundingStrategy;

/// The limits of the year (rule data `grenze` `gwg`), each included.
#[derive(Debug, Clone, Copy)]
pub struct Grenzen {
    pub aufwand: Betrag,
    pub gwg: Betrag,
    pub sammelposten: Betrag,
    /// The rounding of a fifth (entry `rundung_fuenftel`).
    pub rundung: Rundung,
}

/// The rounding of a fifth of a Sammelposten (a parameter, no source gives one).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rundung {
    /// To the cent, half away from zero (the default).
    Kaufmaennisch,
    /// Cut to the cent.
    Abgeschnitten,
}

impl Rundung {
    pub fn aus(wert: &str) -> Option<Self> {
        match wert {
            "kaufmaennisch" => Some(Rundung::Kaufmaennisch),
            "abgeschnitten" => Some(Rundung::Abgeschnitten),
            _ => None,
        }
    }
}

/// The choice of the Wirtschaftsjahr for every asset above the expense limit up to the pool
/// limit (§ 6 Abs. 2a Satz 5 EStG: one choice for all assets of the year).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wahl {
    Sofortabzug,
    Sammelposten,
}

/// The treatment of one acquisition, with its Konten in SKR04 (asset, expense).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Behandlung {
    /// Up to the expense limit: an expense of its kind.
    Aufwand,
    /// GWG: asset 0670, written off in full in the year of acquisition on 6260.
    Gwg,
    /// Into the pool of the year: 0675, dissolved by one fifth per year on 6264.
    Sammelposten,
    /// An ordinary asset with Absetzung für Abnutzung.
    Anlage,
}

impl Behandlung {
    /// (asset Konto, expense Konto) in SKR04, kb section "Konten und Buchung in SKR04 und SKR03".
    pub fn konten(self) -> Option<(&'static str, &'static str)> {
        match self {
            Behandlung::Gwg => Some(("0670", "6260")),
            Behandlung::Sammelposten => Some(("0675", "6264")),
            Behandlung::Aufwand | Behandlung::Anlage => None,
        }
    }
}

/// The cost of one acquisition (kb buchfuehrung/hardware-gwg-nutzungsdauer.md, "Folgen für die
/// Software"). The limits are held against the Nettowert: the price without any Vorsteuer it
/// contains, deductible or not (§ 6 Abs. 2 Satz 1 EStG; R 9b Abs. 2 Satz 1 und 2 EStR). Booked,
/// written off or put into the pool are the Anschaffungskosten: with the Vorsteuer that is not
/// deductible (§ 9b Abs. 1 EStG; R 9b Abs. 1 Satz 1 EStR).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Kosten {
    pub nettowert: Betrag,
    pub anschaffungskosten: Betrag,
}

impl Kosten {
    /// A price that contains no Vorsteuer, or whose Vorsteuer is deducted: both are the price.
    pub fn netto(b: Betrag) -> Self {
        Kosten {
            nettowert: b,
            anschaffungskosten: b,
        }
    }
}

/// A line that is a purchase itself: its base line, or a line posted without a key; not a tax line.
pub fn kauf(rolle: Option<&str>) -> bool {
    matches!(rolle, None | Some("basis"))
}

/// The Kosten of the purchase line `i` among the Soll lines of a Buchung in their order (Konto,
/// amount, role): the line, plus the Vorsteuer that is not deductible booked on its Konto after it
/// (journal::ableiten) up to the next purchase line (§ 9b Abs. 1 EStG; R 9b Abs. 1 Satz 1 EStR).
/// One line is one Wirtschaftsgut: the limits hold per asset (§ 6 Abs. 2 Satz 1 EStG).
pub fn kosten_der_zeile(zeilen: &[(String, Betrag, Option<String>)], i: usize) -> Kosten {
    let (konto, basis, _) = &zeilen[i];
    let nicht_abziehbar: Betrag = zeilen[i + 1..]
        .iter()
        .take_while(|z| !kauf(z.2.as_deref()))
        .filter(|z| &z.0 == konto && z.2.as_deref() == Some("nicht_abziehbar"))
        .map(|z| z.1)
        .sum();
    Kosten {
        nettowert: *basis,
        anschaffungskosten: *basis + nicht_abziehbar,
    }
}

/// The highest rate of the Steuerschlüssel of a Kontenplan: no invoice shows more tax.
pub fn hoechster_satz(plan: &crate::journal::Plan) -> Betrag {
    plan.schluessel.iter().filter_map(|r| r.satz).max().unwrap_or_default()
}

/// What is wrong with the tax an invoice shows on a line without a rate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Steuerangabe {
    /// Not given, and the treatment depends on it.
    Fehlt,
    /// Below 0 or above the tax at the highest rate.
    Unmoeglich,
}

/// The Kosten of a line booked without a rate (a Mandant without Vorsteuerabzug, or a price with
/// no tax shown): the Nettowert is the price without the tax the invoice shows (R 9b Abs. 2 Satz 1
/// und 2 EStR), at most the tax at `satz`, the highest rate. Unknown, the price is the Nettowert
/// only where the treatment is the same at every possible tax; else it is asked.
pub fn ohne_satz(
    k: Kosten,
    steuer: Option<Betrag>,
    satz: Betrag,
    art: Option<&Anlageart>,
    g: &Grenzen,
) -> Result<Kosten, Steuerangabe> {
    let hoechstens = crate::regeln::steuer_aus_brutto(k.nettowert, satz);
    let ohne = |s: Betrag| Kosten {
        nettowert: k.nettowert - s,
        ..k
    };
    match steuer {
        Some(s) if s < Betrag::ZERO || s > hoechstens => Err(Steuerangabe::Unmoeglich),
        Some(s) => Ok(ohne(s)),
        None => {
            let klasse = |k: Kosten| {
                let mit = |w| match art {
                    Some(a) => einordnen_art(a, k, Some(w), g),
                    None => einordnen(k, Some(w), g),
                };
                (k.nettowert > g.aufwand, mit(Wahl::Sofortabzug), mit(Wahl::Sammelposten))
            };
            if klasse(k) == klasse(ohne(hoechstens)) {
                Ok(k)
            } else {
                Err(Steuerangabe::Fehlt)
            }
        }
    }
}

/// The refusal for a tax shown that is missing or impossible; `zeile` the line of a capture,
/// `feld` the input that takes it.
pub fn steuerangabe_fehler(zeile: Option<usize>, feld: &str, e: Steuerangabe) -> decuma_commands::Error {
    let (en, de) = zeile.map_or((String::new(), String::new()), |n| {
        (format!("line {n}: "), format!("Zeile {n}: "))
    });
    match e {
        Steuerangabe::Fehlt => decuma_commands::validation(
            format!("{en}the GWG limits count the price without the tax the invoice shows (R 9b Abs. 2 EStR); give {feld} (0 if it shows none)"),
            format!("{de}Für die Grenzen der geringwertigen Wirtschaftsgüter zählt der Preis ohne die ausgewiesene Steuer. Gib an, wie viel Steuer die Rechnung ausweist (0, wenn keine)."),
        )
        .next(format!("Give {feld} as the invoice shows it."))
        .next_de("Ausgewiesene Steuer der Rechnung angeben"),
        Steuerangabe::Unmoeglich => decuma_commands::validation(
            format!("{en}{feld} must lie between 0 and the tax at the highest rate"),
            format!("{de}Die ausgewiesene Steuer muss zwischen 0 und der Steuer zum höchsten Steuersatz liegen."),
        ),
    }
}

/// The treatment of an acquisition of an abnutzbares bewegliches, selbständig nutzbares asset by
/// its Nettowert. Between the expense limit and the pool limit the choice of the year decides;
/// without it the product asks (Err) and books only the acquisition. Selbständige Nutzbarkeit and
/// private co-use are the person's answers, asked before.
pub fn einordnen(k: Kosten, wahl: Option<Wahl>, g: &Grenzen) -> Result<Behandlung, &'static str> {
    let netto = k.nettowert;
    if netto <= g.aufwand {
        return Ok(Behandlung::Aufwand);
    }
    if netto > g.sammelposten {
        return Ok(Behandlung::Anlage);
    }
    match (wahl.ok_or("wahl_des_jahres")?, netto <= g.gwg) {
        (Wahl::Sammelposten, _) => Ok(Behandlung::Sammelposten),
        (Wahl::Sofortabzug, true) => Ok(Behandlung::Gwg),
        (Wahl::Sofortabzug, false) => Ok(Behandlung::Anlage),
    }
}

/// The dissolution of the pool of one year of formation in `jahr`: one fifth of its total in the
/// year of formation and in each of the four following years, never reduced when an asset leaves
/// (§ 6 Abs. 2a Satz 2 and 3 EStG, R 6.13 Abs. 6 EStR). A fifth is rounded to the cent by
/// `rundung` (a parameter of the rule data) and the fifth year takes the rest.
pub fn aufloesung(summe: Betrag, bildungsjahr: i32, jahr: i32, rundung: Rundung) -> Betrag {
    let s = match rundung {
        Rundung::Kaufmaennisch => RoundingStrategy::MidpointAwayFromZero,
        Rundung::Abgeschnitten => RoundingStrategy::ToZero,
    };
    let fuenftel = (summe / Betrag::from(5)).round_dp_with_strategy(2, s);
    match jahr - bildungsjahr {
        0..=3 => fuenftel,
        4 => summe - fuenftel * Betrag::from(4),
        _ => Betrag::ZERO,
    }
}

/// The book value of the pool of one year of formation at the end of `jahr`.
pub fn buchwert(summe: Betrag, bildungsjahr: i32, jahr: i32, rundung: Rundung) -> Betrag {
    if jahr < bildungsjahr {
        return Betrag::ZERO;
    }
    summe
        - (bildungsjahr..=jahr)
            .map(|j| aufloesung(summe, bildungsjahr, j, rundung))
            .sum::<Betrag>()
}

// Internal: Books 6; kb anlagenverzeichnis-und-afa.md, "Konto, Abschreibungskonto und Nutzungsdauer je Art des Anlageguts"
/// A kind of asset of the rule data `abschluss` `anlagearten`: its Konto and Konto of the
/// Abschreibung in SKR04 numbers, how it is written off, the proposed useful life.
#[derive(Clone, Debug, serde::Deserialize, serde::Serialize, schemars::JsonSchema)]
pub struct Anlageart {
    pub schluessel: String,
    #[serde(rename = "name", alias = "bezeichnung")] // the rule data keeps the German key
    pub bezeichnung: String,
    pub konto: String,
    #[serde(default)]
    pub afa_konto: Option<String>,
    /// linear, gebaeude (§ 7 Abs. 4 EStG), keine (Grund und Boden, Finanzanlagen) or im_bau (none
    /// before completion).
    pub afa: String,
    /// Sofortabzug and Sammelposten apply (abnutzbare bewegliche Wirtschaftsgüter).
    pub beweglich: bool,
    #[serde(default)]
    #[serde(rename = "years", alias = "jahre")] // the rule data keeps the German key
    pub jahre: Option<u32>,
    #[serde(default)]
    #[serde(rename = "origin", alias = "herkunft")] // the rule data keeps the German key
    pub herkunft: Option<String>,
    #[serde(default)]
    pub fundstelle: Option<String>,
    #[serde(default)]
    pub voll_im_ersten_jahr_zulaessig: bool,
}

/// The kinds of the entries of `anlagearten` (the entries with a Konto).
pub fn arten(eintraege: &[serde_json::Value]) -> Vec<Anlageart> {
    eintraege
        .iter()
        .filter(|e| e.get("konto").is_some())
        .filter_map(|e| serde_json::from_value(e.clone()).ok())
        .collect()
}

/// The treatment of an acquisition of a kind: an asset that is not abnutzbar beweglich is always
/// activated; gekaufte Software is treated like one up to the GWG limit and activated above it,
/// never put into the Sammelposten (R 5.5 Abs. 1 Satz 2 and 3 EStR; § 6 Abs. 2 Satz 1, Abs. 2a
/// Satz 1 EStG).
pub fn einordnen_art(art: &Anlageart, k: Kosten, wahl: Option<Wahl>, g: &Grenzen) -> Result<Behandlung, &'static str> {
    // R 5.5 Abs. 1 Satz 3 EStR names the Anschaffungskosten; whether that limit counts net without
    // Vorsteuerabzug is open (kb "Offene Punkte", catalog ja-anlage-062): held against the
    // Anschaffungskosten as before until it is settled.
    let beweglich = art.beweglich || art.schluessel == "software" && k.anschaffungskosten <= g.gwg;
    if !beweglich {
        return Ok(Behandlung::Anlage);
    }
    einordnen(k, wahl, g)
}

/// The yearly rate of a building in percent (§ 7 Abs. 4 Satz 1 EStG) from the entries `satz.*`:
/// Nr. 1 for a building of the Betriebsvermögen not used for living whose Bauantrag was filed after
/// 31.03.1985; else by the day of completion (Nr. 2 Buchst. a to c). Err names what is missing.
pub fn gebaeude_satz(
    eintraege: &[serde_json::Value],
    wohnzwecke: bool,
    bauantrag: Option<chrono::NaiveDate>,
    fertigstellung: Option<chrono::NaiveDate>,
) -> Result<Betrag, &'static str> {
    let satz = |k: &str| -> Result<Betrag, &'static str> {
        eintraege
            .iter()
            .find(|e| e["schluessel"] == k)
            .and_then(|e| e["satz"].as_str()?.parse().ok())
            .ok_or("satz")
    };
    let d = |y, m, t| chrono::NaiveDate::from_ymd_opt(y, m, t).expect("date");
    if !wohnzwecke {
        match bauantrag {
            Some(b) if b > d(1985, 3, 31) => return satz("satz.nr_1"),
            Some(_) => {}
            None => return Err("bauantrag"),
        }
    }
    match fertigstellung.ok_or("fertigstellung")? {
        f if f > d(2022, 12, 31) => satz("satz.nr_2_a"),
        f if f > d(1924, 12, 31) => satz("satz.nr_2_b"),
        _ => satz("satz.nr_2_c"),
    }
}

#[cfg(test)]
mod arten_tests {
    use super::*;

    fn daten() -> Vec<serde_json::Value> {
        decuma_regelwerk::inhalte(&decuma_regelwerk::eingebaut())
            .into_iter()
            .find(|v| v.1 == "anlagearten")
            .unwrap()
            .3
            .as_array()
            .unwrap()
            .clone()
    }

    /// ja-anlage-050, -051 (Software around the GWG limit) and -055 (the rates of § 7 Abs. 4 EStG).
    #[test]
    fn software_limit_and_building_rates() {
        let e = daten();
        let sw = arten(&e).into_iter().find(|a| a.schluessel == "software").unwrap();
        let g = Grenzen {
            aufwand: Betrag::from(250),
            gwg: Betrag::from(800),
            sammelposten: Betrag::from(1000),
            rundung: Rundung::Kaufmaennisch,
        };
        let w = Some(Wahl::Sammelposten);
        assert_eq!(
            einordnen_art(&sw, Kosten::netto(Betrag::from(900)), w, &g),
            Ok(Behandlung::Anlage)
        );
        assert_eq!(
            einordnen_art(&sw, Kosten::netto(Betrag::from(700)), w, &g),
            Ok(Behandlung::Sammelposten)
        );
        let d = |s: &str| s.parse().ok();
        let s = |w, b, f| gebaeude_satz(&e, w, d(b), d(f)).map(|x| x.normalize().to_string());
        assert_eq!(s(true, "", "2024-05-01"), Ok("3".into()));
        assert_eq!(s(true, "", "2010-03-01"), Ok("2".into()));
        assert_eq!(s(true, "", "1910-01-01"), Ok("2.5".into()));
        assert_eq!(s(false, "1995-01-01", ""), Ok("3".into()));
        assert_eq!(s(false, "", ""), Err("bauantrag"));
    }
}
