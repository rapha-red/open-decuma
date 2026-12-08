//! The Formulardefinition (rule data of art `formulardefinition`, schema at the top of
//! `regelwerk/formulardefinition-ustva-2026-01-01.toml`) and its interpreter: pure functions from
//! Buchungszeilen to the values of a Meldung, each with the lines behind it. Money stays exact;
//! rounding happens once per field by the named parameters of the definition.

use std::collections::{BTreeMap, BTreeSet};

use chrono::{Datelike, NaiveDate};
use decuma_commands::Sprache;
use decuma_core::{Betrag, Uuid};
use rust_decimal::RoundingStrategy;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Quelle {
    pub url: String,
    pub abgerufen_am: NaiveDate,
}

/// Which Buchungszeilen a field sums: their Steuerschlüssel, their role, and the side that counts
/// as plus (the other side, as of a Storno, counts as minus).
#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Auswahl {
    pub schluessel: Vec<String>,
    pub rolle: String,
    pub plus: String,
    /// Only lines of a change of the base because the Entgelt became uncollectable (§ 17 Abs. 2
    /// Nr. 1 Satz 1 UStG; Kennzahl 50 and 37).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub uneinbringlich: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Feld {
    pub schluessel: String,
    #[serde(default)]
    pub kennzahl: Option<String>,
    pub zeile: u32,
    /// bemessungsgrundlage, steuer, vorsteuer, summe, angabe.
    pub art: String,
    /// euro (full euros), cent, angabe.
    pub einheit: String,
    pub label: String,
    pub bezeichnung: String,
    pub fundstelle: String,
    #[serde(default)]
    pub auswahl: Vec<Auswahl>,
    /// A tax computed from the Bemessungsgrundlage of this field.
    #[serde(default)]
    pub aus: Option<String>,
    /// A Vorsteuer that is the deductible part of the tax declared in these fields (§ 15 Abs. 1
    /// Satz 1 Nr. 3 and 4 UStG): their reported sum when the lines prove full deduction, else the
    /// booked sum.
    #[serde(default)]
    pub abzug_von: Vec<String>,
    #[serde(default)]
    pub plus: Vec<String>,
    #[serde(default)]
    pub minus: Vec<String>,
    /// berichtigte_anmeldung, sondervorauszahlung, datum_wechsel, or eingabe: a value from
    /// outside the lines, keyed by this field (`Eingabe::eingaben`; a yearly return's
    /// Vorauszahlungssoll, Besteuerungsart or an Angabe of the person).
    #[serde(default)]
    pub quelle_wert: Option<String>,
    /// The Kennzahl of the Voranmeldung a yearly field is reconciled with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voranmeldung: Option<String>,
    #[serde(default)]
    pub hinweis: Option<String>,
    #[serde(default, skip_serializing)]
    pub quelle: Option<Quelle>,
}

#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Parameter {
    pub schluessel: String,
    pub wert: String,
    pub verifiziert: bool,
    pub fundstelle: String,
    pub hinweis: String,
    #[serde(default, skip_serializing)]
    pub quelle: Option<Quelle>,
}

#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PruefRegel {
    pub schluessel: String,
    /// vorzeichen (not negative), pflicht (always filled), paar (a Bemessungsgrundlage and its
    /// tax, entered together) or rueckfrage (a line of one of `steuerschluessel` in the period
    /// needs a split the key does not carry: the period is asked, not computed).
    pub code: String,
    #[serde(default)]
    pub felder: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub steuerschluessel: Vec<String>,
    pub fundstelle: String,
    #[serde(default)]
    pub quelle: Option<Quelle>,
}

#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct VordruckKz {
    pub kennzahl: String,
    pub zeilen: String,
    #[serde(default)]
    pub grund: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Vordruck {
    pub schluessel: String,
    pub fundstelle: String,
    pub kennzahlen: Vec<VordruckKz>,
    #[serde(default)]
    pub quelle: Option<Quelle>,
}

/// The upload file of the portal's form (Filing 2): its format, whether its layout is confirmed
/// (otherwise the way is not offered) and the most lines one file takes.
#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Datei {
    pub schluessel: String,
    pub format: String,
    pub bestaetigt: bool,
    #[serde(default)]
    pub max_zeilen: Option<usize>,
    pub norm: String,
    #[serde(default)]
    pub quelle: Option<Quelle>,
}

#[derive(Deserialize)]
#[serde(tag = "typ", rename_all = "snake_case")]
#[allow(clippy::large_enum_variant)]
enum Eintrag {
    Parameter(Parameter),
    Feld(Feld),
    Pruefung(PruefRegel),
    Vordruck(Vordruck),
    Datei(Datei),
}

/// A loaded Formulardefinition.
#[derive(Clone, Debug)]
pub struct Definition {
    pub kennung: String,
    pub gueltig_ab: NaiveDate,
    pub parameter: Vec<Parameter>,
    pub felder: Vec<Feld>,
    pub pruefungen: Vec<PruefRegel>,
    pub vordruck: Vordruck,
    pub datei: Option<Datei>,
}

impl Definition {
    /// The rounding parameters of the yearly form are those of the Voranmeldung, one named
    /// setting, none of its own (kb jahresabschluss/umsatzsteuererklaerung-jahr.md, "Vordruck USt 2 A
    /// 2026", product decision of 2026-11-26): the yearly values are formed from the cent-exact
    /// yearly sum with the setting of the Voranmeldung. The yearly form's own entries of a loaded
    /// version stay as they are (ADR 0016) and are superseded here.
    pub fn rundung_von(&mut self, voranmeldung: &Definition) {
        for p in &mut self.parameter {
            if let Some(v) = voranmeldung.parameter.iter().find(|v| {
                v.schluessel == p.schluessel && matches!(p.schluessel.as_str(), "bemessungsgrundlage" | "steuer_basis")
            }) {
                *p = v.clone();
            }
        }
    }

    /// From the entries of a loaded version; checks the references between fields.
    pub fn aus_eintraegen(kennung: &str, gueltig_ab: NaiveDate, inhalt: &[Value]) -> Result<Self, String> {
        let (mut parameter, mut felder, mut pruefungen, mut vordruck, mut datei) = (vec![], vec![], vec![], None, None);
        for v in inhalt {
            match serde_json::from_value(v.clone()).map_err(|e| format!("{}: {e}", v["schluessel"]))? {
                Eintrag::Parameter(p) => parameter.push(p),
                Eintrag::Feld(f) => felder.push(f),
                Eintrag::Pruefung(p) => pruefungen.push(p),
                Eintrag::Vordruck(v) => vordruck = Some(v),
                Eintrag::Datei(d) => datei = Some(d),
            }
        }
        let d = Definition {
            kennung: kennung.into(),
            gueltig_ab,
            parameter,
            felder,
            pruefungen,
            vordruck: vordruck.ok_or("no entry of typ vordruck")?,
            datei,
        };
        let namen: BTreeSet<&str> = d.felder.iter().map(|f| f.schluessel.as_str()).collect();
        for f in &d.felder {
            for r in f.aus.iter().chain(&f.abzug_von).chain(&f.plus).chain(&f.minus) {
                // A sum may only name fields above it, so one pass in order computes everything.
                let pos = d.felder.iter().position(|g| &g.schluessel == r);
                if pos.is_none_or(|p| p >= d.felder.iter().position(|g| g.schluessel == f.schluessel).unwrap()) {
                    return Err(format!("{} names {r}, which is not a field above it", f.schluessel));
                }
            }
            if !f.abzug_von.is_empty() {
                // The proof compares booked tax and Vorsteuer: both must select the same keys.
                let keys = |namen: &[String]| -> BTreeSet<&str> {
                    d.felder
                        .iter()
                        .filter(|g| namen.contains(&g.schluessel))
                        .flat_map(|g| g.auswahl.iter().flat_map(|a| a.schluessel.iter().map(String::as_str)))
                        .collect()
                };
                if keys(&f.abzug_von) != keys(std::slice::from_ref(&f.schluessel)) {
                    return Err(format!("{}: abzug_von selects other keys than the field", f.schluessel));
                }
            }
            if !["euro", "cent", "angabe", "datum"].contains(&f.einheit.as_str()) {
                return Err(format!("{}: einheit {}", f.schluessel, f.einheit));
            }
        }
        for p in &d.pruefungen {
            if let Some(x) = p.felder.iter().find(|x| !namen.contains(x.as_str())) {
                return Err(format!("{}: unknown field {x}", p.schluessel));
            }
        }
        d.param("bemessungsgrundlage")?;
        d.param("steuer_basis")?;
        // Optional: without it Kennzahl 70 is not repeated.
        // Optional: without them Kennzahl 70 is not repeated and Kennzahl 38 rounds commercially.
        for name in ["kz70_folgemeldungen", "sondervorauszahlung_rundung", "freigabe_ab"] {
            if d.parameter.iter().any(|p| p.schluessel == name) {
                d.param(name)?;
            }
        }
        Ok(d)
    }

    fn param(&self, name: &str) -> Result<&str, String> {
        let p = self
            .parameter
            .iter()
            .find(|p| p.schluessel == name)
            .ok_or(format!("no parameter {name}"))?;
        match (name, p.wert.as_str()) {
            ("bemessungsgrundlage", "kaufmaennisch" | "abschneiden")
            | ("steuer_basis", "exakte_summe" | "gerundete_bmg")
            | ("kz70_folgemeldungen", "nicht_wiederholen" | "wiederholen")
            | ("sondervorauszahlung_rundung", "kaufmaennisch" | "abgerundet") => Ok(&p.wert),
            ("freigabe_ab", w) if w.parse::<NaiveDate>().is_ok() => Ok(&p.wert),
            _ => Err(format!("parameter {name}: unknown value {}", p.wert)),
        }
    }

    /// The first day a Voranmeldung of this form year is built (parameter `freigabe_ab`; none: from
    /// the start of the version).
    pub fn freigabe_ab(&self) -> Option<NaiveDate> {
        self.param("freigabe_ab").ok()?.parse().ok()
    }

    /// The Kennzahlen of the form this definition does not cover, with the reason.
    pub fn nicht_unterstuetzt(&self) -> Vec<&VordruckKz> {
        let da: BTreeSet<&str> = self.felder.iter().filter_map(|f| f.kennzahl.as_deref()).collect();
        self.vordruck
            .kennzahlen
            .iter()
            .filter(|k| !da.contains(k.kennzahl.as_str()))
            .collect()
    }
}

/// One Buchungszeile as the engine reads it.
#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct Line {
    pub buchung_id: Uuid,
    #[serde(rename = "number")]
    pub nummer: i64,
    /// The Buchung date (never decides the period).
    #[serde(rename = "date")]
    pub datum: NaiveDate,
    pub text: String,
    pub pos: i32,
    pub konto: String,
    #[serde(
        rename = "side",
        serialize_with = "decuma_core::side::serialize",
        deserialize_with = "decuma_core::side::deserialize"
    )]
    #[schemars(with = "decuma_core::side::Side")]
    pub seite: String,
    #[serde(rename = "amount")]
    pub betrag: Betrag,
    pub steuerschluessel: Option<String>,
    #[serde(rename = "role")]
    pub rolle: Option<String>,
    pub meldedatum: Option<NaiveDate>,
    pub betrieb_id: Uuid,
    pub beleg_ids: Vec<Uuid>,
    /// Posted at payment (Books 2, Istversteuerung).
    pub bei_zahlung: bool,
    /// The rate of the key, from the Steuerschlüssel version the line stores.
    #[serde(skip)]
    pub satz: Option<Betrag>,
    /// Under Istversteuerung this key's tax arises at payment (§ 13 Abs. 1 Nr. 1 Buchst. b UStG):
    /// own turnover whose tax the Unternehmer owes.
    #[serde(skip)]
    pub ist_bei_zahlung: bool,
    /// Istversteuerung on the line's Soll deciding day (for a line posted at payment: the day of
    /// the Rechnung it settles). A transmitted period keeps the Besteuerungsart it was sent with.
    #[serde(skip)]
    pub ist: bool,
    /// The line belongs to a write-off for uncollectability (a Forderungsausfall, or the debtor's
    /// correction of the Vorsteuer), not to its later reversal.
    #[serde(skip)]
    pub uneinbringlich: bool,
}

/// What a computation needs besides the lines.
pub struct Eingabe<'a> {
    pub von: NaiveDate,
    pub bis: NaiveDate,
    pub zeilen: &'a [Line],
    /// The day of a change from the Kleinunternehmer status to regular taxation in this period
    /// (by the limit or the Verzicht), for Kennzahl 70.
    pub datum_wechsel: Option<NaiveDate>,
    /// A Berichtigung (version > 1): Kennzahl 10 is 1.
    pub berichtigt: bool,
    /// The Sondervorauszahlung this Meldung deducts.
    pub sondervorauszahlung: Option<Betrag>,
    /// The language of the texts of the checks.
    pub sprache: Sprache,
    /// Values of fields with `quelle_wert = "eingabe"`, by field key (absent: zero).
    pub eingaben: BTreeMap<String, Betrag>,
}

/// The value of one field: exact sum and reported value, with the lines behind it (index into
/// the lines and the signed amount as it enters).
#[derive(Clone, Debug)]
pub struct Wert {
    pub feld: Feld,
    pub exakt: Betrag,
    pub gemeldet: Betrag,
    pub beitraege: Vec<(usize, Betrag)>,
    /// A field of einheit `datum` (Kennzahl 70): the day; `gemeldet` is 1 when set.
    pub datum: Option<NaiveDate>,
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
#[schemars(rename = "FormularPruefung")]
pub struct Pruefung {
    pub code: String,
    pub kennzahl: Option<String>,
    pub ok: bool,
    pub text: String,
    /// The payment provider the check is about.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub payment_provider: Option<CheckProvider>,
    /// The advance received as a Kleinunternehmer the check is about.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ku_advance: Option<decuma_buchhaltung::ku_advance::KuAdvance>,
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct CheckProvider {
    pub payment_provider_id: Uuid,
    pub name: String,
}

#[derive(Clone)]
pub struct Ergebnis {
    pub werte: Vec<Wert>,
    pub pruefungen: Vec<Pruefung>,
}

impl Ergebnis {
    pub fn wert(&self, schluessel: &str) -> Option<&Wert> {
        self.werte.iter().find(|w| w.feld.schluessel == schluessel)
    }
}

pub(crate) fn zaehlt(z: &Line, a: &Auswahl, e: &Eingabe) -> bool {
    z.steuerschluessel.as_ref().is_some_and(|k| a.schluessel.contains(k))
        && z.rolle.as_deref() == Some(a.rolle.as_str())
        && z.meldedatum.is_some_and(|d| d >= e.von && d <= e.bis)
        && (!a.uneinbringlich || z.uneinbringlich)
        // Own output tax whose Soll deciding day lies under Ist counts by the lines Books 2 posts at
        // payment, under Soll by the Rechnung (ADR 0028); every other key never by a payment line.
        // Nachsteuer is due on the day of the supply under both.
        && if z.ist_bei_zahlung && z.rolle.as_deref() != Some("nachsteuer") { z.bei_zahlung == z.ist } else { !z.bei_zahlung }
}

pub(crate) fn vorzeichen(z: &Line, a: &Auswahl) -> Betrag {
    if z.seite == a.plus { z.betrag } else { -z.betrag }
}

fn euro(x: Betrag, regel: &str) -> Betrag {
    let s = if regel == "abschneiden" {
        RoundingStrategy::ToZero
    } else {
        RoundingStrategy::MidpointAwayFromZero
    };
    x.round_dp_with_strategy(0, s)
}

/// A Kennzahl whose declared tax differs from the sum of its booked tax lines.
#[derive(Clone, Debug, PartialEq, Serialize, schemars::JsonSchema)]
pub struct TaxBySum {
    pub kennzahl: String,
    pub booked: Betrag,
    pub declared: Betrag,
    pub difference: Betrag,
}

/// Tax the recipient owes and its Vorsteuer are declared from the sum of the bases per rate, the
/// Buchungen carry the tax of each Beleg: the difference is shown with its reason, nothing is booked
/// or corrected for it (kb umsatzsteuer/rundung-und-berechnung-voranmeldung.md, "Folgen für die
/// Software"; § 16 Abs. 1 Satz 3, § 18 Abs. 1 Satz 3 UStG; catalog ustva-rund-008).
pub fn tax_by_sum(e: &Ergebnis) -> Vec<TaxBySum> {
    e.werte
        .iter()
        .filter(|w| w.exakt != w.gemeldet)
        .filter_map(|w| Some((w.feld.kennzahl.as_deref()?, w)))
        .filter(|(k, _)| ["47", "74", "85", "61", "67"].contains(k))
        .map(|(k, w)| TaxBySum {
            kennzahl: k.into(),
            booked: w.exakt,
            declared: w.gemeldet,
            difference: w.gemeldet - w.exakt,
        })
        .collect()
}

/// Kennzahl 61 without an acquisition in Kennzahl 89, 93 or 95 of the same period: the Meldung is
/// computed and warns, never refused; the interface's rule `UstVA_Kz61_ohne_Kz89_Kz93_Kz95` is a
/// Hinweis (kb umsatzsteuer/rundung-und-berechnung-voranmeldung.md, "Elektronischer Datensatz und
/// Prüfungen der Schnittstelle"; case ustva-ig-erwerb-007).
pub fn kz61_ohne_erwerb(e: &Ergebnis) -> bool {
    let w = |k: &str| e.wert(k).map_or(Betrag::ZERO, |w| w.gemeldet);
    !w("61").is_zero() && ["89", "93", "95"].iter().all(|k| w(k).is_zero())
}

/// Kennzahl 38 of the Antrag USt 1 H: one eleventh of the base, the sum of Kennzahl 83 of the
/// previous year plus the Sondervorauszahlung deducted in its Kennzahl 39 (§ 47 Abs. 1 Satz 2
/// UStDV), 0 when the base is a surplus (Anleitung USt 5 E 2026), in full euros by the parameter
/// `sondervorauszahlung_rundung` (kb umsatzsteuer/dauerfristverlaengerung.md, "Folgen für die
/// Software"). The amount is stored when recorded; Kennzahl 39 deducts the stored amount.
pub fn sondervorauszahlung(d: &Definition, bemessungsgrundlage: Betrag) -> Betrag {
    volle_euro(d, bemessungsgrundlage / Betrag::from(11))
}

/// The warning of a Sondervorauszahlung deducted in Kennzahl 39 of `zeitraum` (its first day) that
/// is declared but not paid: Kennzahl 39 takes the festgesetzte amount all the same (§ 48 Abs. 4
/// Satz 1 UStDV, Abschnitt 18.4 Abs. 5 Satz 1 UStAE; kb umsatzsteuer/dauerfristverlaengerung.md,
/// "Folgen für die Software"), and the unpaid amount stays due beside the Vorauszahlung of that
/// period. None when it is paid. (en, de)
pub fn sondervorauszahlung_unbezahlt(betrag: Betrag, gezahlt: bool, zeitraum: NaiveDate) -> Option<(String, String)> {
    (!gezahlt && !betrag.is_zero()).then(|| {
        (
            format!(
                "The Sondervorauszahlung of {} is declared but not paid; it stays due beside the Vorauszahlung for {}.",
                Sprache::En.eur(betrag),
                Sprache::En.monat(zeitraum)
            ),
            format!(
                "Die Sondervorauszahlung von {} ist angemeldet, aber nicht gezahlt; sie bleibt neben der Vorauszahlung für {} fällig.",
                Sprache::De.eur(betrag),
                Sprache::De.monat(zeitraum).split(' ').next().unwrap_or_default()
            ),
        )
    })
}

/// Full euros by `sondervorauszahlung_rundung`, 0 for a surplus.
fn volle_euro(d: &Definition, x: Betrag) -> Betrag {
    let s = if d.param("sondervorauszahlung_rundung") == Ok("abgerundet") {
        RoundingStrategy::ToZero
    } else {
        RoundingStrategy::MidpointAwayFromZero
    };
    x.max(Betrag::ZERO).round_dp_with_strategy(0, s)
}

/// The base of Kennzahl 38 by § 47 UStDV (kb umsatzsteuer/dauerfristverlaengerung.md, "Höhe der
/// Sondervorauszahlung" and "Beispiele für Neugründungen").
#[derive(Clone, Copy, Debug)]
pub enum SvzGrundlage {
    /// The whole previous year: Kennzahl 83 plus Kennzahl 39 of its Voranmeldungen (Abs. 1).
    Vorjahr(Betrag),
    /// Activity in part of the previous year (Abs. 2): its sum over the started months, converted
    /// to a year.
    TeilDesVorjahres { summe: Betrag, monate: u32 },
    /// Beginning in the current year (Abs. 3 with the Anleitung USt 5 E 2026): the person's
    /// estimate over the months with an expected Vorauszahlung, the average month.
    LaufendesJahr { erwartet: Betrag, monate: u32 },
}

/// Kennzahl 38 with the steps behind it.
#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct Svz {
    pub kz38: Betrag,
    /// The base of the eleventh (Abs. 1 and 2); none for an estimate of the current year.
    pub bemessungsgrundlage: Option<Betrag>,
    pub monate: Option<u32>,
    /// The average month of an estimate (Abs. 3).
    pub durchschnitt_je_monat: Option<Betrag>,
    /// The amount rests on the person's estimate; the explanation to the Finanzamt is due.
    pub schaetzung: bool,
}

pub fn sondervorauszahlung_aus(d: &Definition, g: SvzGrundlage) -> Svz {
    match g {
        SvzGrundlage::Vorjahr(b) => Svz {
            kz38: sondervorauszahlung(d, b),
            bemessungsgrundlage: Some(b),
            monate: None,
            durchschnitt_je_monat: None,
            schaetzung: false,
        },
        SvzGrundlage::TeilDesVorjahres { summe, monate } => {
            let jahr = summe / Betrag::from(monate.max(1)) * Betrag::from(12);
            Svz {
                kz38: sondervorauszahlung(d, jahr),
                bemessungsgrundlage: Some(jahr),
                monate: Some(monate),
                durchschnitt_je_monat: None,
                schaetzung: false,
            }
        }
        SvzGrundlage::LaufendesJahr { erwartet, monate } => {
            let schnitt = erwartet / Betrag::from(monate.max(1));
            Svz {
                kz38: volle_euro(d, schnitt),
                bemessungsgrundlage: None,
                monate: Some(monate),
                durchschnitt_je_monat: Some(schnitt),
                schaetzung: true,
            }
        }
    }
}

fn cent(x: Betrag) -> Betrag {
    x.round_dp_with_strategy(2, RoundingStrategy::MidpointAwayFromZero)
}

/// Computes every field of the definition in order; then runs the checks.
pub fn berechnen(d: &Definition, e: &Eingabe) -> Ergebnis {
    let bmg = d.param("bemessungsgrundlage").unwrap_or("kaufmaennisch");
    // exakte_summe: rate times the exact sum per rate; gerundete_bmg: rate times that sum in full
    // euros by `bemessungsgrundlage` (ADR 0039: a rounding parameter, on the reservation list).
    let gerundet = d.param("steuer_basis") == Ok("gerundete_bmg");
    let mut werte: Vec<Wert> = Vec::new();
    for f in &d.felder {
        let mut beitraege = Vec::new();
        for (i, z) in e.zeilen.iter().enumerate() {
            if let Some(a) = f.auswahl.iter().find(|a| zaehlt(z, a, e)) {
                beitraege.push((i, vorzeichen(z, a)));
            }
        }
        let summe: Betrag = beitraege.iter().map(|(_, b)| *b).sum();
        let get = |k: &str| {
            werte
                .iter()
                .find(|w| w.feld.schluessel == k)
                .map_or(Betrag::ZERO, |w| w.gemeldet)
        };
        let (exakt, gemeldet) = if let Some(basis) = &f.aus {
            // Rate times the sum of the Bemessungsgrundlage, per rate, by steuer_basis.
            let b = werte
                .iter()
                .find(|w| &w.feld.schluessel == basis)
                .expect("checked on load");
            let mut je_satz: BTreeMap<String, (Betrag, Betrag)> = BTreeMap::new();
            for (i, betrag) in &b.beitraege {
                let satz = e.zeilen[*i].satz.unwrap_or_default();
                je_satz
                    .entry(satz.normalize().to_string())
                    .or_insert((satz, Betrag::ZERO))
                    .1 += betrag;
            }
            let steuer = je_satz
                .values()
                .map(|(satz, s)| {
                    let s = if gerundet { euro(*s, bmg) } else { *s };
                    cent(s * *satz / Betrag::ONE_HUNDRED)
                })
                .sum();
            (summe, steuer)
        } else if !f.abzug_von.is_empty() {
            // Vorsteuer of § 13b and Erwerb is the declared tax itself, as far as deductible
            // (§ 15 Abs. 1 Satz 1 Nr. 3, 4 UStG; Abschnitt 13b.15 Abs. 3 Satz 2, 15.10 Abs. 2 UStAE;
            // kb rundung-und-berechnung-voranmeldung.md). Per named field, full deduction is proven
            // when the non-deductible lines of its keys in the period sum to zero (a Storno in the
            // same period cancels its original) and the booked Vorsteuer of its keys equals its
            // booked tax; then it is that field's declared tax. Otherwise the booked Vorsteuer of
            // its keys (rounding of a deductible part: not verified, the Meldung shows a Hinweis).
            let gemeldet = werte
                .iter()
                .filter(|g| f.abzug_von.contains(&g.feld.schluessel))
                .map(|g| {
                    let von_g = |z: &Line| {
                        z.steuerschluessel
                            .as_ref()
                            .is_some_and(|k| g.feld.auswahl.iter().any(|a| a.schluessel.contains(k)))
                    };
                    let vorsteuer: Betrag = beitraege
                        .iter()
                        .filter(|(i, _)| von_g(&e.zeilen[*i]))
                        .map(|(_, b)| *b)
                        .sum();
                    let nicht_abziehbar: Betrag = e
                        .zeilen
                        .iter()
                        .filter(|z| von_g(z))
                        .filter_map(|z| {
                            f.auswahl.iter().find_map(|a| {
                                let a = Auswahl {
                                    rolle: "nicht_abziehbar".into(),
                                    ..a.clone()
                                };
                                zaehlt(z, &a, e).then(|| vorzeichen(z, &a))
                            })
                        })
                        .sum();
                    if nicht_abziehbar.is_zero() && vorsteuer == g.exakt {
                        g.gemeldet
                    } else {
                        vorsteuer
                    }
                })
                .sum();
            (summe, gemeldet)
        } else if !f.plus.is_empty() {
            let s = f.plus.iter().map(|k| get(k)).sum::<Betrag>() - f.minus.iter().map(|k| get(k)).sum::<Betrag>();
            (s, s)
        } else {
            match f.quelle_wert.as_deref() {
                Some("berichtigte_anmeldung") => {
                    let v = if e.berichtigt { Betrag::ONE } else { Betrag::ZERO };
                    (v, v)
                }
                Some("sondervorauszahlung") => {
                    let v = e.sondervorauszahlung.unwrap_or_default();
                    (v, v)
                }
                Some("eingabe") => {
                    let v = e.eingaben.get(&f.schluessel).copied().unwrap_or_default();
                    (v, v)
                }
                Some("datum_wechsel") => {
                    let v = if e.datum_wechsel.is_some() {
                        Betrag::ONE
                    } else {
                        Betrag::ZERO
                    };
                    (v, v)
                }
                _ if f.einheit == "euro" => (summe, euro(summe, bmg)),
                _ => (summe, summe),
            }
        };
        werte.push(Wert {
            feld: f.clone(),
            exakt,
            gemeldet,
            beitraege,
            datum: e
                .datum_wechsel
                .filter(|_| f.quelle_wert.as_deref() == Some("datum_wechsel")),
        });
    }
    let mut pruefungen = Vec::new();
    for p in d.pruefungen.iter().filter(|p| p.code == "rueckfrage") {
        let n = e
            .zeilen
            .iter()
            .filter(|z| {
                z.steuerschluessel
                    .as_ref()
                    .is_some_and(|k| p.steuerschluessel.contains(k))
                    && z.meldedatum.is_some_and(|d| d >= e.von && d <= e.bis)
            })
            .count();
        if n > 0 {
            pruefungen.push(Pruefung {
                payment_provider: None,
                ku_advance: None,
                code: "rueckfrage".into(),
                kennzahl: None,
                ok: false,
                text: match e.sprache {
                    Sprache::De => format!(
                        "{n} Buchungszeile(n) brauchen eine Aufteilung, die ihr Steuerschlüssel nicht trägt ({}). Diese Erklärung kann Decuma deshalb noch nicht berechnen; gib sie von Hand ab und erfasse sie hier als extern abgegeben.",
                        p.fundstelle
                    ),
                    Sprache::En => format!(
                        "{n} Buchungszeile(n) need a split their Steuerschlüssel does not carry ({}). Decuma cannot compute this return yet; file it by hand and record it here as filed elsewhere.",
                        p.fundstelle
                    ),
                },
            });
        }
    }
    for p in &d.pruefungen {
        for k in &p.felder {
            let w = werte.iter().find(|w| &w.feld.schluessel == k).expect("checked on load");
            let ok = p.code != "vorzeichen" || w.gemeldet >= Betrag::ZERO;
            pruefungen.push(Pruefung {
                payment_provider: None,
                ku_advance: None,
                code: p.code.clone(),
                kennzahl: w.feld.kennzahl.clone(),
                ok,
                text: match (ok, e.sprache) {
                    (true, Sprache::De) => format!("{}: in Ordnung ({})", w.feld.bezeichnung, p.fundstelle),
                    (true, Sprache::En) => format!("{}: fine ({})", w.feld.bezeichnung, p.fundstelle),
                    (false, Sprache::De) => {
                        format!("{}: darf nicht negativ sein ({})", w.feld.bezeichnung, p.fundstelle)
                    }
                    (false, Sprache::En) => format!("{}: must not be negative ({})", w.feld.bezeichnung, p.fundstelle),
                },
            });
        }
    }
    // Lines of a key whose Meldezeitraum no source settles carry no deciding day; posted in this
    // period, they block it rather than being left out silently. The tax of an unpaid Rechnung
    // under Ist (on „Umsatzsteuer nicht fällig“) has none on purpose: it is in no period.
    for f in &d.felder {
        let offen = e
            .zeilen
            .iter()
            .filter(|z| {
                z.meldedatum.is_none()
                    && !(z.ist && z.ist_bei_zahlung && !z.bei_zahlung)
                    && z.datum >= e.von
                    && z.datum <= e.bis
                    && f.auswahl.iter().any(|a| {
                        z.steuerschluessel.as_ref().is_some_and(|k| a.schluessel.contains(k))
                            && z.rolle.as_deref() == Some(a.rolle.as_str())
                    })
            })
            .count();
        if offen > 0 {
            pruefungen.push(Pruefung {
                payment_provider: None,
                ku_advance: None,
                code: "zeitraum_offen".into(),
                kennzahl: f.kennzahl.clone(),
                ok: false,
                text: {
                    let k = f.kennzahl.as_deref().unwrap_or(&f.schluessel);
                    match e.sprache {
                        Sprache::De => format!(
                            "Kennzahl {k}: {offen} Buchungszeile(n) in diesem Zeitraum, für die Decuma den Voranmeldungszeitraum nicht bestimmt; deshalb ist hier keine Freigabe möglich. Gib diese Meldung von Hand in Mein ELSTER ab und erfasse sie hier als extern abgegeben."
                        ),
                        Sprache::En => format!(
                            "Kennzahl {k}: {offen} Buchungszeile(n) in this period for which Decuma does not determine the Voranmeldungszeitraum, so no Freigabe is possible here. File this Meldung by hand in Mein ELSTER and record it here as filed elsewhere."
                        ),
                    }
                },
            });
        }
    }
    Ergebnis { werte, pruefungen }
}

/// The date of Kennzahl 70 for the period `von..=bis`, given the first change from the
/// Kleinunternehmer status (by the limit or the Verzicht) of that calendar year: the period that
/// contains it carries it; a later period of the year only when the setting
/// `kz70_folgemeldungen` says `wiederholen` (kb kleinunternehmer-19-ustg.md, "Folgen für die
/// Software" Nr. 6: a setting, never a block).
pub fn kz70(d: &Definition, von: NaiveDate, bis: NaiveDate, wechsel: Option<NaiveDate>) -> Option<NaiveDate> {
    let w = wechsel.filter(|w| *w <= bis && w.year() == von.year())?;
    (w >= von || d.param("kz70_folgemeldungen") == Ok("wiederholen")).then_some(w)
}

/// Kennzahl 70 after a change by the limit whose crossing turnover was performed on another day
/// than its Entgelt was received: whether the "Datum des Umsatzes" is the one or the other no source
/// settles (kb kleinunternehmer-19-ustg.md, open point); it is gated (ADR 0039).
pub fn kz70_datum_offen(sp: Sprache, leistung: NaiveDate, erhalten: NaiveDate) -> Pruefung {
    let (l, e) = (leistung.format("%d.%m.%Y"), erhalten.format("%d.%m.%Y"));
    Pruefung {
        payment_provider: None,
        ku_advance: None,
        code: "kz70_datum".into(),
        kennzahl: Some("70".into()),
        ok: false,
        text: match sp {
            Sprache::De => format!(
                "Der Umsatz, mit dem du die Kleinunternehmergrenze überschritten hast, wurde am {l} ausgeführt und am {e} vereinnahmt. Welches Datum in Kennzahl 70 gehört, bestimmt Decuma nicht; deshalb ist hier keine Freigabe möglich. Gib diese Meldung von Hand in Mein ELSTER ab und erfasse sie hier als extern abgegeben."
            ),
            Sprache::En => format!(
                "The turnover that crossed the Kleinunternehmer limit was performed on {l} and received on {e}. Which date belongs in Kennzahl 70 Decuma does not determine, so no Freigabe is possible here. File this Meldung by hand in Mein ELSTER and record it here as filed elsewhere."
            ),
        },
    }
}

/// An overpayment of a Forderung received in the period on a line without own tax: the period of
/// the excess the sources leave open (kb steuerschluessel-und-kennzahlen.md, Meldezeitraum je
/// Kennzahl); until the person decides, the period is blocked (ADR 0039). The excess of own tax is
/// computed (Books 2, `zahlung::Zaehlt::Mehrbetrag`) and blocks nothing.
pub fn ueberzahlung_offen(sp: Sprache, datum: NaiveDate, mehr: Betrag) -> Pruefung {
    let d = datum.format("%d.%m.%Y");
    Pruefung {
        payment_provider: None,
        ku_advance: None,
        code: "ueberzahlung".into(),
        kennzahl: None,
        ok: false,
        text: match sp {
            Sprache::De => format!(
                "Am {d} ging {} mehr ein als offen war. Entscheide in der Rückfrage im Eingang, ob der Mehrbetrag erstattet oder verrechnet wird; bis dahin ist keine Freigabe möglich.",
                Sprache::De.eur(mehr)
            ),
            Sprache::En => format!(
                "On {d}, {mehr} more than open was received. Decide in the Rückfrage in the Eingang whether the excess is paid back or set off; until then no Freigabe is possible."
            ),
        },
    }
}

/// A payout of a payment provider whose payments may belong to the period: the
/// contract is open, or the day each payment arrived at the provider is missing (kb
/// umsatzsteuer/soll-und-istversteuerung.md, "Vereinnahmung über Zahlungsdienstleister und
/// Marktplätze", Regel 4; catalog ustva-ist-013).
pub fn payout_open(sp: Sprache, credit: NaiveDate, contract_known: bool, id: Uuid, name: &str) -> Pruefung {
    let d = credit.format("%d.%m.%Y");
    let (code, text) = if contract_known {
        (
            "payout_receipt_day",
            match sp {
                Sprache::De => format!(
                    "Bei der Auszahlung von {name} vom {d} fehlt der Tag, an dem die Zahlungen dort eingegangen sind. Ordne sie mit diesem Tag zu; bis dahin ist keine Freigabe möglich. Die Frist läuft weiter: Lässt sich der Tag nicht klären, gib ihn vor dem Fristtag nach bestem Wissen an."
                ),
                Sprache::En => format!(
                    "The payout of {name} of {d} lacks the day its payments arrived there. Link it with that day (bank_transaction.assign, customer_paid_on); until then no Freigabe is possible. The Frist keeps running: if the day cannot be found out, give it before then to the best of your knowledge."
                ),
            },
        )
    } else {
        (
            CONTRACT_OPEN,
            match sp {
                Sprache::De => format!(
                    "Für die Auszahlung vom {d} ist offen, was der Vertrag mit {name} sagt. Davon hängt der Zeitraum ab. Beantworte die Frage zum Vertrag; bis dahin ist keine Freigabe möglich."
                ),
                Sprache::En => format!(
                    "For the payout of {d}, what the contract with {name} says is open; it decides the period. A person answers it (payment_provider.set_contract); until then no Freigabe is possible."
                ),
            },
        )
    };
    Pruefung {
        payment_provider: Some(CheckProvider {
            payment_provider_id: id,
            name: name.into(),
        }),
        ku_advance: None,
        code: code.into(),
        kennzahl: None,
        ok: false,
        text,
    }
}

/// Payouts of a payment provider under Sollversteuerung that may hold payments before the supply, while nobody
/// said whether customers pay there before it (Regel 11): one check per provider.
pub fn before_supply_open(sp: Sprache, id: Uuid, name: &str) -> Pruefung {
    Pruefung {
        payment_provider: Some(CheckProvider {
            payment_provider_id: id,
            name: name.into(),
        }),
        ku_advance: None,
        code: "payment_before_supply".into(),
        kennzahl: None,
        ok: false,
        text: match sp {
            Sprache::De => format!(
                "Zahlen Kunden über {name} manchmal, bevor du geleistet hast? Solche Zahlungen zählen an dem Tag, an dem sie dort eingehen, und können in diesen Zeitraum gehören. Antworte vor dem Fristtag; bis dahin ist keine Freigabe möglich."
            ),
            Sprache::En => format!(
                "Do customers sometimes pay through {name} before you have supplied? Such payments count on the day they arrive there and may belong to this period. A person answers before the Frist (payment_provider.set_facts, never_before_supply); until then no Freigabe is possible."
            ),
        },
    }
}

/// Payouts not linked that may pay a supply under Istversteuerung nobody recorded (Regel 11, catalog ustva-ist-019):
/// one check per provider, released by a person's confirmation.
pub fn ist_supplies_unconfirmed(sp: Sprache, id: Uuid, name: &str, last: NaiveDate) -> Pruefung {
    let d = last.format("%d.%m.%Y");
    Pruefung {
        payment_provider: Some(CheckProvider {
            payment_provider_id: id,
            name: name.into(),
        }),
        ku_advance: None,
        code: "ist_supplies_unconfirmed".into(),
        kennzahl: None,
        ok: false,
        text: match sp {
            Sprache::De => format!(
                "Eine nicht zugeordnete Auszahlung von {name} kann eine Leistung aus der Zeit der Istversteuerung (bis {d}) bezahlen, die noch nicht erfasst ist. Ordne sie zu, oder bestätige, dass alle Leistungen bis dahin erfasst sind; bis dahin ist keine Freigabe möglich."
            ),
            Sprache::En => format!(
                "A payout of {name} that is not linked may pay a supply of the time under Istversteuerung (until {last}) that is not recorded. Link it, or a person confirms that every supply until then is recorded (payment_provider.set_facts, ist_supplies_recorded); until then no Freigabe is possible."
            ),
        },
    }
}

/// An advance received as a Kleinunternehmer that a person has to act on before this period (kb
/// kleinunternehmer-19-ustg.md, "Anzahlung vor dem Übergang zur Regelbesteuerung"; catalog ustva-ku-025).
pub fn ku_advance_open(sp: Sprache, a: &decuma_buchhaltung::ku_advance::KuAdvance) -> Pruefung {
    use decuma_buchhaltung::ku_advance::{AdvanceState, Counts};
    let taxable = a.answers.contains(&Counts::NotTaxable);
    let what = match sp {
        Sprache::De => format!(
            "Anzahlung vom {} über {}, erhalten als Kleinunternehmer:",
            sp.tag(a.paid_on),
            sp.eur(a.amount)
        ),
        Sprache::En => format!(
            "Advance of {} over {}, received as a Kleinunternehmer:",
            a.paid_on, a.amount
        ),
    };
    let (de, en) = match a.state {
        AdvanceState::InvoiceToCorrect => (
            "Die Leistung ist steuerpflichtig, die Rechnung steht noch als Kleinunternehmer-Umsatz. Berichtige sie und erfasse die Zahlung zur neuen Rechnung.",
            "The supply is taxed, the invoice still stands as turnover of a Kleinunternehmer. Correct it and record the payment for the new invoice.",
        ),
        AdvanceState::PaymentToRebook => (
            "Die Zahlung wurde nach einem anderen Stand gebucht. Storniere ihre Buchung und erfasse sie mit ihrem Tag neu.",
            "The payment was booked by other facts. Reverse its Buchung (buchung.storno) and record it again with its day.",
        ),
        _ if taxable => (
            "Ob und in welchem Zeitraum sie zu versteuern ist, ist offen. Frag deine steuerliche Beratung oder das Finanzamt und gib die Antwort an.",
            "Whether and in which period it is taxed is open. Ask your tax adviser or the Finanzamt, then a person answers (kleinunternehmer.set_advance_period).",
        ),
        _ => (
            "In welchem Zeitraum sie zu versteuern ist, ist offen. Frag deine steuerliche Beratung oder das Finanzamt und gib die Antwort an.",
            "In which period it is taxed is open. Ask your tax adviser or the Finanzamt, then a person answers (kleinunternehmer.set_advance_period).",
        ),
    };
    Pruefung {
        payment_provider: None,
        ku_advance: Some(a.clone()),
        code: "ku_advance".into(),
        kennzahl: None,
        ok: false,
        text: match sp {
            Sprache::De => format!("{what} {de} Bis dahin ist keine Freigabe möglich."),
            Sprache::En => format!("{what} {en} Until then no Freigabe is possible."),
        },
    }
}

/// Nachsteuer in a period whose form carries no Kennzahl for it here.
/// A payment booked under Sollversteuerung for a supply under Istversteuerung since a later recorded change: its tax
/// is in no line until it is booked again.
pub fn paid_before_change(sp: Sprache, tag: NaiveDate) -> Pruefung {
    let d = tag.format("%d.%m.%Y");
    Pruefung {
        payment_provider: None,
        ku_advance: None,
        code: "paid_before_change".into(),
        kennzahl: Some("81".into()),
        ok: false,
        text: match sp {
            Sprache::De => format!(
                "Die Zahlung vom {d} wurde vor der Umstellung auf Istversteuerung erfasst und zählt jetzt am Tag der Zahlung. Storniere die Zahlung oder löse ihre Zuordnung und erfasse sie erneut."
            ),
            Sprache::En => format!(
                "The payment of {d} was recorded before the change to Istversteuerung and now counts on the day of payment. Take it back and record it again (buchung.storno or bank_transaction.unassign, then payment.record or bank_transaction.assign)."
            ),
        },
    }
}

pub fn nachsteuer_not_supported(sp: Sprache) -> Pruefung {
    Pruefung {
        payment_provider: None,
        ku_advance: None,
        code: "nachsteuer".into(),
        kennzahl: None,
        ok: false,
        text: sp
            .pick(
                "Nachsteuer for an advance received as a Kleinunternehmer is not computed for this year. File this Meldung by hand in Mein ELSTER and record it here as filed elsewhere.",
                "Nachsteuer für eine Anzahlung aus der Zeit als Kleinunternehmer wird für dieses Jahr nicht berechnet. Gib diese Meldung von Hand in Mein ELSTER ab und erfasse sie hier als extern abgegeben.",
            )
            .into(),
    }
}

/// Before each Voranmeldung under Istversteuerung with a payment provider: the provider's report of the
/// period, or a person's word that every customer payment of it is recorded (Regel 9).
pub fn provider_payments_unconfirmed(sp: Sprache, id: Uuid, name: &str) -> Pruefung {
    Pruefung {
        payment_provider: Some(CheckProvider {
            payment_provider_id: id,
            name: name.into(),
        }),
        ku_advance: None,
        code: "provider_payments_unconfirmed".into(),
        kennzahl: None,
        ok: false,
        text: match sp {
            Sprache::De => format!(
                "Sind alle Zahlungen deiner Kunden über {name} in diesem Zeitraum erfasst? Prüfe es am Bericht des Anbieters und bestätige es; bis dahin ist keine Freigabe möglich."
            ),
            Sprache::En => format!(
                "Are all customer payments through {name} of this period recorded? Check the provider's report and confirm it (payment_provider.confirm_payments, a person); until then no Freigabe is possible."
            ),
        },
    }
}

pub const CONTRACT_OPEN: &str = "payment_provider_contract";

/// The fee of a payment provider in another EU member state without a tax treatment, booked in the
/// period: tax-free (no entry) or § 13b UStG (Kennzahl 46, 47 and 67) is open until the person
/// classifies it (kb umsatzsteuer/saas-erloese-und-stripe.md, "Anwendung"; catalog
/// ustva-rc-zahlungsgebuehr-001). One check per Kennzahl it blocks; the others are computed.
pub fn gebuehr_offen(sp: Sprache, datum: NaiveDate, betrag: Betrag) -> Vec<Pruefung> {
    let d = datum.format("%d.%m.%Y");
    ["46", "47", "67"]
        .into_iter()
        .map(|kz| Pruefung {
            payment_provider: None,
            ku_advance: None,
            code: "provider_fee".into(),
            kennzahl: Some(kz.into()),
            ok: false,
            text: match sp {
                Sprache::De => format!(
                    "Kennzahl {kz}: Das Entgelt des Zahlungsdienstleisters vom {d} über {} ist noch nicht eingeordnet (steuerfrei oder Steuer nach § 13b UStG). Beantworte die Rückfrage im Eingang; bis dahin ist keine Freigabe möglich.",
                    Sprache::De.eur(betrag)
                ),
                Sprache::En => format!(
                    "Kennzahl {kz}: the payment provider's fee of {d} over {betrag} is not classified yet (tax-free or tax under § 13b UStG). Answer the question in the inbox (question.answer); until then no Freigabe is possible."
                ),
            },
        })
        .collect()
}

/// A reported value as a string of the Meldungsstand: full euros without decimals, cents with two.
pub fn text(w: &Wert) -> String {
    match w.feld.einheit.as_str() {
        "datum" => w.datum.map(|d| d.to_string()).unwrap_or_default(),
        "euro" | "angabe" => w.gemeldet.round_dp(0).normalize().to_string(),
        _ => {
            let mut v = w.gemeldet;
            v.rescale(2);
            v.to_string()
        }
    }
}

/// The values of the Meldungsstand: every field with a value, and the required ones always; a
/// field without a value stays empty, not 0. In a Berichtigung (`vorher`: the values of the
/// transmitted version it corrects) a Kennzahl reported before that falls to zero is sent as 0
/// (kb rundung-und-berechnung-voranmeldung.md, "Elektronischer Datensatz": a Nullwert only in a
/// Berichtigung). A Bemessungsgrundlage and its tax named by a check `paar` are entered together:
/// one with a value brings the other, with 0 (same section: "nur gemeinsam").
pub fn werte(d: &Definition, r: &Ergebnis, vorher: Option<&BTreeMap<String, String>>) -> BTreeMap<String, String> {
    let pflicht: BTreeSet<&str> = d
        .pruefungen
        .iter()
        .filter(|p| p.code == "pflicht")
        .flat_map(|p| p.felder.iter().map(String::as_str))
        .collect();
    let mut out: BTreeMap<String, String> = r
        .werte
        .iter()
        .filter(|w| {
            !w.gemeldet.is_zero()
                || pflicht.contains(w.feld.schluessel.as_str())
                || w.feld.kennzahl.is_some() && vorher.is_some_and(|v| v.contains_key(&w.feld.schluessel))
        })
        .map(|w| (w.feld.schluessel.clone(), text(w)))
        .collect();
    for p in d.pruefungen.iter().filter(|p| p.code == "paar") {
        if p.felder.iter().any(|f| out.contains_key(f)) {
            for w in r.werte.iter().filter(|w| p.felder.contains(&w.feld.schluessel)) {
                out.entry(w.feld.schluessel.clone()).or_insert_with(|| text(w));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn b(s: &str) -> Betrag {
        s.parse().unwrap()
    }
    fn d(s: &str) -> NaiveDate {
        s.parse().unwrap()
    }

    /// A synthetic definition: one Bemessungsgrundlage in full euros, its computed tax, a
    /// Vorsteuer and the result.
    fn synthetisch(rundung: &str) -> Definition {
        let toml = format!(
            r#"
art = "formulardefinition"
kennung = "beispiel"
gueltig_ab = 2026-01-01
[quelle]
url = "https://example.org/beispiel"
abgerufen_am = 2026-01-05
[verifikation]
quelle = false
zweite_ableitung = false
golden_tests = true
[[eintrag]]
schluessel = "bemessungsgrundlage"
typ = "parameter"
wert = "{rundung}"
verifiziert = false
fundstelle = "Beispiel"
hinweis = "Beispiel"
[[eintrag]]
schluessel = "steuer_basis"
typ = "parameter"
wert = "exakte_summe"
verifiziert = false
fundstelle = "Beispiel"
hinweis = "Beispiel"
[[eintrag]]
schluessel = "1"
typ = "feld"
kennzahl = "1"
zeile = 1
art = "bemessungsgrundlage"
einheit = "euro"
label = "b.1"
bezeichnung = "Umsatz"
fundstelle = "Beispiel"
auswahl = [{{ schluessel = ["A"], rolle = "basis", plus = "haben" }}]
[[eintrag]]
schluessel = "1.steuer"
typ = "feld"
zeile = 1
art = "steuer"
einheit = "cent"
label = "b.1s"
bezeichnung = "Steuer"
fundstelle = "Beispiel"
aus = "1"
auswahl = [{{ schluessel = ["A"], rolle = "steuer", plus = "haben" }}]
[[eintrag]]
schluessel = "2"
typ = "feld"
kennzahl = "2"
zeile = 2
art = "vorsteuer"
einheit = "cent"
label = "b.2"
bezeichnung = "Vorsteuer"
fundstelle = "Beispiel"
auswahl = [{{ schluessel = ["V"], rolle = "vorsteuer", plus = "soll" }}]
[[eintrag]]
schluessel = "9"
typ = "feld"
kennzahl = "9"
zeile = 9
art = "summe"
einheit = "cent"
label = "b.9"
bezeichnung = "Ergebnis"
fundstelle = "Beispiel"
plus = ["1.steuer"]
minus = ["2"]
[[eintrag]]
schluessel = "9.pflicht"
typ = "pruefung"
code = "pflicht"
felder = ["9"]
fundstelle = "Beispiel"
[[eintrag]]
schluessel = "vordruck"
typ = "vordruck"
fundstelle = "Beispiel"
kennzahlen = [{{ kennzahl = "1", zeilen = "1" }}, {{ kennzahl = "3", zeilen = "3", grund = "nicht belegt" }}]
"#
        );
        let datei = decuma_regelwerk::Datei {
            name: "beispiel.toml".into(),
            text: toml,
        };
        assert_eq!(
            decuma_regelwerk::pruefen(std::slice::from_ref(&datei)),
            Vec::<String>::new()
        );
        let (_, kennung, ab, inhalt) = decuma_regelwerk::inhalte(&[datei]).remove(0);
        Definition::aus_eintraegen(&kennung, ab, inhalt.as_array().unwrap()).unwrap()
    }

    fn zeile(n: i64, key: &str, rolle: &str, seite: &str, betrag: &str, meldedatum: Option<&str>, datum: &str) -> Line {
        Line {
            buchung_id: Uuid::from_u128(n as u128),
            nummer: n,
            datum: d(datum),
            text: format!("Buchung {n}"),
            pos: 1,
            konto: "0000".into(),
            seite: seite.into(),
            betrag: b(betrag),
            steuerschluessel: Some(key.into()),
            rolle: Some(rolle.into()),
            meldedatum: meldedatum.map(d),
            betrieb_id: Uuid::nil(),
            beleg_ids: vec![],
            bei_zahlung: false,
            satz: Some(b("19")),
            ist_bei_zahlung: key == "A",
            ist: false,
            uneinbringlich: false,
        }
    }

    fn eingabe(zeilen: &[Line]) -> Eingabe<'_> {
        Eingabe {
            von: d("2026-03-01"),
            bis: d("2026-03-31"),
            zeilen,
            datum_wechsel: None,
            berichtigt: false,
            sondervorauszahlung: None,
            sprache: Sprache::De,
            eingaben: Default::default(),
        }
    }

    /// Acceptance: the expected values and, per value, exactly the expected lines; a line whose
    /// deciding day lies in the next period is absent although its Buchung date lies in this one.
    /// (Vorschläge and Entwürfe are not Buchungszeilen and cannot reach the engine; the database
    /// test shows it on the Journal.)
    #[test]
    fn values_and_the_lines_behind_them() {
        let z = vec![
            zeile(1, "A", "basis", "haben", "333.33", Some("2026-03-05"), "2026-03-05"),
            zeile(1, "A", "steuer", "haben", "63.33", Some("2026-03-05"), "2026-03-05"),
            zeile(2, "A", "basis", "haben", "333.33", Some("2026-03-10"), "2026-03-10"),
            zeile(2, "A", "steuer", "haben", "63.33", Some("2026-03-10"), "2026-03-10"),
            zeile(3, "A", "basis", "haben", "333.33", Some("2026-03-20"), "2026-03-20"),
            zeile(3, "A", "steuer", "haben", "63.33", Some("2026-03-20"), "2026-03-20"),
            // Storno of a revenue line: the other side, minus.
            zeile(4, "A", "basis", "soll", "100.00", Some("2026-03-21"), "2026-03-25"),
            zeile(4, "A", "steuer", "soll", "19.00", Some("2026-03-21"), "2026-03-25"),
            // Vorsteuer.
            zeile(5, "V", "vorsteuer", "soll", "10.00", Some("2026-03-15"), "2026-03-15"),
            // Booked in March, deciding day in April.
            zeile(6, "V", "vorsteuer", "soll", "50.00", Some("2026-04-02"), "2026-03-30"),
        ];
        let def = synthetisch("kaufmaennisch");
        let r = berechnen(&def, &eingabe(&z));
        let w = |k| r.wert(k).unwrap();
        assert_eq!((w("1").exakt, w("1").gemeldet), (b("899.99"), b("900")));
        // 899.99 x 19 % = 170.9981: the tax of the exact sum (Größe 2), not the booked 170.99.
        assert_eq!(
            (w("1.steuer").exakt, w("1.steuer").gemeldet),
            (b("170.99"), b("171.00"))
        );
        assert_eq!(w("2").gemeldet, b("10.00"));
        assert_eq!(w("9").gemeldet, b("161.00"));
        let zeilen = |k| {
            w(k).beitraege
                .iter()
                .map(|(i, x)| (z[*i].nummer, *x))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            zeilen("1"),
            [(1, b("333.33")), (2, b("333.33")), (3, b("333.33")), (4, b("-100.00"))]
        );
        assert_eq!(zeilen("2"), [(5, b("10.00"))], "line 6 belongs to April");
        assert_eq!(
            werte(&def, &r, None),
            BTreeMap::from([
                ("1".into(), "900".into()),
                ("1.steuer".into(), "171.00".into()),
                ("2".into(), "10.00".into()),
                ("9".into(), "161.00".into()),
            ])
        );
        assert!(r.pruefungen.iter().all(|p| p.ok));
        assert_eq!(def.nicht_unterstuetzt().len(), 1);

        // Changing the rounding parameter changes the reported value, not the exact sum.
        let ab = berechnen(&synthetisch("abschneiden"), &eingabe(&z[..2]));
        let ka = berechnen(&def, &eingabe(&z[..2]));
        assert_eq!(ab.wert("1").unwrap().exakt, ka.wert("1").unwrap().exakt);
        assert_eq!(
            (ab.wert("1").unwrap().gemeldet, ka.wert("1").unwrap().gemeldet),
            (b("333"), b("333"))
        );
        let halb = [zeile(
            1,
            "A",
            "basis",
            "haben",
            "100.50",
            Some("2026-03-05"),
            "2026-03-05",
        )];
        assert_eq!(berechnen(&def, &eingabe(&halb)).wert("1").unwrap().gemeldet, b("101"));
        assert_eq!(
            berechnen(&synthetisch("abschneiden"), &eingabe(&halb))
                .wert("1")
                .unwrap()
                .gemeldet,
            b("100")
        );

        // steuer_basis gerundete_bmg: 19 % of the reported 900, not of 899.99.
        let mut rund = def.clone();
        rund.parameter
            .iter_mut()
            .find(|p| p.schluessel == "steuer_basis")
            .unwrap()
            .wert = "gerundete_bmg".into();
        assert_eq!(
            berechnen(&rund, &eingabe(&z)).wert("1.steuer").unwrap().gemeldet,
            b("171.00")
        );
        assert_eq!(
            berechnen(&rund, &eingabe(&z[..2])).wert("1.steuer").unwrap().gemeldet,
            b("63.27")
        );

        // Istversteuerung (on the line's Soll deciding day): own output tax counts by the lines
        // posted at payment (Books 2), never by the Rechnung; under Soll the reverse.
        let ist: Vec<Line> = z
            .iter()
            .cloned()
            .map(|mut x| {
                x.ist = true;
                x
            })
            .collect();
        assert_eq!(berechnen(&def, &eingabe(&ist)).wert("1").unwrap().exakt, Betrag::ZERO);
        let mut bezahlt = ist[0].clone();
        bezahlt.bei_zahlung = true;
        assert_eq!(
            berechnen(&def, &eingabe(&[bezahlt.clone()])).wert("1").unwrap().exakt,
            b("333.33")
        );
        bezahlt.ist = false;
        assert_eq!(
            berechnen(&def, &eingabe(&[bezahlt])).wert("1").unwrap().exakt,
            Betrag::ZERO
        );

        // A key without a deciding day, booked in the period, fails a check naming the Kennzahl.
        let offen = [zeile(7, "A", "basis", "haben", "10.00", None, "2026-03-07")];
        let r = berechnen(&def, &eingabe(&offen));
        let p = r.pruefungen.iter().find(|p| !p.ok).unwrap();
        assert_eq!((p.code.as_str(), p.kennzahl.as_deref()), ("zeitraum_offen", Some("1")));
    }

    /// The rule data of 2027 are their own version and equal those of 2026 with its Nachträge in every
    /// field, line, selection, check and Kennzahl of the form; only the sources and the release day
    /// differ (kb umsatzsteuer/ustva-2027-vordruck.md, "Unterschiede 2026 zu 2027": none of them is a
    /// field this definition computes). The release day is 01.02.2027 (same document, "Regel für das
    /// Programm" Nr. 2).
    #[test]
    fn form_year_2027_equals_2026_but_sources_and_release() {
        let alle = decuma_regelwerk::inhalte(&decuma_regelwerk::eingebaut());
        let jahr = |y: i32| {
            let v = alle
                .iter()
                .find(|v| v.0 == decuma_regelwerk::Art::Formulardefinition && v.1 == "ustva" && v.2.year() == y)
                .unwrap_or_else(|| panic!("ustva {y}"));
            let def = Definition::aus_eintraegen(&v.1, v.2, v.3.as_array().unwrap()).unwrap();
            let eintraege: Vec<Value> =
                v.3.as_array()
                    .unwrap()
                    .iter()
                    .filter(|e| e["schluessel"] != "freigabe_ab")
                    .map(|e| {
                        let mut e = e.clone();
                        let o = e.as_object_mut().unwrap();
                        for k in ["fundstelle", "quelle", "norm"] {
                            o.remove(k);
                        }
                        for k in o
                            .get_mut("kennzahlen")
                            .and_then(Value::as_array_mut)
                            .into_iter()
                            .flatten()
                        {
                            k.as_object_mut().unwrap().remove("grund");
                        }
                        e
                    })
                    .collect();
            (def.freigabe_ab(), eintraege)
        };
        let (frei26, a) = jahr(2026);
        let (frei27, b) = jahr(2027);
        assert_eq!(a, b);
        assert_eq!((frei26, frei27), (None, Some(d("2027-02-01"))));
    }
}
