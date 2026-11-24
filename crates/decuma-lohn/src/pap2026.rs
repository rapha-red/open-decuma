//! Programmablaufplan 2026 for the maschinelle Berechnung der Lohnsteuer (BMF-Schreiben vom
//! 12.11.2025, Anlage 1, "Stand: 12.11.2025 (endgültig)"), translated literally from the
//! official XML pseudocode `Lohnsteuer2026.xml` (BMF Lohn- und Einkommensteuerrechner,
//! https://www.bmf-steuerrechner.de/interface/pseudocodes.xhtml, retrieved 2026-11-24).
//! Field and method names are the PAP's own; rounding places are untouched. The pseudocode itself
//! is not shipped (kb lohn/lohnsteuer-berechnung.md, "Offene Punkte").
//!
//! The values the PAP assigns in MPARA and the Freibeträge of MZTABFB are rule data
//! (`regelwerk/lohn-lohnsteuer-2026-01-01.toml`); the tariff of UPTAB26, the class V/VI rule
//! MST5_6 and the tables TAB1 to TAB5 are the dated module itself. The calling program checks the
//! plausibilities the PAP leaves to it (`crate::lohnsteuer`).
//!
//! Java `BigDecimal` semantics: `setScale(n, ROUND_DOWN)` = towards zero, `ROUND_UP` = away from
//! zero; `divide(x)` is exact; `divide(x, n, mode)` rounds the quotient at n places.
#![allow(non_snake_case)]

use rust_decimal::prelude::*;
use rust_decimal::{Decimal, RoundingStrategy};

/// The input parameters of PAP section 3.1 (amounts in cent).
#[derive(Clone, Debug, Default, serde::Deserialize, serde::Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Eingabe {
    #[serde(default)]
    pub af: i32,
    #[serde(default)]
    pub AJAHR: i32,
    #[serde(default)]
    pub ALTER1: i32,
    #[serde(default)]
    pub ALV: i32,
    #[serde(default = "eins")]
    pub f: Decimal,
    #[serde(default)]
    pub JFREIB: Decimal,
    #[serde(default)]
    pub JHINZU: Decimal,
    #[serde(default)]
    pub JRE4: Decimal,
    #[serde(default)]
    pub JRE4ENT: Decimal,
    #[serde(default)]
    pub JVBEZ: Decimal,
    #[serde(default)]
    pub KRV: i32,
    #[serde(default)]
    pub KVZ: Decimal,
    #[serde(default = "lzz_jahr")]
    pub LZZ: i32,
    #[serde(default)]
    pub LZZFREIB: Decimal,
    #[serde(default)]
    pub LZZHINZU: Decimal,
    #[serde(default)]
    pub MBV: Decimal,
    #[serde(default)]
    pub PKPV: Decimal,
    #[serde(default)]
    pub PKPVAGZ: Decimal,
    #[serde(default)]
    pub PKV: i32,
    #[serde(default)]
    pub PVA: Decimal,
    #[serde(default)]
    pub PVS: i32,
    #[serde(default)]
    pub PVZ: i32,
    #[serde(default)]
    pub R: i32,
    #[serde(default)]
    pub RE4: Decimal,
    #[serde(default)]
    pub SONSTB: Decimal,
    #[serde(default)]
    pub SONSTENT: Decimal,
    #[serde(default)]
    pub STERBE: Decimal,
    #[serde(default = "lzz_jahr")]
    pub STKL: i32,
    #[serde(default)]
    pub VBEZ: Decimal,
    #[serde(default)]
    pub VBEZM: Decimal,
    #[serde(default)]
    pub VBEZS: Decimal,
    #[serde(default)]
    pub VBS: Decimal,
    #[serde(default)]
    pub VJAHR: i32,
    #[serde(default)]
    pub ZKF: Decimal,
    #[serde(default)]
    pub ZMVB: i32,
}

fn eins() -> Decimal {
    Decimal::ONE
}
fn lzz_jahr() -> i32 {
    1
}

/// The year values the PAP assigns (MPARA) and the Freibeträge of MZTABFB, from rule data.
#[derive(Clone, Debug)]
pub struct Jahreswerte {
    pub BBGRVALV: Decimal,
    pub AVSATZAN: Decimal,
    pub RVSATZAN: Decimal,
    pub BBGKVPV: Decimal,
    /// The constant added to KVZ / 2 / 100 in MPARA (half the ermäßigter Beitragssatz).
    pub KVSATZAN_GRUND: Decimal,
    pub PVSATZAN_SACHSEN: Decimal,
    pub PVSATZAN_GRUND: Decimal,
    pub PVZ_ZUSCHLAG: Decimal,
    pub PVA_ABSCHLAG: Decimal,
    pub W1STKL5: Decimal,
    pub W2STKL5: Decimal,
    pub W3STKL5: Decimal,
    pub GFB: Decimal,
    pub SOLZFREI: Decimal,
    /// Arbeitnehmer-Pauschbetrag (1.230) and the Werbungskosten-Pauschbetrag of Versorgungsbezüge (102).
    pub ANP_ARBEITNEHMER: Decimal,
    pub ANP_VERSORGUNG: Decimal,
    pub SAP: Decimal,
    pub EFA: Decimal,
    pub KFB_ZAEHLER: Decimal,
    pub KFB_ZAEHLER_STKL4: Decimal,
    pub VSPHB_HOECHST: Decimal,
}

/// The outputs of PAP section 3.2 (cent), plus the intermediate values a person needs to follow
/// the result.
#[derive(Clone, Debug, Default, serde::Serialize, schemars::JsonSchema)]
pub struct Ausgabe {
    pub LSTLZZ: Decimal,
    pub SOLZLZZ: Decimal,
    pub BK: Decimal,
    pub STS: Decimal,
    pub SOLZS: Decimal,
    pub BKS: Decimal,
    /// Rechenweg (euro): Jahresarbeitslohn, Vorsorgepauschale, zu versteuernder Jahresbetrag,
    /// Jahreslohnsteuer, Bemessungsgrundlage mit Freibeträgen für Kinder.
    pub ZRE4J: Decimal,
    pub VSP: Decimal,
    pub ZTABFB: Decimal,
    pub ZVE: Decimal,
    pub LSTJAHR: Decimal,
    pub JBMG: Decimal,
}

const TAB1: [f64; 55] = [
    0.0, 0.4, 0.384, 0.368, 0.352, 0.336, 0.32, 0.304, 0.288, 0.272, 0.256, 0.24, 0.224, 0.208, 0.192, 0.176, 0.16,
    0.152, 0.144, 0.14, 0.136, 0.132, 0.128, 0.124, 0.12, 0.116, 0.112, 0.108, 0.104, 0.1, 0.096, 0.092, 0.088, 0.084,
    0.08, 0.076, 0.072, 0.068, 0.064, 0.06, 0.056, 0.052, 0.048, 0.044, 0.04, 0.036, 0.032, 0.028, 0.024, 0.02, 0.016,
    0.012, 0.008, 0.004, 0.0,
];
const TAB2: [i64; 55] = [
    0, 3000, 2880, 2760, 2640, 2520, 2400, 2280, 2160, 2040, 1920, 1800, 1680, 1560, 1440, 1320, 1200, 1140, 1080,
    1050, 1020, 990, 960, 930, 900, 870, 840, 810, 780, 750, 720, 690, 660, 630, 600, 570, 540, 510, 480, 450, 420,
    390, 360, 330, 300, 270, 240, 210, 180, 150, 120, 90, 60, 30, 0,
];
const TAB3: [i64; 55] = [
    0, 900, 864, 828, 792, 756, 720, 684, 648, 612, 576, 540, 504, 468, 432, 396, 360, 342, 324, 315, 306, 297, 288,
    279, 270, 261, 252, 243, 234, 225, 216, 207, 198, 189, 180, 171, 162, 153, 144, 135, 126, 117, 108, 99, 90, 81, 72,
    63, 54, 45, 36, 27, 18, 9, 0,
];
// TAB4 equals TAB1 in the pseudocode.
const TAB5: [i64; 55] = [
    0, 1900, 1824, 1748, 1672, 1596, 1520, 1444, 1368, 1292, 1216, 1140, 1064, 988, 912, 836, 760, 722, 684, 665, 646,
    627, 608, 589, 570, 551, 532, 513, 494, 475, 456, 437, 418, 399, 380, 361, 342, 323, 304, 285, 266, 247, 228, 209,
    190, 171, 152, 133, 114, 95, 76, 57, 38, 19, 0,
];

fn tab1(j: i32) -> Decimal {
    Decimal::from_f64(TAB1[j as usize]).unwrap()
}
fn tab2(j: i32) -> Decimal {
    Decimal::from(TAB2[j as usize])
}
fn tab3(j: i32) -> Decimal {
    Decimal::from(TAB3[j as usize])
}
fn tab5(j: i32) -> Decimal {
    Decimal::from(TAB5[j as usize])
}

fn d(x: f64) -> Decimal {
    Decimal::from_f64(x).unwrap()
}
fn n(x: i64) -> Decimal {
    Decimal::from(x)
}
fn down(x: Decimal, s: u32) -> Decimal {
    x.round_dp_with_strategy(s, RoundingStrategy::ToZero)
}
fn up(x: Decimal, s: u32) -> Decimal {
    x.round_dp_with_strategy(s, RoundingStrategy::AwayFromZero)
}
/// `a.divide(b, s, ROUND_DOWN)`. ponytail: rust_decimal keeps 28 significant digits of the
/// quotient before cutting; with cent amounts below 10^12 no quotient of this PAP reaches a
/// recurring 9 at that depth, so the cut equals Java's exact one.
fn div_down(a: Decimal, b: Decimal, s: u32) -> Decimal {
    down(a / b, s)
}

#[derive(Default)]
struct Pap {
    // inputs
    af: i32,
    AJAHR: i32,
    ALTER1: i32,
    ALV: i32,
    f: Decimal,
    JFREIB: Decimal,
    JHINZU: Decimal,
    JRE4: Decimal,
    JRE4ENT: Decimal,
    JVBEZ: Decimal,
    KRV: i32,
    KVZ: Decimal,
    LZZ: i32,
    LZZFREIB: Decimal,
    LZZHINZU: Decimal,
    MBV: Decimal,
    PKPV: Decimal,
    PKPVAGZ: Decimal,
    PKV: i32,
    PVA: Decimal,
    PVS: i32,
    PVZ: i32,
    R: i32,
    RE4: Decimal,
    SONSTB: Decimal,
    SONSTENT: Decimal,
    STERBE: Decimal,
    STKL: i32,
    VBEZ: Decimal,
    VBEZM: Decimal,
    VBEZS: Decimal,
    VBS: Decimal,
    VJAHR: i32,
    ZKF: Decimal,
    ZMVB: i32,
    // outputs
    BK: Decimal,
    BKS: Decimal,
    LSTLZZ: Decimal,
    SOLZLZZ: Decimal,
    SOLZS: Decimal,
    STS: Decimal,
    VFRB: Decimal,
    VFRBS1: Decimal,
    VFRBS2: Decimal,
    WVFRB: Decimal,
    WVFRBO: Decimal,
    WVFRBM: Decimal,
    // internal
    ALTE: Decimal,
    ANP: Decimal,
    ANTEIL1: Decimal,
    AVSATZAN: Decimal,
    BBGKVPV: Decimal,
    BBGRVALV: Decimal,
    BMG: Decimal,
    DIFF: Decimal,
    EFA: Decimal,
    FVB: Decimal,
    FVBSO: Decimal,
    FVBZ: Decimal,
    FVBZSO: Decimal,
    GFB: Decimal,
    HBALTE: Decimal,
    HFVB: Decimal,
    HFVBZ: Decimal,
    HFVBZSO: Decimal,
    HOCH: Decimal,
    J: i32,
    JBMG: Decimal,
    JLFREIB: Decimal,
    JLHINZU: Decimal,
    JW: Decimal,
    K: i32,
    KFB: Decimal,
    KVSATZAN: Decimal,
    KZTAB: i32,
    LSTJAHR: Decimal,
    LSTOSO: Decimal,
    LSTSO: Decimal,
    MIST: Decimal,
    PKPVAGZJ: Decimal,
    PVSATZAN: Decimal,
    RVSATZAN: Decimal,
    RW: Decimal,
    SAP: Decimal,
    SOLZFREI: Decimal,
    SOLZJ: Decimal,
    SOLZMIN: Decimal,
    SOLZSBMG: Decimal,
    SOLZSZVE: Decimal,
    ST: Decimal,
    ST1: Decimal,
    ST2: Decimal,
    VBEZB: Decimal,
    VBEZBSO: Decimal,
    VERGL: Decimal,
    VSPHB: Decimal,
    VSP: Decimal,
    VSPN: Decimal,
    VSPALV: Decimal,
    VSPKVPV: Decimal,
    VSPR: Decimal,
    W1STKL5: Decimal,
    W2STKL5: Decimal,
    W3STKL5: Decimal,
    X: Decimal,
    Y: Decimal,
    ZRE4: Decimal,
    ZRE4J: Decimal,
    ZRE4VP: Decimal,
    ZRE4VPR: Decimal,
    ZTABFB: Decimal,
    ZVBEZ: Decimal,
    ZVBEZJ: Decimal,
    ZVE: Decimal,
    ZX: Decimal,
    ZZX: Decimal,
    // rule data
    w: Option<Jahreswerte>,
    /// The Rechenweg of the laufender Arbeitslohn, kept before MSONST overwrites the fields.
    rechenweg: (Decimal, Decimal, Decimal, Decimal, Decimal, Decimal),
}

/// Runs the PAP 2026 (MAIN) for one set of inputs.
pub fn berechnen(e: &Eingabe, w: &Jahreswerte) -> Ausgabe {
    let mut p = Pap {
        af: e.af,
        AJAHR: e.AJAHR,
        ALTER1: e.ALTER1,
        ALV: e.ALV,
        f: e.f,
        JFREIB: e.JFREIB,
        JHINZU: e.JHINZU,
        JRE4: e.JRE4,
        JRE4ENT: e.JRE4ENT,
        JVBEZ: e.JVBEZ,
        KRV: e.KRV,
        KVZ: e.KVZ,
        LZZ: e.LZZ,
        LZZFREIB: e.LZZFREIB,
        LZZHINZU: e.LZZHINZU,
        MBV: e.MBV,
        PKPV: e.PKPV,
        PKPVAGZ: e.PKPVAGZ,
        PKV: e.PKV,
        PVA: e.PVA,
        PVS: e.PVS,
        PVZ: e.PVZ,
        R: e.R,
        RE4: e.RE4,
        SONSTB: e.SONSTB,
        SONSTENT: e.SONSTENT,
        STERBE: e.STERBE,
        STKL: e.STKL,
        VBEZ: e.VBEZ,
        VBEZM: e.VBEZM,
        VBEZS: e.VBEZS,
        VBS: e.VBS,
        VJAHR: e.VJAHR,
        ZKF: e.ZKF,
        ZMVB: e.ZMVB,
        w: Some(w.clone()),
        ..Default::default()
    };
    p.main();
    Ausgabe {
        LSTLZZ: p.LSTLZZ,
        SOLZLZZ: p.SOLZLZZ,
        BK: p.BK,
        STS: p.STS,
        SOLZS: p.SOLZS,
        BKS: p.BKS,
        ZRE4J: p.rechenweg.0,
        VSP: p.rechenweg.1,
        ZTABFB: p.rechenweg.2,
        ZVE: p.rechenweg.3,
        LSTJAHR: p.rechenweg.4,
        JBMG: p.rechenweg.5,
    }
}

impl Pap {
    fn w(&self) -> &Jahreswerte {
        self.w.as_ref().unwrap()
    }

    fn main(&mut self) {
        self.MPARA();
        self.MRE4JL();
        self.VBEZBSO = Decimal::ZERO;
        self.MRE4();
        self.MRE4ABZ();
        self.MBERECH();
        self.rechenweg = (self.ZRE4J, self.VSP, self.ZTABFB, self.ZVE, self.LSTJAHR, self.JBMG);
        self.MSONST();
    }

    fn MPARA(&mut self) {
        let w = self.w().clone();
        self.BBGRVALV = w.BBGRVALV;
        self.AVSATZAN = w.AVSATZAN;
        self.RVSATZAN = w.RVSATZAN;
        self.BBGKVPV = w.BBGKVPV;
        self.KVSATZAN = (self.KVZ / n(2) / n(100)) + w.KVSATZAN_GRUND;
        self.PVSATZAN = if self.PVS == 1 {
            w.PVSATZAN_SACHSEN
        } else {
            w.PVSATZAN_GRUND
        };
        if self.PVZ == 1 {
            self.PVSATZAN += w.PVZ_ZUSCHLAG;
        } else {
            self.PVSATZAN -= self.PVA * w.PVA_ABSCHLAG;
        }
        self.W1STKL5 = w.W1STKL5;
        self.W2STKL5 = w.W2STKL5;
        self.W3STKL5 = w.W3STKL5;
        self.GFB = w.GFB;
        self.SOLZFREI = w.SOLZFREI;
    }

    fn MRE4JL(&mut self) {
        let (mal, durch) = match self.LZZ {
            1 => (n(1), n(100)),
            2 => (n(12), n(100)),
            3 => (n(360), n(700)),
            _ => (n(360), n(100)),
        };
        self.ZRE4J = div_down(self.RE4 * mal, durch, 2);
        self.ZVBEZJ = div_down(self.VBEZ * mal, durch, 2);
        self.JLFREIB = div_down(self.LZZFREIB * mal, durch, 2);
        self.JLHINZU = div_down(self.LZZHINZU * mal, durch, 2);
        if self.af == 0 {
            self.f = Decimal::ONE;
        }
    }

    fn MRE4(&mut self) {
        if self.ZVBEZJ.is_zero() {
            self.FVBZ = Decimal::ZERO;
            self.FVB = Decimal::ZERO;
            self.FVBZSO = Decimal::ZERO;
            self.FVBSO = Decimal::ZERO;
        } else {
            self.J = if self.VJAHR < 2006 {
                1
            } else if self.VJAHR < 2058 {
                self.VJAHR - 2004
            } else {
                54
            };
            let j = self.J;
            if self.LZZ == 1 {
                self.VBEZB = self.VBEZM * n(self.ZMVB as i64) + self.VBEZS;
                self.HFVB = up(tab2(j) / n(12) * n(self.ZMVB as i64), 0);
                self.FVBZ = up(tab3(j) / n(12) * n(self.ZMVB as i64), 0);
            } else {
                self.VBEZB = down(self.VBEZM * n(12) + self.VBEZS, 2);
                self.HFVB = tab2(j);
                self.FVBZ = tab3(j);
            }
            self.FVB = up(self.VBEZB * tab1(j) / n(100), 2);
            if self.FVB > self.HFVB {
                self.FVB = self.HFVB;
            }
            if self.FVB > self.ZVBEZJ {
                self.FVB = self.ZVBEZJ;
            }
            self.FVBSO = up(self.FVB + self.VBEZBSO * tab1(j) / n(100), 2);
            if self.FVBSO > tab2(j) {
                self.FVBSO = tab2(j);
            }
            self.HFVBZSO = down((self.VBEZB + self.VBEZBSO) / n(100) - self.FVBSO, 2);
            self.FVBZSO = up(self.FVBZ + self.VBEZBSO / n(100), 0);
            if self.FVBZSO > self.HFVBZSO {
                self.FVBZSO = up(self.HFVBZSO, 0);
            }
            if self.FVBZSO > tab3(j) {
                self.FVBZSO = tab3(j);
            }
            self.HFVBZ = down(self.VBEZB / n(100) - self.FVB, 2);
            if self.FVBZ > self.HFVBZ {
                self.FVBZ = up(self.HFVBZ, 0);
            }
        }
        self.MRE4ALTE();
    }

    fn MRE4ALTE(&mut self) {
        if self.ALTER1 == 0 {
            self.ALTE = Decimal::ZERO;
        } else {
            self.K = if self.AJAHR < 2006 {
                1
            } else if self.AJAHR < 2058 {
                self.AJAHR - 2004
            } else {
                54
            };
            self.BMG = self.ZRE4J - self.ZVBEZJ;
            // TAB4 equals TAB1.
            self.ALTE = up(self.BMG * tab1(self.K), 0);
            self.HBALTE = tab5(self.K);
            if self.ALTE > self.HBALTE {
                self.ALTE = self.HBALTE;
            }
        }
    }

    fn MRE4ABZ(&mut self) {
        self.ZRE4 = down(self.ZRE4J - self.FVB - self.ALTE - self.JLFREIB + self.JLHINZU, 2);
        if self.ZRE4 < Decimal::ZERO {
            self.ZRE4 = Decimal::ZERO;
        }
        self.ZRE4VP = self.ZRE4J;
        self.ZVBEZ = down(self.ZVBEZJ - self.FVB, 2);
        if self.ZVBEZ < Decimal::ZERO {
            self.ZVBEZ = Decimal::ZERO;
        }
    }

    fn MBERECH(&mut self) {
        self.MZTABFB();
        self.VFRB = down((self.ANP + self.FVB + self.FVBZ) * n(100), 0);
        self.MLSTJAHR();
        self.WVFRB = down((self.ZVE - self.GFB) * n(100), 0);
        if self.WVFRB < Decimal::ZERO {
            self.WVFRB = Decimal::ZERO;
        }
        self.LSTJAHR = down(self.ST * self.f, 0);
        self.UPLSTLZZ();
        if self.ZKF > Decimal::ZERO {
            self.ZTABFB += self.KFB;
            self.MRE4ABZ();
            self.MLSTJAHR();
            self.JBMG = down(self.ST * self.f, 0);
        } else {
            self.JBMG = self.LSTJAHR;
        }
        self.MSOLZ();
    }

    fn MZTABFB(&mut self) {
        let w = self.w().clone();
        self.ANP = Decimal::ZERO;
        if self.ZVBEZ >= Decimal::ZERO && self.ZVBEZ < self.FVBZ {
            self.FVBZ = self.ZVBEZ.trunc();
        }
        if self.STKL < 6 {
            if self.ZVBEZ > Decimal::ZERO {
                if self.ZVBEZ - self.FVBZ < w.ANP_VERSORGUNG {
                    self.ANP = up(self.ZVBEZ - self.FVBZ, 0);
                } else {
                    self.ANP = w.ANP_VERSORGUNG;
                }
            }
        } else {
            self.FVBZ = Decimal::ZERO;
            self.FVBZSO = Decimal::ZERO;
        }
        if self.STKL < 6 && self.ZRE4 > self.ZVBEZ {
            if self.ZRE4 - self.ZVBEZ < w.ANP_ARBEITNEHMER {
                self.ANP = up(self.ANP + self.ZRE4 - self.ZVBEZ, 0);
            } else {
                self.ANP += w.ANP_ARBEITNEHMER;
            }
        }
        self.KZTAB = 1;
        match self.STKL {
            1 => {
                self.SAP = w.SAP;
                self.KFB = down(self.ZKF * w.KFB_ZAEHLER, 0);
            }
            2 => {
                self.EFA = w.EFA;
                self.SAP = w.SAP;
                self.KFB = down(self.ZKF * w.KFB_ZAEHLER, 0);
            }
            3 => {
                self.KZTAB = 2;
                self.SAP = w.SAP;
                self.KFB = down(self.ZKF * w.KFB_ZAEHLER, 0);
            }
            4 => {
                self.SAP = w.SAP;
                self.KFB = down(self.ZKF * w.KFB_ZAEHLER_STKL4, 0);
            }
            5 => {
                self.SAP = w.SAP;
                self.KFB = Decimal::ZERO;
            }
            _ => self.KFB = Decimal::ZERO,
        }
        self.ZTABFB = down(self.EFA + self.ANP + self.SAP + self.FVBZ, 2);
    }

    fn MLSTJAHR(&mut self) {
        self.UPEVP();
        self.ZVE = self.ZRE4 - self.ZTABFB - self.VSP;
        self.UPMLST();
    }

    fn UPLSTLZZ(&mut self) {
        self.JW = self.LSTJAHR * n(100);
        self.UPANTEIL();
        self.LSTLZZ = self.ANTEIL1;
    }

    fn UPMLST(&mut self) {
        if self.ZVE < Decimal::ONE {
            self.ZVE = Decimal::ZERO;
            self.X = Decimal::ZERO;
        } else {
            self.X = down(self.ZVE / n(self.KZTAB as i64), 0);
        }
        if self.STKL < 5 {
            self.UPTAB26();
        } else {
            self.MST5_6();
        }
    }

    fn UPEVP(&mut self) {
        if self.KRV == 1 {
            self.VSPR = Decimal::ZERO;
        } else {
            self.ZRE4VPR = if self.ZRE4VP > self.BBGRVALV {
                self.BBGRVALV
            } else {
                self.ZRE4VP
            };
            self.VSPR = down(self.ZRE4VPR * self.RVSATZAN, 2);
        }
        self.MVSPKVPV();
        if self.ALV != 1 && self.STKL != 6 {
            self.MVSPHB();
        }
    }

    fn MVSPKVPV(&mut self) {
        self.ZRE4VPR = if self.ZRE4VP > self.BBGKVPV {
            self.BBGKVPV
        } else {
            self.ZRE4VP
        };
        if self.PKV > 0 {
            if self.STKL == 6 {
                self.VSPKVPV = Decimal::ZERO;
            } else {
                self.PKPVAGZJ = down(self.PKPVAGZ * n(12) / n(100), 2);
                self.VSPKVPV = down(self.PKPV * n(12) / n(100), 2);
                self.VSPKVPV -= self.PKPVAGZJ;
                if self.VSPKVPV < Decimal::ZERO {
                    self.VSPKVPV = Decimal::ZERO;
                }
            }
        } else {
            self.VSPKVPV = down(self.ZRE4VPR * (self.KVSATZAN + self.PVSATZAN), 2);
        }
        self.VSP = up(self.VSPKVPV + self.VSPR, 0);
    }

    fn MVSPHB(&mut self) {
        self.ZRE4VPR = if self.ZRE4VP > self.BBGRVALV {
            self.BBGRVALV
        } else {
            self.ZRE4VP
        };
        self.VSPALV = down(self.AVSATZAN * self.ZRE4VPR, 2);
        self.VSPHB = down(self.VSPALV + self.VSPKVPV, 2);
        let hoechst = self.w().VSPHB_HOECHST;
        if self.VSPHB > hoechst {
            self.VSPHB = hoechst;
        }
        self.VSPN = up(self.VSPR + self.VSPHB, 0);
        if self.VSPN > self.VSP {
            self.VSP = self.VSPN;
        }
    }

    fn MST5_6(&mut self) {
        self.ZZX = self.X;
        if self.ZZX > self.W2STKL5 {
            self.ZX = self.W2STKL5;
            self.UP5_6();
            if self.ZZX > self.W3STKL5 {
                self.ST = down(self.ST + (self.W3STKL5 - self.W2STKL5) * d(0.42), 0);
                self.ST = down(self.ST + (self.ZZX - self.W3STKL5) * d(0.45), 0);
            } else {
                self.ST = down(self.ST + (self.ZZX - self.W2STKL5) * d(0.42), 0);
            }
        } else {
            self.ZX = self.ZZX;
            self.UP5_6();
            if self.ZZX > self.W1STKL5 {
                self.VERGL = self.ST;
                self.ZX = self.W1STKL5;
                self.UP5_6();
                self.HOCH = down(self.ST + (self.ZZX - self.W1STKL5) * d(0.42), 0);
                self.ST = if self.HOCH < self.VERGL { self.HOCH } else { self.VERGL };
            }
        }
    }

    fn UP5_6(&mut self) {
        self.X = down(self.ZX * d(1.25), 0);
        self.UPTAB26();
        self.ST1 = self.ST;
        self.X = down(self.ZX * d(0.75), 0);
        self.UPTAB26();
        self.ST2 = self.ST;
        self.DIFF = (self.ST1 - self.ST2) * n(2);
        self.MIST = down(self.ZX * d(0.14), 0);
        self.ST = if self.MIST > self.DIFF { self.MIST } else { self.DIFF };
    }

    fn MSOLZ(&mut self) {
        self.SOLZFREI *= n(self.KZTAB as i64);
        if self.JBMG > self.SOLZFREI {
            self.SOLZJ = down(self.JBMG * d(5.5) / n(100), 2);
            self.SOLZMIN = down((self.JBMG - self.SOLZFREI) * d(11.9) / n(100), 2);
            if self.SOLZMIN < self.SOLZJ {
                self.SOLZJ = self.SOLZMIN;
            }
            self.JW = down(self.SOLZJ * n(100), 0);
            self.UPANTEIL();
            self.SOLZLZZ = self.ANTEIL1;
        } else {
            self.SOLZLZZ = Decimal::ZERO;
        }
        if self.R > 0 {
            self.JW = self.JBMG * n(100);
            self.UPANTEIL();
            self.BK = self.ANTEIL1;
        } else {
            self.BK = Decimal::ZERO;
        }
    }

    fn UPANTEIL(&mut self) {
        self.ANTEIL1 = match self.LZZ {
            1 => self.JW,
            2 => div_down(self.JW, n(12), 0),
            3 => div_down(self.JW * n(7), n(360), 0),
            _ => div_down(self.JW, n(360), 0),
        };
    }

    fn MSONST(&mut self) {
        self.LZZ = 1;
        if self.ZMVB == 0 {
            self.ZMVB = 12;
        }
        if self.SONSTB.is_zero() && self.MBV.is_zero() {
            self.LSTSO = Decimal::ZERO;
            self.STS = Decimal::ZERO;
            self.SOLZS = Decimal::ZERO;
            self.BKS = Decimal::ZERO;
        } else {
            self.MOSONST();
            self.ZRE4J = down((self.JRE4 + self.SONSTB) / n(100), 2);
            self.ZVBEZJ = down((self.JVBEZ + self.VBS) / n(100), 2);
            self.VBEZBSO = self.STERBE;
            self.MRE4SONST();
            self.MLSTJAHR();
            self.WVFRBM = down((self.ZVE - self.GFB) * n(100), 2);
            if self.WVFRBM < Decimal::ZERO {
                self.WVFRBM = Decimal::ZERO;
            }
            self.LSTSO = self.ST * n(100);
            self.STS = div_down((self.LSTSO - self.LSTOSO) * self.f, n(100), 0) * n(100);
            self.STSMIN();
        }
    }

    fn STSMIN(&mut self) {
        if self.STS < Decimal::ZERO {
            if !self.MBV.is_zero() {
                self.LSTLZZ += self.STS;
                if self.LSTLZZ < Decimal::ZERO {
                    self.LSTLZZ = Decimal::ZERO;
                }
                self.SOLZLZZ = down(self.SOLZLZZ + self.STS * (d(5.5) / n(100)), 0);
                if self.SOLZLZZ < Decimal::ZERO {
                    self.SOLZLZZ = Decimal::ZERO;
                }
                self.BK += self.STS;
                if self.BK < Decimal::ZERO {
                    self.BK = Decimal::ZERO;
                }
            }
            self.STS = Decimal::ZERO;
            self.SOLZS = Decimal::ZERO;
        } else {
            self.MSOLZSTS();
        }
        self.BKS = if self.R > 0 { self.STS } else { Decimal::ZERO };
    }

    fn MSOLZSTS(&mut self) {
        self.SOLZSZVE = if self.ZKF > Decimal::ZERO {
            self.ZVE - self.KFB
        } else {
            self.ZVE
        };
        if self.SOLZSZVE < Decimal::ONE {
            self.SOLZSZVE = Decimal::ZERO;
            self.X = Decimal::ZERO;
        } else {
            self.X = div_down(self.SOLZSZVE, n(self.KZTAB as i64), 0);
        }
        if self.STKL < 5 {
            self.UPTAB26();
        } else {
            self.MST5_6();
        }
        self.SOLZSBMG = down(self.ST * self.f, 0);
        self.SOLZS = if self.SOLZSBMG > self.SOLZFREI {
            div_down(self.STS * d(5.5), n(100), 0)
        } else {
            Decimal::ZERO
        };
    }

    fn MOSONST(&mut self) {
        self.ZRE4J = down(self.JRE4 / n(100), 2);
        self.ZVBEZJ = down(self.JVBEZ / n(100), 2);
        self.JLFREIB = div_down(self.JFREIB, n(100), 2);
        self.JLHINZU = div_down(self.JHINZU, n(100), 2);
        self.MRE4();
        self.MRE4ABZ();
        self.ZRE4VP -= self.JRE4ENT / n(100);
        self.MZTABFB();
        self.VFRBS1 = down((self.ANP + self.FVB + self.FVBZ) * n(100), 2);
        self.MLSTJAHR();
        self.WVFRBO = down((self.ZVE - self.GFB) * n(100), 2);
        if self.WVFRBO < Decimal::ZERO {
            self.WVFRBO = Decimal::ZERO;
        }
        self.LSTOSO = self.ST * n(100);
    }

    fn MRE4SONST(&mut self) {
        self.MRE4();
        self.FVB = self.FVBSO;
        self.MRE4ABZ();
        self.ZRE4VP = self.ZRE4VP + self.MBV / n(100) - self.JRE4ENT / n(100) - self.SONSTENT / n(100);
        self.FVBZ = self.FVBZSO;
        self.MZTABFB();
        self.VFRBS2 = (self.ANP + self.FVB + self.FVBZ) * n(100) - self.VFRBS1;
    }

    fn UPTAB26(&mut self) {
        let gfb = self.GFB;
        if self.X < gfb + Decimal::ONE {
            self.ST = Decimal::ZERO;
        } else if self.X < n(17800) {
            self.Y = div_down(self.X - gfb, n(10000), 6);
            self.RW = self.Y * d(914.51);
            self.RW += n(1400);
            self.ST = down(self.RW * self.Y, 0);
        } else if self.X < n(69879) {
            self.Y = div_down(self.X - n(17799), n(10000), 6);
            self.RW = self.Y * d(173.1);
            self.RW += n(2397);
            self.RW *= self.Y;
            self.ST = down(self.RW + d(1034.87), 0);
        } else if self.X < n(277826) {
            self.ST = down(self.X * d(0.42) - d(11135.63), 0);
        } else {
            self.ST = down(self.X * d(0.45) - d(19470.38), 0);
        }
        self.ST *= n(self.KZTAB as i64);
    }
}

/// Prozentsatz (percent) and Höchstbetrag (euro) of the Altersentlastungsbetrag for AJAHR (TAB4, TAB5).
pub fn altersentlastung_satz(ajahr: i32) -> (Decimal, Decimal) {
    let k = if ajahr < 2006 {
        1
    } else if ajahr < 2058 {
        ajahr - 2004
    } else {
        54
    };
    (tab1(k) * n(100), tab5(k))
}
