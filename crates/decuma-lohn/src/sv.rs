//! Beiträge zur Sozialversicherung and Umlagen of one month (kb lohn/sozialversicherung-beitraege.md,
//! lohn/teilmonat-eintritt-und-austritt.md, lohn/sonstige-bezuege-und-einmalzahlungen.md,
//! lohn/freiwillig-und-privat-krankenversicherte.md): per branch cap the base at the
//! (anteilige) Beitragsbemessungsgrenze, apply the half rate, round (§ 1 BVV: up from 5 in the third
//! place), parts borne by one side alone computed on their own (§ 2 Abs. 1 BVV).

use chrono::{Datelike, NaiveDate};
use decuma_commands::Error;
use rust_decimal::{Decimal, RoundingStrategy};
use serde::{Deserialize, Serialize};

use crate::werte::{OpenPart, Werte, teil};

pub fn runden(x: Decimal) -> Decimal {
    x.round_dp_with_strategy(2, RoundingStrategy::MidpointAwayFromZero)
}

fn pz(x: Decimal) -> Decimal {
    x / Decimal::ONE_HUNDRED
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Krankenversicherung {
    /// Gesetzlich pflichtversichert.
    Pflicht,
    /// Freiwillig gesetzlich, the employer pays the whole contribution.
    FreiwilligFirmenzahler,
    /// Freiwillig gesetzlich, the person pays and gets the Zuschuss.
    FreiwilligSelbstzahler,
    Privat,
    /// No contributions at all (e.g. a Geschäftsführer without SV duty).
    Keine,
}

#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[schemars(rename = "SvMerkmale")]
pub struct Merkmale {
    pub krankenversicherung: Krankenversicherung,
    pub rentenversicherung: bool,
    pub arbeitslosenversicherung: bool,
    /// Kassenindividueller Zusatzbeitragssatz in percent.
    #[serde(default)]
    pub zusatzbeitragssatz: Decimal,
    #[serde(default)]
    pub kinderlos_ueber_23: bool,
    #[serde(default)]
    pub kinder_unter_25: u32,
    /// Beschäftigungsort in Sachsen.
    #[serde(default)]
    pub sachsen: bool,
    /// Monthly premiums of a private insurance (Zuschuss: half, at most the Höchstbetrag).
    #[serde(default)]
    pub beitrag_private_kv: Decimal,
    #[serde(default)]
    pub beitrag_private_pv: Decimal,
    /// The person is a Geschäftsführer (set by the run from the Art).
    #[serde(default)]
    pub geschaeftsfuehrer: bool,
    /// Beschäftigter im Sinne des § 7 Abs. 1 SGB IV; asked for a Geschäftsführer.
    #[serde(default)]
    pub beschaeftigter: Option<bool>,
    /// Member of a berufsständische Versorgungseinrichtung instead of the gesetzliche
    /// Rentenversicherung (the Vorsorgepauschale counts it like the Rentenversicherung, KRV = 0).
    #[serde(default)]
    pub berufsstaendisch: bool,
    /// Monthly contribution to the berufsständische Versorgungseinrichtung (for the tax-free part).
    #[serde(default)]
    pub beitrag_versorgungseinrichtung: Decimal,
    /// Firmenzahler: the employer pays the whole contribution to the Versorgungseinrichtung and
    /// withholds the person's share; false: the person pays it (Selbstzahler).
    #[serde(default)]
    pub versorgungswerk_firmenzahler: bool,
    /// The name of the Versorgungseinrichtung (recipient of the Firmenzahler payment).
    #[serde(default)]
    pub versorgungswerk: Option<String>,
}

impl Merkmale {
    /// A Geschäftsführer who is no Beschäftigter: no contributions, whatever his insurance.
    pub fn ohne_sv(&self) -> bool {
        self.geschaeftsfuehrer && self.beschaeftigter == Some(false)
    }
    pub fn gesetzlich(&self) -> bool {
        matches!(
            self.krankenversicherung,
            Krankenversicherung::Pflicht
                | Krankenversicherung::FreiwilligFirmenzahler
                | Krankenversicherung::FreiwilligSelbstzahler
        )
    }
    /// Beitragsabschläge of the Pflegeversicherung (second to fifth child under 25).
    pub fn pv_abschlaege(&self) -> u32 {
        self.kinder_unter_25.saturating_sub(1).min(4)
    }
}

/// What the Krankenkasse charges the employer (its own master data).
#[derive(Clone, Debug, Default, Deserialize, Serialize, schemars::JsonSchema)]
pub struct Umlagen {
    pub u1_pflichtig: bool,
    pub satz_u1: Decimal,
    pub satz_u2: Decimal,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, schemars::JsonSchema)]
pub enum Zweig {
    Krankenversicherung,
    Zusatzbeitrag,
    Rentenversicherung,
    Arbeitslosenversicherung,
    Pflegeversicherung,
    ZuschlagKinderlose,
    UmlageU1,
    UmlageU2,
    Insolvenzgeldumlage,
}

impl Zweig {
    pub fn name(self) -> &'static str {
        match self {
            Zweig::Krankenversicherung => "Krankenversicherung",
            Zweig::Zusatzbeitrag => "Zusatzbeitrag",
            Zweig::Rentenversicherung => "Rentenversicherung",
            Zweig::Arbeitslosenversicherung => "Arbeitslosenversicherung",
            Zweig::Pflegeversicherung => "Pflegeversicherung",
            Zweig::ZuschlagKinderlose => "Zuschlag für Kinderlose",
            Zweig::UmlageU1 => "Umlage U1",
            Zweig::UmlageU2 => "Umlage U2",
            Zweig::Insolvenzgeldumlage => "Insolvenzgeldumlage",
        }
    }
    pub fn ist_umlage(self) -> bool {
        matches!(self, Zweig::UmlageU1 | Zweig::UmlageU2 | Zweig::Insolvenzgeldumlage)
    }
    /// The field of the Beitragsnachweis (kb lohn/sozialversicherung-beitraege.md, "Beitragsgruppenschlüssel").
    pub fn beitragsnachweis(self) -> &'static str {
        match self {
            Zweig::Krankenversicherung => "Krankenversicherung, allgemeiner Beitrag (1000)",
            Zweig::Zusatzbeitrag => "Zusatzbeitrag zur Krankenversicherung",
            Zweig::Rentenversicherung => "Rentenversicherung, voller Beitrag (0100)",
            Zweig::Arbeitslosenversicherung => "Arbeitslosenversicherung, voller Beitrag (0010)",
            Zweig::Pflegeversicherung | Zweig::ZuschlagKinderlose => "Pflegeversicherung (0001)",
            Zweig::UmlageU1 => "Umlage U1",
            Zweig::UmlageU2 => "Umlage U2",
            Zweig::Insolvenzgeldumlage => "Insolvenzgeldumlage (0050)",
        }
    }
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
#[schemars(rename = "SvZeile")]
pub struct Line {
    pub zweig: Zweig,
    pub satz: Decimal,
    pub bemessungsgrundlage: Decimal,
    pub gekappt: bool,
    #[serde(rename = "employee")]
    pub arbeitnehmer: Decimal,
    pub arbeitgeber: Decimal,
}

#[derive(Clone, Debug, Default, Serialize, schemars::JsonSchema)]
pub struct Zuschuss {
    pub krankenversicherung: Decimal,
    pub zusatzbeitrag: Decimal,
    pub pflegeversicherung: Decimal,
    #[serde(rename = "total")]
    pub gesamt: Decimal,
    /// The member's own contribution (voluntarily insured).
    pub mitglied: Option<Mitglied>,
    /// The Höchstbeträge for a privately insured person.
    pub hoechst_kv: Decimal,
    pub hoechst_pv: Decimal,
}

#[derive(Clone, Debug, Default, Serialize, schemars::JsonSchema)]
pub struct Mitglied {
    pub krankenversicherung: Decimal,
    pub zusatzbeitrag: Decimal,
    pub pflegeversicherung_mit_zuschlag: Decimal,
    #[serde(rename = "total")]
    pub gesamt: Decimal,
}

#[derive(Clone, Debug, Default, Serialize, schemars::JsonSchema)]
pub struct Beitraege {
    #[serde(rename = "rows")]
    pub zeilen: Vec<Line>,
    /// Berufsständische Versorgung: the employer's Zuschuss (§ 172a SGB VI: the share he would bear
    /// under pension insurance) and its tax-free part (§ 3 Nr. 62 Satz 3 EStG: at most half the
    /// contribution).
    pub zuschuss_versorgung: Option<(Decimal, Decimal)>,
    pub zuschuss: Option<Zuschuss>,
    pub beitragsgruppe: String,
    /// Branches a value not final yet would change: no line, the refusal names the value.
    #[serde(rename = "open_parts", skip_serializing_if = "Vec::is_empty")]
    pub offen: Vec<OpenPart>,
}

impl Beitraege {
    pub fn summe_arbeitnehmer(&self) -> Decimal {
        self.zeilen.iter().map(|z| z.arbeitnehmer).sum()
    }
    pub fn summe_arbeitgeber_beitraege(&self) -> Decimal {
        self.zeilen
            .iter()
            .filter(|z| !z.zweig.ist_umlage())
            .map(|z| z.arbeitgeber)
            .sum()
    }
    pub fn summe_umlagen(&self) -> Decimal {
        self.zeilen
            .iter()
            .filter(|z| z.zweig.ist_umlage())
            .map(|z| z.arbeitgeber)
            .sum()
    }
    pub fn an_die_einzugsstelle(&self) -> Decimal {
        self.summe_arbeitnehmer() + self.summe_arbeitgeber_beitraege() + self.summe_umlagen()
    }
}

/// Sozialversicherungstage of an employment in one month (§ 1 Abs. 1 BVV): a full calendar month
/// counts 30, a partial month its calendar days.
pub fn sv_tage(von: NaiveDate, bis: NaiveDate) -> u32 {
    let erster = von.with_day(1).unwrap();
    let letzter = (erster + chrono::Months::new(1)).pred_opt().unwrap();
    if von == erster && bis == letzter {
        30
    } else {
        (bis - von).num_days() as u32 + 1
    }
}

/// The anteilige Beitragsbemessungsgrenze: annual limit times days divided by 360, rounded
/// (kb lohn/teilmonat-eintritt-und-austritt.md).
pub fn grenze(jahr: Decimal, tage: u32) -> Decimal {
    runden(jahr * Decimal::from(tage) / Decimal::from(360))
}

pub struct Grenzen {
    pub kranken_pflege: Decimal,
    pub renten_arbeitslosen: Decimal,
}

pub fn grenzen(w: &Werte, tage: u32) -> Result<Grenzen, Error> {
    Ok(Grenzen {
        kranken_pflege: grenze(w.d("sv.bbg_kv_pv_jahr")?, tage),
        renten_arbeitslosen: grenze(w.d("sv.bbg_rv_alv_jahr")?, tage),
    })
}

fn halbe(base: Decimal, satz: Decimal) -> Decimal {
    runden(base * pz(satz) / Decimal::TWO)
}

/// The share of the Pflegeversicherung each side bears, in percent.
fn pv_saetze(w: &Werte, m: &Merkmale) -> Result<(Decimal, Decimal), Error> {
    let gesamt = w.d("sv.pv_satz")?;
    let an_grund = if m.sachsen {
        w.d("sv.pv_arbeitnehmer_sachsen")?
    } else {
        gesamt / Decimal::TWO
    };
    let ag = gesamt - an_grund;
    let an = an_grund - Decimal::from(m.pv_abschlaege()) * w.d("sv.pv_abschlag")?;
    Ok((an, ag))
}

/// The base capped at the anteilige limit `schluessel`. A limit not final yet caps nothing: the
/// pay at or below each of its candidates is the base, above one of them it is refused, naming the
/// limit.
pub fn kappen(w: &Werte, schluessel: &str, entgelt: Decimal, tage: u32) -> Result<(Decimal, bool), Error> {
    if w.endgueltig(schluessel) {
        let g = grenze(w.d(schluessel)?, tage);
        return Ok((entgelt.min(g), entgelt > g));
    }
    if entgelt <= grenze(w.untergrenze(schluessel)?, tage) {
        Ok((entgelt, false))
    } else {
        Err(crate::werte::fehlt(w.jahr, schluessel))
    }
}

/// The limit of the Pflegeversicherung: its own entry where the year has one (2027), else the one of
/// the Krankenversicherung.
fn pv_grenze(w: &Werte) -> &'static str {
    if w.eintraege.contains_key("sv.bbg_pv_jahr") {
        "sv.bbg_pv_jahr"
    } else {
        "sv.bbg_kv_pv_jahr"
    }
}

/// The contributions of a month from the Arbeitsentgelt subject to contributions (laufend) and the
/// Sozialversicherungstage. A branch a value not final yet would change is left open.
pub fn beitraege(w: &Werte, m: &Merkmale, u: &Umlagen, entgelt: Decimal, tage: u32) -> Result<Beitraege, Error> {
    auf_basis(
        w,
        m,
        u,
        kappen(w, "sv.bbg_kv_pv_jahr", entgelt, tage),
        kappen(w, pv_grenze(w), entgelt, tage),
        kappen(w, "sv.bbg_rv_alv_jahr", entgelt, tage),
    )
}

/// The lines from bases already capped per branch group (Krankenversicherung, Pflegeversicherung,
/// Renten- and Arbeitslosenversicherung); a base refused for a value not final yet leaves its
/// branches open.
pub fn auf_basis(
    w: &Werte,
    m: &Merkmale,
    u: &Umlagen,
    kv: Result<(Decimal, bool), Error>,
    pv: Result<(Decimal, bool), Error>,
    rv: Result<(Decimal, bool), Error>,
) -> Result<Beitraege, Error> {
    let mut zeilen = Vec::new();
    let mut offen = Vec::new();
    let mut zuschuss = None;
    // A Geschäftsführer who is no Beschäftigter pays no contributions (his own insurance is his);
    // only the Umlagen lines follow, at 0.00.
    let m = &if m.ohne_sv() {
        Merkmale {
            krankenversicherung: Krankenversicherung::Keine,
            rentenversicherung: false,
            arbeitslosenversicherung: false,
            ..m.clone()
        }
    } else {
        m.clone()
    };
    let kv_satz = w.d("sv.kv_satz")?;
    let (pv_an, pv_ag) = pv_saetze(w, m)?;
    let zuschlag = || w.d("sv.pv_zuschlag");
    let zeile = |zweig, satz, basis, gekappt, an, ag| Line {
        zweig,
        satz,
        bemessungsgrundlage: basis,
        gekappt,
        arbeitnehmer: an,
        arbeitgeber: ag,
    };
    match m.krankenversicherung {
        Krankenversicherung::Pflicht => {
            if let Some((kv_basis, kv_gekappt)) = teil(Zweig::Krankenversicherung.name(), kv, &mut offen)? {
                let kv = halbe(kv_basis, kv_satz);
                zeilen.push(zeile(Zweig::Krankenversicherung, kv_satz, kv_basis, kv_gekappt, kv, kv));
                // The Zusatzbeitrag is computed and rounded on its own (§ 2 Abs. 1 BVV; GKV-Spitzenverband,
                // RS 2014/254; kb sozialversicherung-beitraege.md, "Rechnen und runden").
                let zb = halbe(kv_basis, m.zusatzbeitragssatz);
                zeilen.push(zeile(
                    Zweig::Zusatzbeitrag,
                    m.zusatzbeitragssatz,
                    kv_basis,
                    kv_gekappt,
                    zb,
                    zb,
                ));
            }
            // The Zuschlag is read only for a person who owes it (a value not final yet changes
            // nothing for the others); a Zuschlag not final refuses only itself, the contribution
            // per side is computed (kb lohn/werte-2027.md, "Folgen für die Software").
            if let Some((pv_basis, pv_gekappt)) = teil(Zweig::Pflegeversicherung.name(), pv, &mut offen)? {
                let pv_satz = w.d("sv.pv_satz")?;
                zeilen.push(zeile(
                    Zweig::Pflegeversicherung,
                    pv_satz,
                    pv_basis,
                    pv_gekappt,
                    runden(pv_basis * pz(pv_an)),
                    runden(pv_basis * pz(pv_ag)),
                ));
                let zuschlag = if m.kinderlos_ueber_23 {
                    teil(Zweig::Pflegeversicherung.name(), zuschlag(), &mut offen)?
                } else {
                    Some(Decimal::ZERO)
                };
                if let Some(zuschlag) = zuschlag {
                    zeilen.push(zeile(
                        Zweig::ZuschlagKinderlose,
                        zuschlag,
                        pv_basis,
                        pv_gekappt,
                        runden(pv_basis * pz(zuschlag)),
                        Decimal::ZERO,
                    ));
                }
            }
        }
        Krankenversicherung::FreiwilligFirmenzahler | Krankenversicherung::FreiwilligSelbstzahler => {
            let (kv_basis, _) = kv?;
            let (pv_basis, _) = pv?;
            // § 257 Abs. 1 SGB V, § 61 Abs. 1 SGB XI: the Zuschuss is what the employer would bear
            // under duty (the half rounded, § 2 BVV). The member's own contribution is per rate the
            // rounded product of the income and the full rate (RS 2014/254, Abschnitt 1.12;
            // Beitragsverfahrensgrundsätze Selbstzahler § 9), also for a Firmenzahler.
            let k = halbe(kv_basis, kv_satz);
            let zb = halbe(kv_basis, m.zusatzbeitragssatz);
            let pv = runden(pv_basis * pz(pv_ag));
            let pv_mitglied_satz = w.d("sv.pv_satz")?
                + if m.kinderlos_ueber_23 {
                    zuschlag()?
                } else {
                    Decimal::ZERO
                }
                - Decimal::from(m.pv_abschlaege()) * w.d("sv.pv_abschlag")?;
            let mk = runden(kv_basis * pz(kv_satz));
            let mzb = runden(kv_basis * pz(m.zusatzbeitragssatz));
            let mpv = runden(pv_basis * pz(pv_mitglied_satz));
            zuschuss = Some(Zuschuss {
                krankenversicherung: k,
                zusatzbeitrag: zb,
                pflegeversicherung: pv,
                gesamt: k + zb + pv,
                mitglied: Some(Mitglied {
                    krankenversicherung: mk,
                    zusatzbeitrag: mzb,
                    pflegeversicherung_mit_zuschlag: mpv,
                    gesamt: mk + mzb + mpv,
                }),
                ..Default::default()
            });
        }
        Krankenversicherung::Privat => {
            // § 257 Abs. 2 SGB V: half the allgemeiner Beitragssatz plus half the durchschnittlicher
            // Zusatzbeitragssatz on the Entgelt up to the limit, at most half the premium.
            let (kv_basis, _) = kv?;
            let (pv_basis, _) = pv?;
            let dzb = w.d("sv.durchschnittlicher_zusatzbeitragssatz")?;
            let hoechst_kv = runden(kv_basis * pz(kv_satz + dzb) / Decimal::TWO);
            let hoechst_pv = runden(pv_basis * pz(pv_ag));
            let k = hoechst_kv.min(runden(m.beitrag_private_kv / Decimal::TWO));
            let pv = hoechst_pv.min(runden(m.beitrag_private_pv / Decimal::TWO));
            zuschuss = Some(Zuschuss {
                krankenversicherung: k,
                zusatzbeitrag: Decimal::ZERO,
                pflegeversicherung: pv,
                gesamt: k + pv,
                hoechst_kv,
                mitglied: None,
                hoechst_pv,
            });
        }
        Krankenversicherung::Keine => {}
    }
    let rv_basis = teil("Renten- und Arbeitslosenversicherung, Umlagen", rv, &mut offen)?;
    if let (true, Some((rv_basis, rv_gekappt))) = (m.rentenversicherung, rv_basis) {
        let s = w.d("sv.rv_satz")?;
        let x = halbe(rv_basis, s);
        zeilen.push(zeile(Zweig::Rentenversicherung, s, rv_basis, rv_gekappt, x, x));
    }
    if let (true, Some((rv_basis, rv_gekappt))) = (m.arbeitslosenversicherung, rv_basis) {
        let s = w.d("sv.alv_satz")?;
        let x = halbe(rv_basis, s);
        zeilen.push(zeile(Zweig::Arbeitslosenversicherung, s, rv_basis, rv_gekappt, x, x));
    }
    // Umlagen on the Entgelt of the pension insurance, also when not insured there (§ 7 Abs. 2
    // AAG, § 358 Abs. 2 SGB III), for every Beschäftigter (§ 7 Abs. 1 SGB IV). A Geschäftsführer
    // who is no Beschäftigter has none (lines of 0.00); whether he is one is asked, never assumed;
    // the Insolvenzgeldumlage of an employed Geschäftsführer is an open point
    // (kb lohn/geschaeftsfuehrer-gmbh.md, "Umlagen U1, U2 und Insolvenzgeldumlage").
    let mut ohne_umlagen = false;
    if m.geschaeftsfuehrer {
        match m.beschaeftigter {
            Some(false) => ohne_umlagen = true,
            Some(true) => w.offen(
                "sv.umlagen_gf_beschaeftigt",
                "Umlagen of a Geschäftsführer who is a Beschäftigter are not settled yet.",
                "Die Umlagen eines Geschäftsführers, der Beschäftigter ist, werden noch nicht abgerechnet.",
            )?,
            None => {
                return Err(decuma_commands::Error::new(
                    decuma_commands::Code::Validation,
                    "Whether the Geschäftsführer is a Beschäftigter (§ 7 Abs. 1 SGB IV) decides the Umlagen; it depends on your case.",
                )
                .de("Ob der Geschäftsführer Beschäftigter ist (§ 7 Abs. 1 SGB IV), entscheidet über die Umlagen; das hängt von deinem Fall ab.")
                .next("Answer beschaeftigter (true or false) from the Statusfeststellung or your advice on it.")
                .next_de("beschaeftigter beantworten (ja oder nein), nach der Statusfeststellung oder deiner Beratung"));
            }
        }
    }
    if let Some((rv_basis, rv_gekappt)) = rv_basis {
        let u1 = if u.u1_pflichtig {
            runden(rv_basis * pz(u.satz_u1))
        } else {
            Decimal::ZERO
        };
        zeilen.push(zeile(
            Zweig::UmlageU1,
            u.satz_u1,
            rv_basis,
            rv_gekappt,
            Decimal::ZERO,
            u1,
        ));
        zeilen.push(zeile(
            Zweig::UmlageU2,
            u.satz_u2,
            rv_basis,
            rv_gekappt,
            Decimal::ZERO,
            runden(rv_basis * pz(u.satz_u2)),
        ));
        let ins = w.d("sv.insolvenzgeld_satz")?;
        zeilen.push(zeile(
            Zweig::Insolvenzgeldumlage,
            ins,
            rv_basis,
            rv_gekappt,
            Decimal::ZERO,
            runden(rv_basis * pz(ins)),
        ));
    }
    if ohne_umlagen {
        for z in zeilen.iter_mut().filter(|z| z.zweig.ist_umlage()) {
            z.arbeitgeber = Decimal::ZERO;
        }
    }
    let zuschuss_versorgung = match rv_basis {
        Some((rv_basis, _)) if m.berufsstaendisch && !m.rentenversicherung && !m.ohne_sv() => {
            let z = halbe(rv_basis, w.d("sv.rv_satz")?);
            Some((z, z.min(runden(m.beitrag_versorgungseinrichtung / Decimal::TWO))))
        }
        _ => None,
    };
    Ok(Beitraege {
        zeilen,
        zuschuss,
        zuschuss_versorgung,
        beitragsgruppe: beitragsgruppe(m),
        offen,
    })
}

/// Beitragsgruppenschlüssel KV-RV-ALV-PV (Gemeinsames Rundschreiben Meldeverfahren, Anlage 1).
pub fn beitragsgruppe(m: &Merkmale) -> String {
    let (kv, pv) = match m.krankenversicherung {
        Krankenversicherung::Pflicht => (1, 1),
        Krankenversicherung::FreiwilligFirmenzahler => (9, 1),
        Krankenversicherung::FreiwilligSelbstzahler => (0, 1),
        Krankenversicherung::Privat | Krankenversicherung::Keine => (0, 0),
    };
    format!(
        "{kv}-{}-{}-{pv}",
        m.rentenversicherung as u8, m.arbeitslosenversicherung as u8
    )
}

/// The facts of a one-off payment (§ 23a SGB IV).
pub struct Einmalzahlung {
    pub monat: NaiveDate,
    pub betrag: Decimal,
    pub laufend_monat: Decimal,
    /// Beitragspflichtiges Entgelt of the year so far including this month's laufendes Entgelt;
    /// None: the laufendes Entgelt of every month since January.
    pub bisher_kv: Option<Decimal>,
    pub bisher_rv: Option<Decimal>,
    /// Sozialversicherungstage of the year up to the end of this month; None: 30 per month.
    pub tage_im_jahr: Option<u32>,
    /// The employment existed in the previous year (Märzklausel).
    pub beschaeftigt_im_vorjahr: bool,
    /// The person is krankenversicherungspflichtig (else the limit of the pension insurance decides).
    pub kv_pflichtig: bool,
}

#[derive(Debug)]
pub struct Zuordnung {
    /// First day of the month the payment belongs to.
    pub monat: NaiveDate,
    pub anteilige_grenze_kv: Decimal,
    pub anteilige_grenze_rv: Decimal,
    /// Remaining room in the current year under the limit that decides.
    pub differenz: Decimal,
    /// Subject to contributions in the current year (None when assigned to the previous year).
    pub pflichtig: Option<(Decimal, Decimal)>,
}

/// Where a one-off payment belongs and how much of it is subject to contributions in the current
/// year (§ 23a Abs. 3 and 4 SGB IV; kb lohn/sonstige-bezuege-und-einmalzahlungen.md).
pub fn einmalzahlung(w: &Werte, e: &Einmalzahlung) -> Result<Zuordnung, Error> {
    let monate = e.monat.month();
    let tage = e.tage_im_jahr.unwrap_or(30 * monate);
    let g = grenzen(w, tage)?;
    let laufend = e.laufend_monat * Decimal::from(monate);
    let bisher_kv = e.bisher_kv.unwrap_or(laufend);
    let bisher_rv = e.bisher_rv.unwrap_or(laufend);
    let rest_kv = (g.kranken_pflege - bisher_kv).max(Decimal::ZERO);
    let rest_rv = (g.renten_arbeitslosen - bisher_rv).max(Decimal::ZERO);
    let differenz = if e.kv_pflichtig { rest_kv } else { rest_rv };
    let maerz = monate <= 3 && e.beschaeftigt_im_vorjahr && e.betrag > differenz;
    Ok(Zuordnung {
        monat: if maerz {
            NaiveDate::from_ymd_opt(e.monat.year() - 1, 12, 1).unwrap()
        } else {
            e.monat.with_day(1).unwrap()
        },
        anteilige_grenze_kv: g.kranken_pflege,
        anteilige_grenze_rv: g.renten_arbeitslosen,
        differenz,
        pflichtig: (!maerz).then(|| (e.betrag.min(rest_kv), e.betrag.min(rest_rv))),
    })
}

/// The part of a one-off payment assigned to December of the previous year that is subject to
/// contributions there, with the limits of that year (rule data of the previous year).
pub fn einmalzahlung_vorjahr(
    vorjahr: &Werte,
    betrag: Decimal,
    bisher_kv: Decimal,
    bisher_rv: Decimal,
) -> Result<(Decimal, Decimal), Error> {
    let kv = (vorjahr.d("sv.bbg_kv_pv_jahr")? - bisher_kv).max(Decimal::ZERO);
    let rv = (vorjahr.d("sv.bbg_rv_alv_jahr")? - bisher_rv).max(Decimal::ZERO);
    Ok((betrag.min(kv), betrag.min(rv)))
}

/// Contributions on the parts of a one-off payment subject to contributions (no U1: § 7 Abs. 2
/// Satz 2 AAG).
pub fn beitraege_einmalzahlung(
    w: &Werte,
    m: &Merkmale,
    u: &Umlagen,
    pflichtig_kv: Decimal,
    pflichtig_rv: Decimal,
) -> Result<Vec<Line>, Error> {
    let mut b = auf_basis(
        w,
        m,
        u,
        Ok((pflichtig_kv, false)),
        Ok((pflichtig_kv, false)),
        Ok((pflichtig_rv, false)),
    )?;
    for z in b.zeilen.iter_mut().filter(|z| z.zweig == Zweig::UmlageU1) {
        z.bemessungsgrundlage = Decimal::ZERO;
        z.arbeitgeber = Decimal::ZERO;
    }
    Ok(b.zeilen)
}
