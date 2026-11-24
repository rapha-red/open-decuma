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

/// The treatment of an acquisition of net cost `netto` (without deductible Vorsteuer) of an
/// abnutzbares bewegliches, selbständig nutzbares asset. Between the expense limit and the pool
/// limit the choice of the year decides; without it the product asks (Err) and books only the
/// acquisition. Selbständige Nutzbarkeit and private co-use are the person's answers, asked before.
pub fn einordnen(netto: Betrag, wahl: Option<Wahl>, g: &Grenzen) -> Result<Behandlung, &'static str> {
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
