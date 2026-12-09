//! One payroll month of a Betrieb, pure: per person gross to net, the Beitragsnachweis per
//! Einzugsstelle, the Kennzahlen of the Lohnsteuer-Anmeldung, the Buchungssätze by function
//! (kb lohn/beispiel-muster-gmbh-lohn-2026.md, steps 1 to 6) and what is due to whom.

use std::collections::BTreeMap;

use chrono::NaiveDate;
use decuma_commands::{Code, Error};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

use crate::lohnsteuer::{self, Merkmale};
use crate::sv::{self, Krankenversicherung};
use crate::werte::{OpenPart, Werte, teil};

// Internal: the functions as the kb names them; rule data `regelwerk/lohn-konten-*.toml`.
/// The account of a Buchungssatz by its function; the Konto comes from the Kategorie of the
/// Kontenrahmen.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Funktion {
    Gehaelter,
    Geschaeftsfuehrergehalt,
    GesetzlicheSozialeAufwendungen,
    VerbindlichkeitenLohnsteuer,
    VerbindlichkeitenSozialeSicherheit,
    VerbindlichkeitenLohnGehalt,
    LoehneGeringfuegig,
    PauschsteuerGeringfuegig,
    SozialeAbgabenGeringfuegig,
    Bank,
}

impl Funktion {
    pub fn name(self) -> &'static str {
        match self {
            Funktion::Gehaelter => "Gehälter",
            Funktion::Geschaeftsfuehrergehalt => "Geschäftsführergehalt",
            Funktion::GesetzlicheSozialeAufwendungen => "Gesetzliche soziale Aufwendungen",
            Funktion::VerbindlichkeitenLohnsteuer => "Verbindlichkeiten aus Lohnsteuer und Kirchensteuer",
            Funktion::VerbindlichkeitenSozialeSicherheit => "Verbindlichkeiten im Rahmen der sozialen Sicherheit",
            Funktion::VerbindlichkeitenLohnGehalt => "Verbindlichkeiten aus Lohn und Gehalt",
            Funktion::LoehneGeringfuegig => "Löhne für geringfügig Beschäftigte",
            Funktion::PauschsteuerGeringfuegig => "Pauschale Lohnsteuer für geringfügig Beschäftigte (Aufwand)",
            Funktion::SozialeAbgabenGeringfuegig => "Soziale Abgaben für geringfügig Beschäftigte",
            Funktion::Bank => "Bank",
        }
    }
    pub fn kategorie(self) -> &'static str {
        match self {
            Funktion::Gehaelter => "lohn.gehaelter",
            Funktion::Geschaeftsfuehrergehalt => "lohn.geschaeftsfuehrergehalt",
            Funktion::GesetzlicheSozialeAufwendungen => "lohn.soziale_aufwendungen",
            Funktion::VerbindlichkeitenLohnsteuer => "lohn.verbindlichkeiten_lohnsteuer",
            Funktion::VerbindlichkeitenSozialeSicherheit => "lohn.verbindlichkeiten_soziale_sicherheit",
            Funktion::VerbindlichkeitenLohnGehalt => "lohn.verbindlichkeiten_lohn_gehalt",
            Funktion::LoehneGeringfuegig => "lohn.loehne_geringfuegig",
            Funktion::PauschsteuerGeringfuegig => "lohn.pauschsteuer_geringfuegig",
            Funktion::SozialeAbgabenGeringfuegig => "lohn.soziale_abgaben_geringfuegig",
            Funktion::Bank => "bank",
        }
    }
}

/// One line of a Buchungssatz: Soll or Haben of one Funktion.
#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
#[schemars(rename = "MonatZeile")]
pub struct Line {
    pub nr: u32,
    pub soll: bool,
    pub funktion: Funktion,
    #[serde(rename = "amount")]
    pub betrag: Decimal,
    pub text: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[schemars(rename = "MonatArt")]
#[serde(rename_all = "snake_case")]
pub enum Art {
    Angestellte,
    Geschaeftsfuehrer,
    /// Gewerblicher Minijob with Verdienstgrenze, Pauschsteuer borne by the employer.
    Minijob,
}

#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
pub struct Person {
    pub nr: u32,
    pub art: Art,
    pub arbeitslohn: Decimal,
    pub lohnsteuer: Merkmale,
    pub sv: sv::Merkmale,
    #[serde(default)]
    pub geburtsdatum: Option<NaiveDate>,
    /// Einzugsstelle (Krankenkasse) and its Umlagen; None without contributions.
    #[serde(default)]
    pub einzugsstelle: Option<String>,
    #[serde(default)]
    pub umlagen: sv::Umlagen,
    /// Land of residence, when known: a Kirchensteuer rate other than the Betriebsstätte's is a
    /// Rückfrage (which Land decides is a parameter of the reservation list).
    #[serde(default)]
    pub wohnsitz_land: Option<String>,
    /// Minijob: exempt from the pension insurance on application.
    #[serde(default)]
    pub von_rv_befreit: bool,
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct Abrechnung {
    pub nr: u32,
    pub brutto: Decimal,
    pub lohnsteuer: Decimal,
    pub solidaritaetszuschlag: Decimal,
    pub kirchensteuer: Decimal,
    pub konfession: Option<lohnsteuer::Konfession>,
    pub bemessungsgrundlage_kirchensteuer: Decimal,
    pub pap: crate::pap2026::Ausgabe,
    pub beitraege: sv::Beitraege,
    pub arbeitnehmeranteil: Decimal,
    pub arbeitgeberanteil: Decimal,
    pub umlagen: Decimal,
    /// Nettoentgelt (§ 1 Abs. 2 Nr. 4 EBV): Gesamtbrutto minus the gesetzliche Abzüge.
    pub nettolohn: Decimal,
    /// Auszahlungsbetrag (§ 1 Abs. 2 Nr. 7 EBV): the Nettoentgelt plus the employer's Zuschuss to a
    /// berufsständische Versorgungseinrichtung (Nr. 5); owed to the person.
    pub auszahlung: Decimal,
    pub gesamtkosten: Decimal,
    /// Minijob: the flat-rate contributions and the Pauschsteuer (to the Minijob-Zentrale).
    pub minijob: Option<crate::minijob::MinijobErgebnis>,
    /// Midijob: the pay lies in the Übergangsbereich; the contributions rest on the reduced
    /// beitragspflichtige Einnahmen (§ 20 Abs. 2a SGB IV). The Entgeltbescheinigung names it.
    pub uebergangsbereich: Option<Uebergangsbereich>,
    /// Firmenzahler: what the employer owes the berufsständische Versorgungseinrichtung (the whole
    /// contribution: the Zuschuss and the share withheld from the net pay).
    pub versorgungswerk: Option<Versorgungswerk>,
    /// Notes on the Abrechnung, such as a Lohnsteuer computed under a transition rule
    /// ([`lohnsteuer::uebergang`]); shown on the Entgeltbescheinigung and the Lohnkonto.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<lohnsteuer::Note>,
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct Versorgungswerk {
    pub name: String,
    /// The whole monthly contribution, owed to the Versorgungswerk.
    #[serde(rename = "amount")]
    pub betrag: Decimal,
    /// The employer's Zuschuss in it (§ 172a SGB VI).
    pub zuschuss: Decimal,
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct Uebergangsbereich {
    /// Beitragspflichtige Einnahme of the total contribution (BE).
    pub einnahme_gesamtbeitrag: Decimal,
    /// Beitragspflichtige Einnahme of the employee's share (BE_AN).
    pub einnahme_arbeitnehmeranteil: Decimal,
}

/// The contributions of a month in the Übergangsbereich (kb minijob-und-midijob.md, "Aufteilung der
/// Beiträge" Nr. 1 to 4 and 8): every line rests on BE; the Umlagen too.
fn midijob_beitraege(
    w: &Werte,
    m: &sv::Merkmale,
    u: &sv::Umlagen,
    arbeitsentgelt: Decimal,
) -> Result<(sv::Beitraege, Uebergangsbereich), Error> {
    let (be, be_an, _) = crate::minijob::uebergangsbereich(w, arbeitsentgelt, false)?;
    let mut zeilen = Vec::new();
    for z in crate::minijob::midijob_beitraege(w, m, be, be_an)? {
        let satz = match z.zweig {
            sv::Zweig::Krankenversicherung => w.d("sv.kv_satz")?,
            sv::Zweig::Zusatzbeitrag => m.zusatzbeitragssatz,
            sv::Zweig::Rentenversicherung => w.d("sv.rv_satz")?,
            sv::Zweig::Arbeitslosenversicherung => w.d("sv.alv_satz")?,
            sv::Zweig::Pflegeversicherung => w.d("sv.pv_satz")?,
            _ => w.d("sv.pv_zuschlag")?,
        };
        zeilen.push(sv::Line {
            zweig: z.zweig,
            satz,
            bemessungsgrundlage: be,
            gekappt: false,
            arbeitnehmer: z.arbeitnehmer,
            arbeitgeber: z.arbeitgeber,
        });
    }
    let (u1, u2, ins) = crate::minijob::midijob_umlagen(w, u, be)?;
    for (zweig, satz, betrag) in [
        (sv::Zweig::UmlageU1, u.satz_u1, u1),
        (sv::Zweig::UmlageU2, u.satz_u2, u2),
        (sv::Zweig::Insolvenzgeldumlage, w.d("sv.insolvenzgeld_satz")?, ins),
    ] {
        zeilen.push(sv::Line {
            zweig,
            satz,
            bemessungsgrundlage: be,
            gekappt: false,
            arbeitnehmer: Decimal::ZERO,
            arbeitgeber: betrag,
        });
    }
    Ok((
        sv::Beitraege {
            zeilen,
            beitragsgruppe: sv::beitragsgruppe(m),
            ..Default::default()
        },
        Uebergangsbereich {
            einnahme_gesamtbeitrag: be,
            einnahme_arbeitnehmeranteil: be_an,
        },
    ))
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
#[schemars(rename = "Monat")]
pub struct Monat {
    pub abrechnungen: Vec<Abrechnung>,
    /// Beitragsnachweis per Einzugsstelle: field and amount in the order of the form.
    pub beitragsnachweise: BTreeMap<String, Vec<(String, Decimal)>>,
    /// Lohnsteuer-Anmeldung: Kennzahl and value.
    pub lohnsteuer_anmeldung: Vec<(String, Decimal)>,
    pub buchungen: Vec<Line>,
    /// Personalnummern whose regular yearly pay lies above the Versicherungspflichtgrenze while
    /// gesetzlich pflichtversichert (warning; the status is not changed).
    pub ueber_versicherungspflichtgrenze: Vec<u32>,
    /// Parts a value not final yet would change, per person: not computed (0.00), and the month is
    /// neither posted nor announced while one is open; a Beitragsnachweis is stated only for an
    /// Einzugsstelle without one.
    #[serde(rename = "open_parts")]
    pub offen: Vec<OpenPart>,
}

/// Settles one month for every person. `land` is the Land of the Betriebsstätte (its Kirchensteuer
/// rate: parameter `kirchensteuer.land` of the reservation list).
pub fn abrechnen(w: &Werte, land: &str, personen: &[Person]) -> Result<Monat, Error> {
    if w.s("kirchensteuer.land")? != "betriebsstaette" {
        return Err(crate::werte::fehlt(w.jahr, "kirchensteuer.land"));
    }
    // A limit not final yet: its lowest candidate (warns rather more often, never less).
    let vpg = w.untergrenze("sv.versicherungspflichtgrenze_jahr")?;
    let ueber_versicherungspflichtgrenze = personen
        .iter()
        .filter(|p| p.sv.krankenversicherung == Krankenversicherung::Pflicht && p.arbeitslohn * Decimal::from(12) > vpg)
        .map(|p| p.nr)
        .collect();
    let mut abrechnungen = Vec::new();
    let mut minijob_zeilen = Vec::new();
    let mut offen: Vec<OpenPart> = Vec::new();
    // Personalnummern whose contributions are not complete (their Einzugsstelle states none).
    let mut beitraege_offen = Vec::new();
    for p in personen {
        let vorher = offen.len();
        if p.art == Art::Minijob {
            let m = crate::minijob::minijob(
                w,
                &crate::minijob::Minijob {
                    arbeitsentgelt: p.arbeitslohn,
                    gesetzlich_krankenversichert: p.sv.krankenversicherung != Krankenversicherung::Privat,
                    von_rv_befreit: p.von_rv_befreit,
                    u1_pflichtig: p.umlagen.u1_pflichtig,
                },
            )?;
            if !m.offen.is_empty() {
                beitraege_offen.push(p.nr);
            }
            offen.extend(m.offen.iter().cloned().map(|o| OpenPart {
                person: Some(p.nr),
                ..o
            }));
            minijob_zeilen.extend(minijob_buchungen(&m, p.arbeitslohn));
            abrechnungen.push(Abrechnung {
                nr: p.nr,
                brutto: p.arbeitslohn,
                lohnsteuer: Decimal::ZERO,
                solidaritaetszuschlag: Decimal::ZERO,
                kirchensteuer: Decimal::ZERO,
                konfession: None,
                bemessungsgrundlage_kirchensteuer: Decimal::ZERO,
                pap: Default::default(),
                beitraege: sv::Beitraege {
                    beitragsgruppe: m.beitragsgruppe.clone(),
                    ..Default::default()
                },
                arbeitnehmeranteil: m.rentenversicherung_arbeitnehmer,
                arbeitgeberanteil: m.krankenversicherung_pauschal + m.rentenversicherung_arbeitgeber,
                umlagen: m.umlage_u1 + m.umlage_u2 + m.insolvenzgeldumlage,
                nettolohn: m.auszahlung,
                auszahlung: m.auszahlung,
                gesamtkosten: m.gesamtkosten,
                minijob: Some(m),
                uebergangsbereich: None,
                versorgungswerk: None,
                notes: vec![],
            });
            continue;
        }
        lohnsteuer::pruefen(&p.lohnsteuer)?;
        if p.lohnsteuer.kirchensteuer_kappung {
            lohnsteuer::kappung_pruefen(w)?;
        }
        // § 8 Abs. 1 Nr. 1, § 20 Abs. 2 SGB IV: up to the Geringfügigkeitsgrenze the pay is a
        // Minijob; above it up to the upper limit it lies in the Übergangsbereich (Midijob).
        let grenze = w.d("minijob.geringfuegigkeitsgrenze")?;
        let obergrenze = w.d("midijob.obergrenze")?;
        let ohne_sv = p.art == Art::Geschaeftsfuehrer && p.sv.beschaeftigter == Some(false);
        let sv_pflicht = !ohne_sv
            && (p.sv.krankenversicherung != Krankenversicherung::Keine
                || p.sv.rentenversicherung
                || p.sv.arbeitslosenversicherung);
        if sv_pflicht && p.arbeitslohn <= grenze {
            return Err(Error::new(
                Code::Validation,
                format!(
                    "Person {}: a monthly pay up to the Geringfügigkeitsgrenze of {grenze} euro is a Minijob.",
                    p.nr
                ),
            )
            .de(format!(
                "Person {}: Ein Monatsentgelt bis zur Geringfügigkeitsgrenze von {grenze} Euro ist ein Minijob.",
                p.nr
            ))
            .next("Change the kind of the Beschäftigung to Minijob.")
            .next_de("Art der Beschäftigung auf Minijob ändern"));
        }
        let midijob = sv_pflicht && p.arbeitslohn <= obergrenze;
        if midijob
            && (p.art != Art::Angestellte
                || p.sv.krankenversicherung != Krankenversicherung::Pflicht
                || !p.sv.rentenversicherung
                || !p.sv.arbeitslosenversicherung
                || p.sv.sachsen)
        {
            // kb minijob-und-midijob.md: the run covers the Übergangsbereich of an Angestellte
            // insured in every branch; Sachsen and partial insurance are not offered yet.
            return Err(Error::new(
                Code::Validation,
                format!("Person {}: a pay in the Übergangsbereich is settled only for an Angestellte insured in every branch outside Sachsen.", p.nr),
            )
            .de(format!("Person {}: Ein Entgelt im Übergangsbereich wird nur für eine in allen Zweigen versicherte Angestellte außerhalb Sachsens abgerechnet.", p.nr))
            .next("Settle this person outside the product for now.")
            .next_de("Diese Person vorerst außerhalb des Produkts abrechnen"));
        }
        if !ohne_sv
            && !matches!(
                p.sv.krankenversicherung,
                Krankenversicherung::Pflicht | Krankenversicherung::Keine
            )
        {
            return Err(Error::new(
                Code::Validation,
                "An Angestellte who is voluntarily or privately insured is not settled in a run yet.",
            )
            .de("Eine freiwillig oder privat versicherte Angestellte wird noch nicht abgerechnet.")
            .next("Settle this person outside the product for now.")
            .next_de("Diese Person vorerst außerhalb des Produkts abrechnen"));
        }
        let steuer = (|| {
            let v = lohnsteuer::vorsorge(w, &p.sv, p.arbeitslohn)?;
            let jahr = w.jahr;
            let alter = lohnsteuer::altersentlastung(w, p.geburtsdatum, jahr)?;
            let e = lohnsteuer::eingabe_monat(&p.lohnsteuer, &v, p.arbeitslohn, alter);
            let a = lohnsteuer::pap(w, &e)?;
            let lst = lohnsteuer::euro(a.LSTLZZ);
            let solz = lohnsteuer::euro(a.SOLZLZZ);
            let bk = lohnsteuer::euro(a.BK);
            let kist = match p.lohnsteuer.konfession {
                Some(_) => {
                    let satz = lohnsteuer::kirchensteuersatz(w, land)?;
                    if let Some(wl) = &p.wohnsitz_land
                        && lohnsteuer::kirchensteuersatz(w, wl)? != satz
                    {
                        return Err(Error::new(
                        Code::Validation,
                        format!("Person {}: the Kirchensteuer rate of the Land of residence differs from the Betriebsstätte's; which one applies depends on your case.", p.nr),
                    )
                    .de(format!("Person {}: Der Kirchensteuersatz des Wohnsitzlandes weicht von dem der Betriebsstätte ab; welcher gilt, hängt von deinem Fall ab.", p.nr))
                    .next("Ask the Finanzamt of the Betriebsstätte which rate to withhold, then settle the month.")
                    .next_de("beim Betriebsstättenfinanzamt nachfragen, welcher Satz einzubehalten ist; dann den Monat abrechnen"));
                    }
                    lohnsteuer::kirchensteuer(w, bk, satz)?
                }
                None => Decimal::ZERO,
            };
            Ok((a, lst, solz, bk, kist))
        })();
        let steuer = teil("Lohnsteuer", steuer, &mut offen)?;
        let mut sv_m = p.sv.clone();
        sv_m.geschaeftsfuehrer = p.art == Art::Geschaeftsfuehrer;
        let (mut b, uebergangsbereich) = if midijob {
            match teil(
                "Übergangsbereich",
                midijob_beitraege(w, &sv_m, &p.umlagen, p.arbeitslohn),
                &mut offen,
            )? {
                Some((b, u)) => (b, Some(u)),
                None => (
                    sv::Beitraege {
                        beitragsgruppe: sv::beitragsgruppe(&sv_m),
                        ..Default::default()
                    },
                    None,
                ),
            }
        } else {
            (sv::beitraege(w, &sv_m, &p.umlagen, p.arbeitslohn, 30)?, None)
        };
        offen.append(&mut b.offen);
        for o in &mut offen[vorher..] {
            o.person = Some(p.nr);
        }
        let steuer_offen = steuer.is_none();
        let beitraege_fehlen = offen[vorher..].iter().any(|o| o.part != "Lohnsteuer");
        if beitraege_fehlen {
            beitraege_offen.push(p.nr);
        }
        let (a, lst, solz, bk, kist) = steuer.unwrap_or_default();
        let an = b.summe_arbeitnehmer();
        let ag = b.summe_arbeitgeber_beitraege();
        let um = b.summe_umlagen();
        // § 172a SGB VI: the Zuschuss to the berufsständische Versorgungseinrichtung is paid with
        // the net pay (§ 1 Abs. 2 Nr. 5, 7 EBV). Tax-free only up to half the contribution (§ 3
        // Nr. 62 Satz 3 EStG); a taxable rest would change the Lohnsteuer and is not settled yet.
        let versorgung = match b.zuschuss_versorgung {
            Some((z, frei)) if frei < z => {
                return Err(Error::new(
                    Code::Validation,
                    format!("Person {}: the employer's Zuschuss of {z} euro to the berufsständische Versorgungseinrichtung exceeds half the monthly contribution; a taxable part is not settled yet.", p.nr),
                )
                .de(format!("Person {}: Der Zuschuss von {z} Euro zur berufsständischen Versorgungseinrichtung ist höher als die Hälfte des Monatsbeitrags; ein steuerpflichtiger Teil wird noch nicht abgerechnet.", p.nr))
                .next("Enter the monthly contribution to the Versorgungseinrichtung (beitrag_versorgungseinrichtung), or settle this person outside the product for now.")
                .next_de("Monatsbeitrag an die Versorgungseinrichtung eintragen oder diese Person vorerst außerhalb des Produkts abrechnen"));
            }
            Some((z, _)) => z,
            None => Decimal::ZERO,
        };
        // A total over a part left open would be wrong: none is stated.
        let netto = if steuer_offen || beitraege_fehlen {
            Decimal::ZERO
        } else {
            p.arbeitslohn - lst - solz - kist - an
        };
        // Firmenzahler (kb lohnkonten-skr03-skr04.md, "Folgen für die Software"): the employer pays
        // the whole contribution to the Versorgungswerk and withholds the person's share from the
        // net pay; Selbstzahler: the Zuschuss is paid out with the net pay.
        let (auszahlung, versorgungswerk) = if versorgung > Decimal::ZERO && p.sv.versorgungswerk_firmenzahler {
            let beitrag = p.sv.beitrag_versorgungseinrichtung;
            (
                netto - (beitrag - versorgung),
                Some(Versorgungswerk {
                    name: p.sv.versorgungswerk.clone().unwrap_or_else(|| "Versorgungswerk".into()),
                    betrag: beitrag,
                    zuschuss: versorgung,
                }),
            )
        } else {
            (netto + versorgung, None)
        };
        abrechnungen.push(Abrechnung {
            nr: p.nr,
            brutto: p.arbeitslohn,
            lohnsteuer: lst,
            solidaritaetszuschlag: solz,
            kirchensteuer: kist,
            konfession: p.lohnsteuer.konfession,
            bemessungsgrundlage_kirchensteuer: bk,
            pap: a,
            arbeitnehmeranteil: an,
            arbeitgeberanteil: ag,
            umlagen: um,
            nettolohn: netto,
            auszahlung: if steuer_offen || beitraege_fehlen {
                Decimal::ZERO
            } else {
                auszahlung
            },
            gesamtkosten: if beitraege_fehlen {
                Decimal::ZERO
            } else {
                p.arbeitslohn + ag + um + versorgung
            },
            beitraege: b,
            minijob: None,
            uebergangsbereich,
            versorgungswerk,
            notes: if steuer_offen {
                vec![]
            } else {
                lohnsteuer::uebergang(w).into_iter().collect()
            },
        });
    }
    let mut beitragsnachweise: BTreeMap<String, Vec<(String, Decimal)>> = BTreeMap::new();
    let offene_stellen: Vec<&String> = personen
        .iter()
        .filter(|p| beitraege_offen.contains(&p.nr))
        .filter_map(|p| p.einzugsstelle.as_ref())
        .collect();
    for (p, a) in personen.iter().zip(&abrechnungen) {
        let Some(es) = &p.einzugsstelle else { continue };
        if a.beitraege.zeilen.is_empty() || offene_stellen.contains(&es) {
            continue;
        }
        let felder = beitragsnachweise.entry(es.clone()).or_default();
        for z in &a.beitraege.zeilen {
            let f = z.zweig.beitragsnachweis().to_string();
            let betrag = z.arbeitnehmer + z.arbeitgeber;
            match felder.iter_mut().find(|(k, _)| *k == f) {
                Some((_, x)) => *x += betrag,
                None => felder.push((f, betrag)),
            }
        }
    }
    let minijob_offen = abrechnungen
        .iter()
        .any(|a| a.minijob.as_ref().is_some_and(|m| !m.offen.is_empty()));
    for a in &abrechnungen {
        let Some(m) = &a.minijob else { continue };
        if minijob_offen {
            continue;
        }
        let felder = beitragsnachweise.entry("Minijob-Zentrale".into()).or_default();
        let rv = if m.rentenversicherung_arbeitnehmer.is_zero() {
            (
                "Rentenversicherung, Pauschalbeitrag (0500)",
                m.rentenversicherung_arbeitgeber,
            )
        } else {
            ("Rentenversicherung, voller Beitrag (0100)", m.rentenversicherung_gesamt)
        };
        for (f, b) in [
            (
                "Krankenversicherung, Pauschalbeitrag (6000)",
                m.krankenversicherung_pauschal,
            ),
            rv,
            ("Umlage U1", m.umlage_u1),
            ("Umlage U2", m.umlage_u2),
            ("Insolvenzgeldumlage (0050)", m.insolvenzgeldumlage),
            ("Einheitliche Pauschsteuer", m.pauschsteuer),
        ] {
            match felder.iter_mut().find(|(k, _)| k == f) {
                Some((_, x)) => *x += b,
                None => felder.push((f.into(), b)),
            }
        }
    }
    for felder in beitragsnachweise.values_mut() {
        let summe = felder.iter().map(|(_, b)| *b).sum();
        felder.push(("Gesamtsumme".into(), summe));
    }
    let summe = |f: fn(&Abrechnung) -> Decimal| abrechnungen.iter().map(f).sum::<Decimal>();
    let kist = |k| {
        abrechnungen
            .iter()
            .filter(|a| a.konfession == Some(k))
            .map(|a| a.kirchensteuer)
            .sum::<Decimal>()
    };
    let kz42 = summe(|a| a.lohnsteuer);
    let kz49 = summe(|a| a.solidaritaetszuschlag);
    let (kz61, kz62) = (kist(lohnsteuer::Konfession::Ev), kist(lohnsteuer::Konfession::Rk));
    let kz48 = kz42;
    let lohnsteuer_anmeldung = vec![
        ("86".into(), Decimal::from(abrechnungen.len())),
        ("42".into(), kz42),
        ("48".into(), kz48),
        ("49".into(), kz49),
        ("61".into(), kz61),
        ("62".into(), kz62),
        ("83".into(), kz48 + kz49 + kz61 + kz62),
    ];
    // Buchungssätze (kb step 6): 1 gross against the three liabilities, 2 employer's shares and Umlagen.
    let mut buchungen = Vec::new();
    let mut z = |nr, soll, funktion, betrag: Decimal, text: &str| {
        if !betrag.is_zero() {
            buchungen.push(Line {
                nr,
                soll,
                funktion,
                betrag,
                text: text.into(),
            })
        }
    };
    for (p, a) in personen.iter().zip(&abrechnungen) {
        let f = match p.art {
            Art::Geschaeftsfuehrer => Funktion::Geschaeftsfuehrergehalt,
            Art::Angestellte => Funktion::Gehaelter,
            Art::Minijob => continue,
        };
        z(1, true, f, a.brutto, "Bruttogehalt");
    }
    // Minijobs post their own Buchungssätze (minijob_buchungen).
    let summe_r = |f: fn(&Abrechnung) -> Decimal| {
        abrechnungen
            .iter()
            .filter(|a| a.minijob.is_none())
            .map(f)
            .sum::<Decimal>()
    };
    z(
        1,
        false,
        Funktion::VerbindlichkeitenLohnsteuer,
        kz42 + kz49 + kz61 + kz62,
        "Lohnsteuer, Solidaritätszuschlag und Kirchensteuer",
    );
    z(
        1,
        false,
        Funktion::VerbindlichkeitenSozialeSicherheit,
        summe_r(|a| a.arbeitnehmeranteil),
        "Arbeitnehmeranteile",
    );
    z(
        1,
        false,
        Funktion::VerbindlichkeitenLohnGehalt,
        summe_r(|a| a.nettolohn),
        "Nettolöhne",
    );
    // The Zuschuss (§ 172a SGB VI) of Selbstzahler and Firmenzahler; the share Firmenzahler withhold.
    let firma = |a: &Abrechnung| a.versorgungswerk.as_ref().map(|v| (v.zuschuss, v.betrag - v.zuschuss));
    let selbst = summe_r(|a| {
        if a.versorgungswerk.is_some() {
            Decimal::ZERO
        } else {
            a.auszahlung - a.nettolohn
        }
    });
    let (zf, anteil) = abrechnungen
        .iter()
        .filter_map(firma)
        .fold((Decimal::ZERO, Decimal::ZERO), |(x, y), (z, a)| (x + z, y + a));
    let ag = summe_r(|a| a.arbeitgeberanteil + a.umlagen);
    z(
        2,
        true,
        Funktion::GesetzlicheSozialeAufwendungen,
        ag,
        "Arbeitgeberanteile und Umlagen",
    );
    z(
        2,
        false,
        Funktion::VerbindlichkeitenSozialeSicherheit,
        ag,
        "Arbeitgeberanteile und Umlagen",
    );
    // kb lohn/lohnkonten-skr03-skr04.md ("Folgen für die Software", case lohn-konten-004): the
    // Zuschuss is a gesetzliche soziale Aufwendung; Selbstzahler are owed it with the net pay,
    // Firmenzahler owe the whole contribution (Zuschuss and withheld share) to the Versorgungswerk.
    let t = "Zuschuss berufsständische Versorgungseinrichtung";
    z(2, true, Funktion::GesetzlicheSozialeAufwendungen, selbst, t);
    z(2, false, Funktion::VerbindlichkeitenLohnGehalt, selbst, t);
    z(2, true, Funktion::GesetzlicheSozialeAufwendungen, zf, t);
    z(2, false, Funktion::VerbindlichkeitenSozialeSicherheit, zf, t);
    let t = "Anteil an der berufsständischen Versorgungseinrichtung, einbehalten";
    z(2, true, Funktion::VerbindlichkeitenLohnGehalt, anteil, t);
    z(2, false, Funktion::VerbindlichkeitenSozialeSicherheit, anteil, t);
    buchungen.extend(minijob_zeilen);
    // Nothing is posted or announced from a month with an open part.
    let (lohnsteuer_anmeldung, buchungen) = if offen.is_empty() {
        (lohnsteuer_anmeldung, buchungen)
    } else {
        (vec![], vec![])
    };
    Ok(Monat {
        abrechnungen,
        beitragsnachweise,
        lohnsteuer_anmeldung,
        buchungen,
        ueber_versicherungspflichtgrenze,
        offen,
    })
}

/// The Buchungssätze of a Minijob month (kb lohn/minijob-und-midijob.md, "Buchungssätze zum
/// Minijob-Beispiel"), all three Haben lines on the Konto of the soziale Sicherheit.
pub fn minijob_buchungen(m: &crate::minijob::MinijobErgebnis, arbeitsentgelt: Decimal) -> Vec<Line> {
    let mut out = Vec::new();
    let mut z = |nr, soll, funktion, betrag: Decimal, text: &str| {
        if !betrag.is_zero() {
            out.push(Line {
                nr,
                soll,
                funktion,
                betrag,
                text: text.into(),
            })
        }
    };
    z(1, true, Funktion::LoehneGeringfuegig, arbeitsentgelt, "Arbeitsentgelt");
    z(
        1,
        false,
        Funktion::VerbindlichkeitenSozialeSicherheit,
        m.rentenversicherung_arbeitnehmer,
        "Eigenanteil zur Rentenversicherung",
    );
    z(
        1,
        false,
        Funktion::VerbindlichkeitenLohnGehalt,
        m.auszahlung,
        "Auszahlungsbetrag",
    );
    let abgaben = m.summe_arbeitgeber - m.pauschsteuer;
    z(
        2,
        true,
        Funktion::SozialeAbgabenGeringfuegig,
        abgaben,
        "Abgaben des Arbeitgebers",
    );
    z(
        2,
        false,
        Funktion::VerbindlichkeitenSozialeSicherheit,
        abgaben,
        "Abgaben des Arbeitgebers",
    );
    z(
        3,
        true,
        Funktion::PauschsteuerGeringfuegig,
        m.pauschsteuer,
        "einheitliche Pauschsteuer",
    );
    z(
        3,
        false,
        Funktion::VerbindlichkeitenSozialeSicherheit,
        m.pauschsteuer,
        "einheitliche Pauschsteuer",
    );
    out
}

/// What the Anmeldungszeitraum of a year is derived from (§ 41a Abs. 2 EStG).
#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Grundlage {
    /// The Betriebsstätte existed in the previous year: its Lohnsteuer and the number of months it
    /// existed then (12 for the whole year; fewer: converted to a year, Satz 3).
    Vorjahr {
        lohnsteuer: Decimal,
        #[serde(rename = "months")]
        monate: u32,
    },
    /// Opened in the current year: the Lohnsteuer of the first full calendar month times twelve
    /// (Satz 4); None while that month is not settled yet.
    Neu {
        lohnsteuer_erster_voller_monat: Option<Decimal>,
    },
}

/// The maßgebende Lohnsteuer of the year and the Anmeldungszeitraum it gives: above
/// `lohnsteuer_anmeldung.grenze_monat` monthly, above `.grenze_jahr` quarterly, else yearly. Only
/// Lohnsteuer counts (R 41a.1 Abs. 3 LStR), never Kirchensteuer or Solidaritätszuschlag.
pub fn anmeldungszeitraum(w: &Werte, g: &Grundlage) -> Result<(Decimal, crate::befehle::Anmeldungszeitraum), Error> {
    use crate::befehle::Anmeldungszeitraum as A;
    let massgebend = match g {
        Grundlage::Vorjahr { lohnsteuer, monate } if (1..=12).contains(monate) => {
            (*lohnsteuer * Decimal::from(12) / Decimal::from(*monate)).round_dp(2)
        }
        Grundlage::Vorjahr { .. } => {
            return Err(Error::new(Code::Validation, "monate is 1 to 12").de("monate ist 1 bis 12."));
        }
        Grundlage::Neu {
            lohnsteuer_erster_voller_monat: Some(l),
        } => *l * Decimal::from(12),
        Grundlage::Neu {
            lohnsteuer_erster_voller_monat: None,
        } => {
            return Err(Error::new(
                Code::Validation,
                "For a Betriebsstätte opened this year the Anmeldungszeitraum follows from the first full calendar month, which is not settled yet; until then ask the Finanzamt which period applies.",
            )
            .de("Für eine in diesem Jahr eröffnete Betriebsstätte ergibt sich der Anmeldungszeitraum aus dem ersten vollen Kalendermonat, der noch nicht abgerechnet ist; bis dahin beim Finanzamt nachfragen, welcher Zeitraum gilt.")
            .next("Ask the Finanzamt, or settle the first full calendar month first.")
            .next_de("beim Finanzamt nachfragen oder zuerst den ersten vollen Kalendermonat abrechnen"));
        }
    };
    let monat = w.d("lohnsteuer_anmeldung.grenze_monat")?;
    let jahr = w.d("lohnsteuer_anmeldung.grenze_jahr")?;
    Ok((
        massgebend,
        if massgebend > monat {
            A::Monat
        } else if massgebend > jahr {
            A::Vierteljahr
        } else {
            A::Jahr
        },
    ))
}
