//! Anlage V (kb `einkommensteuer/anlage-v-vermietung.md`), Anlage R (kb
//! `einkommensteuer/anlage-r-renten.md`), Anlage S and G with the Gewerbesteueranrechnung (kb
//! `einkommensteuer/anlage-s-g-aus-euer.md`).

use chrono::{Datelike, Months, NaiveDate};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

use crate::{Fehlt, Offen, OffenArt, Parameter, cent, dec, euro_ab, offen};

const Z: Decimal = Decimal::ZERO;

pub const AFA_ZEITANTEILIG: Offen = offen(
    "afa_zeitanteilig",
    OffenArt::Freigabe,
    "Die Wohnung wurde im Jahr gekauft, verkauft oder erstmals oder zuletzt vermietet. Die Abschreibung dieses Jahres steht nur für einen Teil des Jahres zu; trage den Betrag in Mein ELSTER selbst ein.",
    "The flat was bought, sold, or let for the first or last time during the year. Depreciation is due for part of the year only; enter the amount in Mein ELSTER yourself.",
);
pub const AFA_RESTWERT: Offen = offen(
    "afa_restwert",
    OffenArt::Freigabe,
    "Die Abschreibung des Gebäudes ist bald vollständig; der restliche Betrag ist zu prüfen.",
    "The building is nearly fully depreciated; the remaining amount needs checking.",
);
pub const VERBILLIGT_PROGNOSE: Offen = offen(
    "verbilligt_prognose",
    OffenArt::Freigabe,
    "Die Miete liegt zwischen 50 und 66 Prozent der ortsüblichen Miete. Ob die Werbungskosten voll abziehbar sind, hängt von einer Überschussprognose ab; das Programm kürzt nicht von sich aus.",
    "The rent lies between 50 and 66 percent of the local rent. Whether the costs are deductible in full depends on a forecast of the surplus; nothing is reduced automatically.",
);
pub const FAHRTEN_RHYTHMUS: Offen = offen(
    "fahrten_rhythmus",
    OffenArt::Rueckfrage,
    "Fährst du in einem festen, fortlaufenden Rhythmus zur vermieteten Wohnung (zum Beispiel jede Woche)?",
    "Do you visit the let flat in a fixed, continuing rhythm (for example every week)?",
);
pub const FAHRTEN_REGELMAESSIG: Offen = offen(
    "fahrten_regelmaessig",
    OffenArt::Fachlich,
    "Du fährst in einem festen Rhythmus zur vermieteten Wohnung. Ob dafür andere Sätze gelten, hängt von deinem Fall ab; gerechnet ist mit dem Satz je gefahrenem Kilometer.",
    "You visit the let flat in a fixed rhythm. Whether other rates apply depends on your case; computed with the rate per kilometre driven.",
);
pub const FOLGERENTE: Offen = offen(
    "folgerente",
    OffenArt::Freigabe,
    "Die Rente folgt auf eine frühere Rente aus derselben Versicherung. Der steuerpflichtige Anteil richtet sich dann nach der Laufzeit der früheren Rente; trage die Rente in Mein ELSTER mit den Angaben der Rentenbezugsmitteilung ein.",
    "The pension follows an earlier pension of the same insurance; its taxable share depends on the earlier pension. Enter it in Mein ELSTER with the data of the pension statement.",
);
pub const RENTE_GEAENDERT: Offen = offen(
    "rente_geaendert",
    OffenArt::Freigabe,
    "Der Jahresbetrag der Rente hat sich nicht nur durch eine Rentenanpassung geändert (zum Beispiel Teilrente). Der steuerfreie Teil wird dann neu berechnet; nimm den Wert aus dem Bescheid des Finanzamts.",
    "The pension changed for a reason other than a regular adjustment (for example a partial pension). The tax-free part is recomputed; take the value from the tax office's notice.",
);
pub const STEUERFREIER_TEIL_ERSATZWEISE: Offen = offen(
    "steuerfreier_teil_ersatzweise",
    OffenArt::Rueckfrage,
    "Der festgeschriebene steuerfreie Teil der Rente fehlt; die Schätzung rechnet mit dem Rentenanpassungsbetrag. Trage den steuerfreien Teil aus dem letzten Bescheid ein, dann rechnet sie genau.",
    "The fixed tax-free part of the pension is missing; the estimate uses the adjustment amount. Enter the tax-free part from the last notice for an exact figure.",
);
pub const RENTE_FEHLT: Offen = offen(
    "rente_steuerfreier_teil_fehlt",
    OffenArt::Rueckfrage,
    "Für die Rente fehlt der steuerfreie Teil oder der Jahresbetrag des Jahres nach dem Rentenbeginn.",
    "The pension needs its tax-free part or the yearly amount of the year after it began.",
);

// --- Anlage V ---------------------------------------------------------------------------------

/// Linear depreciation rate by the year of completion (§ 7 Abs. 4 Satz 1 Nr. 2 EStG).
pub fn afa_satz(p: &Parameter, fertigstellung: i32) -> Result<Decimal, Fehlt> {
    p.d(
        "vermietung",
        match fertigstellung {
            ..1925 => "afa_vor_1925",
            1925..=2022 => "afa_1925_2022",
            _ => "afa_ab_2023",
        },
    )
}

/// Yearly depreciation for a full year of letting; a part year is not settled by the rules.
pub fn afa(
    p: &Parameter,
    gebaeudeanteil: Decimal,
    fertigstellung: i32,
    ganzes_jahr: bool,
    jahre_bisher: i64,
) -> Result<Result<Decimal, Offen>, Fehlt> {
    let satz = afa_satz(p, fertigstellung)?;
    if !ganzes_jahr {
        return Ok(Err(AFA_ZEITANTEILIG));
    }
    // ponytail: the remaining value is checked by years of full depreciation, not to the cent; the
    // last years are gated instead.
    if dec(jahre_bisher + 1) * satz >= dec(1) {
        return Ok(Err(AFA_RESTWERT));
    }
    Ok(Ok(cent(gebaeudeanteil * satz)))
}

/// Kaufpreisaufteilung by the ratio of the values (H 7.3 EStH): (Gebäude, Boden).
pub fn kaufpreisaufteilung(
    anschaffungskosten: Decimal,
    gebaeudewert: Decimal,
    bodenwert: Decimal,
) -> (Decimal, Decimal) {
    let g = cent(anschaffungskosten * gebaeudewert / (gebaeudewert + bodenwert));
    (g, anschaffungskosten - g)
}

/// § 82b EStDV: the share of a spread Erhaltungsaufwand paid in `bezahlt` for the year `jahr`; in
/// the year the letting ends the rest. The share is A / n, rounded by the configured rule
/// `rundung.verteilung` (the remainder goes to the last or the first year).
pub fn verteilter_anteil(
    p: &Parameter,
    aufwand: Decimal,
    jahre: i64,
    bezahlt: i32,
    jahr: i32,
    ende: Option<i32>,
) -> Result<Decimal, Fehlt> {
    let roh = aufwand / dec(jahre);
    let regel = crate::regel(p, "verteilung")?;
    let (anteil, rest_zuerst) = match regel.as_str() {
        "centgenau" => (crate::cent_ab(roh), false),
        "volle_euro_rest_im_letzten_jahr" => (euro_ab(roh), false),
        "volle_euro_rest_im_ersten_jahr" => (euro_ab(roh), true),
        _ => return Err(Fehlt("rundung.verteilung".into())),
    };
    let letzter = bezahlt + jahre as i32 - 1;
    let rest = aufwand - anteil * dec(jahre);
    Ok(if jahr < bezahlt || jahr > letzter || ende.is_some_and(|e| jahr > e) {
        Z
    } else if ende == Some(jahr) {
        // The rest in the year the letting ends (§ 82b Abs. 2 EStDV).
        aufwand - anteil * dec((jahr - bezahlt) as i64) - if rest_zuerst { rest } else { Z }
    } else if (rest_zuerst && jahr == bezahlt) || (!rest_zuerst && jahr == letzter) {
        anteil + rest
    } else {
        anteil
    })
}

#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
pub struct Massnahme {
    /// Day of the service (Leistungsdatum).
    pub leistung: NaiveDate,
    /// Net amount without Umsatzsteuer, after refunds by third parties.
    pub netto: Decimal,
    /// Gross amount: what raises the depreciation base where no Vorsteuer is deductible.
    #[serde(default)]
    pub brutto: Option<Decimal>,
    /// Erhaltungsarbeiten that arise every year (Wartung) or Erweiterungen: not counted.
    #[serde(default)]
    pub nicht_mitzuzaehlen: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, schemars::JsonSchema)]
pub struct Anschaffungsnah {
    pub grenze: Decimal,
    #[serde(rename = "period_until")]
    pub zeitraum_bis: NaiveDate,
    pub summe_im_zeitraum: Decimal,
    pub ueberschritten: bool,
}

/// 15-Prozent-Regel (§ 6 Abs. 1 Nr. 1a EStG, BMF vom 26.01.2026 Rn. 62): the three years run to the
/// day from the transfer; above the limit every counted measure of the period is Herstellungskosten.
pub fn anschaffungsnah(
    p: &Parameter,
    gebaeude: Decimal,
    uebergang: NaiveDate,
    massnahmen: &[Massnahme],
) -> Result<Anschaffungsnah, Fehlt> {
    let jahre = p.d("vermietung", "anschaffungsnah_jahre")?;
    let monate = u32::try_from(jahre.trunc().mantissa() * 12).unwrap_or(36);
    let bis = uebergang + Months::new(monate) - chrono::Days::new(1);
    let grenze = cent(gebaeude * p.d("vermietung", "anschaffungsnah_satz")?);
    let summe: Decimal = massnahmen
        .iter()
        .filter(|m| !m.nicht_mitzuzaehlen && m.leistung >= uebergang && m.leistung <= bis)
        .map(|m| m.netto)
        .sum();
    Ok(Anschaffungsnah {
        grenze,
        zeitraum_bis: bis,
        summe_im_zeitraum: summe,
        ueberschritten: summe > grenze,
    })
}

#[derive(Clone, Debug, PartialEq, Serialize, schemars::JsonSchema)]
pub struct Verbilligt {
    /// Agreed rent with Umlagen over the local rent with umlagefähige Kosten, in percent (2 places).
    pub quote_prozent: Decimal,
    /// Line 87: the reduction in percent, when below the lower limit.
    pub kuerzung_prozent: Option<Decimal>,
    pub abziehbare_werbungskosten: Option<Decimal>,
}

/// Verbilligte Vermietung (§ 21 Abs. 2 EStG, R 21.3 EStR): below 50 Prozent the Werbungskosten are
/// reduced by 1 - q; from 66 Prozent in full; in between not settled without a forecast.
pub fn verbilligt(
    p: &Parameter,
    miete: Decimal,
    umlagen: Decimal,
    ortsueblich: Decimal,
    umlagefaehig: Decimal,
    werbungskosten: Decimal,
) -> Result<Result<Verbilligt, Offen>, Fehlt> {
    let q = (miete + umlagen) / (ortsueblich + umlagefaehig);
    let prozent = cent(q * dec(100));
    if q >= p.d("vermietung", "verbilligt_obere")? {
        return Ok(Ok(Verbilligt {
            quote_prozent: prozent,
            kuerzung_prozent: None,
            abziehbare_werbungskosten: Some(werbungskosten),
        }));
    }
    if q >= p.d("vermietung", "verbilligt_untere")? {
        return Ok(Err(VERBILLIGT_PROGNOSE));
    }
    Ok(Ok(Verbilligt {
        quote_prozent: prozent,
        kuerzung_prozent: Some(cent((dec(1) - q) * dec(100))),
        abziehbare_werbungskosten: Some(cent(werbungskosten * q)),
    }))
}

/// Year in which a regularly recurring receipt counts: received within ten days around the turn of
/// the year it belongs to that year (§ 11 Abs. 1 Satz 2 EStG; kb euer-und-anlage-aveuer.md).
pub fn jahr_der_einnahme(eingang: NaiveDate, gehoert_zu: i32) -> i32 {
    let wende = NaiveDate::from_ymd_opt(gehoert_zu.max(eingang.year()), 1, 1).unwrap_or(eingang);
    let abstand = (eingang - wende).num_days();
    if gehoert_zu != eingang.year() && (-10..10).contains(&abstand) {
        gehoert_zu
    } else {
        eingang.year()
    }
}

/// Trips to the object: kilometres driven times the rate per kilometre (§ 9 Abs. 1 Satz 3 Nr. 4a,
/// Abs. 3 EStG). No number of trips decides anything; whether the object is visited in a fixed,
/// continuing rhythm is asked (unanswered: Rückfrage), and a "yes" is flagged as a question of the
/// case. The Entfernungspauschale is never applied by itself.
pub fn fahrten_mietobjekt(
    p: &Parameter,
    fahrten: i64,
    einfache_km: i64,
    regelmaessig: Option<bool>,
) -> Result<(i64, Decimal, Option<Offen>), Fehlt> {
    let km = fahrten * einfache_km * 2;
    let vermerk = match regelmaessig {
        None => Some(FAHRTEN_RHYTHMUS),
        Some(true) => Some(FAHRTEN_REGELMAESSIG),
        Some(false) => None,
    };
    Ok((km, cent(dec(km) * p.d("kilometersatz", "pkw")?), vermerk))
}

/// A line of the form in full euro.
pub fn zeile(x: Decimal) -> Decimal {
    x.round_dp_with_strategy(0, rust_decimal::RoundingStrategy::MidpointAwayFromZero)
}

// --- Anlage R ---------------------------------------------------------------------------------

/// Besteuerungsanteil in percent by the year the pension began (§ 22 Nr. 1 Satz 3 Buchst. a
/// Doppelbuchst. aa EStG): every start up to 2005 takes 50 Prozent.
pub fn besteuerungsanteil(p: &Parameter, beginn: i32) -> Result<Decimal, Fehlt> {
    let ab = p.d("renten", "besteuerungsanteil_ab")?.trunc().mantissa() as i32;
    let t = p.liste("renten", "besteuerungsanteil")?;
    let i = (beginn.max(ab) - ab) as usize;
    Ok(*t
        .get(i)
        .or(t.last())
        .ok_or_else(|| Fehlt("renten.besteuerungsanteil".into()))?)
}

/// Completed years of age on a day (the birthday completes the year).
pub fn lebensjahr(geburt: NaiveDate, tag: NaiveDate) -> i64 {
    let mut j = (tag.year() - geburt.year()) as i64;
    if (tag.month(), tag.day()) < (geburt.month(), geburt.day()) {
        j -= 1;
    }
    j
}

/// Ertragsanteil in percent by the completed age at the start (Doppelbuchst. bb Satz 4).
pub fn ertragsanteil(p: &Parameter, alter: i64) -> Result<Decimal, Fehlt> {
    let t = p.wert("renten", "ertragsanteil")?;
    t.as_array()
        .into_iter()
        .flatten()
        .filter_map(|r| Some((r.get(0)?.as_i64()?, r.get(1)?.as_i64()?)))
        .rfind(|(ab, _)| *ab <= alter)
        .map(|(_, v)| dec(v))
        .ok_or_else(|| Fehlt("renten.ertragsanteil".into()))
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Basisrente {
    #[serde(rename = "start")]
    pub beginn: NaiveDate,
    /// Gross yearly amount of this year (Anlage R Zeile 4).
    pub jahresbetrag: Decimal,
    /// Part of it that stems only from regular adjustments (Zeile 5).
    #[serde(default)]
    pub anpassungsbetrag: Option<Decimal>,
    /// The tax-free part fixed in the year after the start (from the notice or computed then).
    #[serde(default)]
    pub steuerfreier_teil: Option<Decimal>,
    /// The yearly amount of the year after the start, from which the tax-free part is fixed.
    #[serde(default)]
    pub jahresbetrag_folgejahr: Option<Decimal>,
    /// Follows an earlier pension of the same insurance (Anlage R Zeilen 7 und 8).
    #[serde(default)]
    pub folgerente: bool,
    /// The yearly amount changed for another reason than a regular adjustment.
    #[serde(default)]
    pub anders_geaendert: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, schemars::JsonSchema)]
pub struct Rentenergebnis {
    pub besteuerungsanteil_prozent: Decimal,
    /// The tax-free part as fixed (from the year after the start on).
    pub steuerfreier_teil: Option<Decimal>,
    pub steuerpflichtig: Decimal,
    pub vermerke: Vec<Offen>,
}

/// Taxable part of a Basisrente in `jahr` (§ 22 Nr. 1 Satz 3 Buchst. a Doppelbuchst. aa Satz 3
/// bis 7 EStG): in the year of the start amount times share; from the next year on the amount minus
/// the fixed tax-free part, fixed from the amount of the year after the start.
pub fn basisrente(p: &Parameter, jahr: i32, r: &Basisrente) -> Result<Result<Rentenergebnis, Offen>, Fehlt> {
    if r.folgerente {
        return Ok(Err(FOLGERENTE));
    }
    if r.anders_geaendert {
        return Ok(Err(RENTE_GEAENDERT));
    }
    let b = r.beginn.year();
    let prozent = besteuerungsanteil(p, b)?;
    let anteil = prozent / dec(100);
    let mut vermerke = vec![];
    if jahr == b {
        return Ok(Ok(Rentenergebnis {
            besteuerungsanteil_prozent: prozent,
            steuerfreier_teil: None,
            steuerpflichtig: crate::runde(p, "steuerfreier_teil", r.jahresbetrag * anteil)?,
            vermerke,
        }));
    }
    let frei = if let Some(f) = r.steuerfreier_teil {
        f
    } else if let Some(j) = (jahr == b + 1).then_some(r.jahresbetrag).or(r.jahresbetrag_folgejahr) {
        // The tax-free part is the difference (centgenau); the variant `volle_euro_abgeschnitten`
        // rounds the taxable part down instead.
        if crate::regel(p, "steuerfreier_teil")? == "centgenau" {
            cent(j * (dec(1) - anteil))
        } else {
            j - crate::runde(p, "steuerfreier_teil", j * anteil)?
        }
    } else if let Some(a) = r.anpassungsbetrag {
        vermerke.push(STEUERFREIER_TEIL_ERSATZWEISE);
        let s = cent((r.jahresbetrag - a) * anteil + a);
        return Ok(Ok(Rentenergebnis {
            besteuerungsanteil_prozent: prozent,
            steuerfreier_teil: None,
            steuerpflichtig: s,
            vermerke,
        }));
    } else {
        return Ok(Err(RENTE_FEHLT));
    };
    Ok(Ok(Rentenergebnis {
        besteuerungsanteil_prozent: prozent,
        steuerfreier_teil: Some(frei),
        steuerpflichtig: (r.jahresbetrag - frei).max(Z),
        vermerke,
    }))
}

/// Werbungskosten-Pauschbetrag for pensions, once per person, at most the receipts (§ 9a Satz 1
/// Nr. 3, Satz 2 EStG).
pub fn renten_pauschbetrag(p: &Parameter, einnahmen: Decimal, nachgewiesen: Decimal) -> Result<Decimal, Fehlt> {
    Ok(nachgewiesen.max(p.d("renten", "pauschbetrag")?.min(einnahmen.max(Z))))
}

// --- Anlage G and § 35 EStG -------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Serialize, schemars::JsonSchema)]
pub struct Gewerbesteuer {
    pub gewerbeertrag: Decimal,
    pub freibetrag: Decimal,
    pub messbetrag: Decimal,
    pub hebesatz: Decimal,
    pub gewerbesteuer: Decimal,
}

/// Messbetrag and Gewerbesteuer of a sole trader (§ 11 Abs. 1 und 2, § 16 Abs. 1 GewStG; R 14.1
/// Satz 3 GewStR): Gewerbeertrag down to 100 Euro, minus 24.500 Euro, times 3,5 Prozent, down to
/// full euro, times the Hebesatz.
pub fn gewerbesteuer(p: &Parameter, gewerbeertrag: Decimal, hebesatz: Decimal) -> Result<Gewerbesteuer, Fehlt> {
    let e = euro_ab(gewerbeertrag / dec(100)) * dec(100);
    let fb = p.d("gewerbe", "freibetrag")?;
    let mb = euro_ab((e - fb).max(Z) * p.d("gewerbe", "messzahl")?);
    Ok(Gewerbesteuer {
        gewerbeertrag: e,
        freibetrag: fb,
        messbetrag: mb,
        hebesatz,
        gewerbesteuer: cent(mb * hebesatz / dec(100)),
    })
}

#[derive(Clone, Debug, PartialEq, Serialize, schemars::JsonSchema)]
pub struct Ermaessigung35 {
    pub anrechnungsvolumen: Decimal,
    /// The Ermäßigungshöchstbetrag, to the cent.
    pub hoechstbetrag: Decimal,
    pub ermaessigung: Decimal,
    pub vermerke: Vec<Offen>,
}

/// § 35 Abs. 1 EStG with BMF vom 03.11.2016 Rn. 9: per Betrieb min(4 * Messbetrag, Gewerbesteuer),
/// summed; the Höchstbetrag is the reduced tariff tax times positive business income over all
/// positive income; the smaller counts.
pub fn ermaessigung_35(
    p: &Parameter,
    betriebe: &[(Decimal, Decimal)],
    geminderte_steuer: Decimal,
    positive_gewerbliche: Decimal,
    alle_positiven: Decimal,
) -> Result<Ermaessigung35, Fehlt> {
    let f = p.d("gewerbe", "faktor")?;
    let v: Decimal = betriebe.iter().map(|(mb, g)| (f * mb).min(*g)).sum();
    let h_roh = if alle_positiven > Z {
        geminderte_steuer * positive_gewerbliche.max(Z) / alle_positiven
    } else {
        Z
    };
    let h = crate::runde(p, "hoechstbetrag_35", h_roh)?;
    let vermerke = vec![];
    Ok(Ermaessigung35 {
        anrechnungsvolumen: v,
        hoechstbetrag: h,
        ermaessigung: v.min(h).min(geminderte_steuer.max(Z)),
        vermerke,
    })
}
