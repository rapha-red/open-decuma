//! Capture: the Belegdaten of a Beleg (or the fields of an Eigenbeleg) with one line per tax rate
//! and its Kategorie, "Wie bezahlt?", become the Vorgang, a Belegdaten record and the Buchung.

use chrono::NaiveDate;
use decuma_commands::{Code, Command, Ctx, Error, Freigabeklasse, Sprache};
use decuma_core::{Betrag, Uuid};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::eingang::{self, Belegart, Feld, Felder, Vorschlag, ZeileFelder, Zustand};
use crate::journal::{self, Basis, EigenbelegEingabe, Neu, Seite, Teil, Zeile};
use crate::regeln::{self, Tage, satz_text};
use crate::zahlung::{self, Art, Weg};
use crate::{DE, betrieb, internal, json, not_found, validation};

#[derive(Clone, Debug, Default, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ZeileErfassung {
    #[serde(default)]
    #[serde(rename = "category")]
    pub kategorie: Option<String>,
    #[serde(default)]
    pub netto: Option<Betrag>,
    /// Percent; required where the Kategorie has a key per rate.
    #[serde(default)]
    pub steuersatz: Option<Betrag>,
    /// As the invoice states it; computed per line to the cent when absent.
    #[serde(default)]
    pub steuer: Option<Betrag>,
    #[serde(default)]
    pub brutto: Option<Betrag>,
    /// Profi-Ansicht: overrides the Kategorie's key (same direction).
    #[serde(default)]
    pub steuerschluessel: Option<String>,
    /// The Kostenstelle of the line (Reports 1).
    #[serde(default)]
    #[serde(rename = "cost_center_id")]
    pub kostenstelle_id: Option<Uuid>,
    /// A line performed on a day of its own (a Teilleistung of a Rechnung); default the
    /// Leistungsdatum of the Beleg.
    #[serde(default)]
    pub leistungsdatum: Option<NaiveDate>,
}

/// The Belegdaten as a person or a caller types them.
#[derive(Clone, Debug, Default, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BelegdatenEingabe {
    #[serde(default)]
    pub belegart: Option<Belegart>,
    #[serde(default)]
    pub aussteller: Option<String>,
    #[serde(default)]
    pub belegdatum: Option<NaiveDate>,
    #[serde(default)]
    pub leistungsdatum: Option<NaiveDate>,
    #[serde(default)]
    pub rechnungsnummer: Option<String>,
    /// Vorsteuer: the day the invoice reached the Unternehmer, needed where invoice date and
    /// Eingang in Decuma lie in different months (§ 15 Abs. 1 Satz 1 Nr. 1 UStG). Kept with the
    /// capture, not in the Belegdaten record.
    #[serde(default)]
    pub rechnung_erhalten_am: Option<NaiveDate>,
    /// The gross total of the Beleg.
    #[serde(default)]
    pub brutto: Option<Betrag>,
    /// ISO 4217 code of every amount of the Beleg; absent is EUR. The capture converts each line
    /// with the BMF monthly rate (§ 16 Abs. 6 UStG) before any sum.
    #[serde(default)]
    pub waehrung: Option<String>,
    /// Invoice datum (Books 4): full address of the issuer.
    #[serde(default)]
    pub aussteller_anschrift: Option<String>,
    /// Invoice datum (Books 4): the issuer's Steuernummer.
    #[serde(default)]
    pub aussteller_steuernummer: Option<String>,
    /// Invoice datum: the issuer's USt-IdNr.; a number without the format of its member state is a
    /// warning, never a refusal.
    #[serde(default)]
    pub issuer_ust_idnr: Option<String>,
    /// Invoice datum (Books 4): the recipient's name.
    #[serde(default)]
    pub empfaenger: Option<String>,
    /// Invoice datum (Books 4): the recipient's address.
    #[serde(default)]
    pub empfaenger_anschrift: Option<String>,
    /// Invoice datum (Books 4): quantity and kind of the goods, or extent and kind of the service.
    #[serde(default)]
    pub leistung: Option<String>,
    /// The agreed cash discount of the invoice (Zahlungsbedingung).
    #[serde(default)]
    pub skonto: Option<crate::skonto::Skonto>,
    #[serde(default)]
    #[serde(rename = "rows")]
    pub zeilen: Vec<ZeileErfassung>,
}

fn feld<T>(v: &Option<T>) -> Option<Feld<T>>
where
    T: Clone,
{
    v.clone().map(|wert| Feld {
        wert,
        zustand: Zustand::Gelesen,
    })
}

impl BelegdatenEingabe {
    pub fn felder(&self) -> Felder {
        Felder {
            belegart: feld(&self.belegart),
            aussteller: feld(&self.aussteller),
            belegdatum: feld(&self.belegdatum),
            leistungsdatum: feld(&self.leistungsdatum),
            rechnungsnummer: feld(&self.rechnungsnummer),
            brutto: feld(&self.brutto),
            waehrung: feld(&self.waehrung),
            skonto: feld(&self.skonto),
            aussteller_anschrift: feld(&self.aussteller_anschrift),
            aussteller_steuernummer: feld(&self.aussteller_steuernummer),
            issuer_ust_idnr: feld(&self.issuer_ust_idnr.as_deref().map(crate::partner::normalisieren)),
            empfaenger: feld(&self.empfaenger),
            empfaenger_anschrift: feld(&self.empfaenger_anschrift),
            leistung: feld(&self.leistung),
            zeilen: self
                .zeilen
                .iter()
                .map(|z| ZeileFelder {
                    kategorie: feld(&z.kategorie),
                    netto: feld(&z.netto),
                    steuersatz: feld(&z.steuersatz),
                    steuer: feld(&z.steuer),
                    brutto: feld(&z.brutto),
                })
                .collect(),
            lohnsteuerbescheinigung: Default::default(),
            supply_period: None,
            supply_date_as_invoice_date: None,
        }
    }
}

/// The period of the Vorsteuer of a Beleg paid before its supply in a later month.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PrepaidPeriod {
    /// With payment and Beleg.
    Payment,
    /// With the supply.
    Supply,
}

/// "Wie bezahlt?": the counter-account of the Buchung.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Bezahlt {
    /// Against Verbindlichkeiten (an expense) or Forderungen (revenue); settled by Books 2.
    NochOffen,
    Bank,
    Bar,
    /// Paid by the owner or a Gesellschafter from private money.
    PrivatAusgelegt,
}

#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Erfassung {
    /// The document; or `eigenbeleg` for an entry without one.
    #[serde(default)]
    pub beleg_id: Option<Uuid>,
    #[serde(default)]
    pub eigenbeleg: Option<EigenbelegEingabe>,
    #[serde(default)]
    #[serde(rename = "case_id")]
    pub vorgang_id: Option<Uuid>,
    #[serde(default)]
    pub betrieb_id: Option<Uuid>,
    pub belegdaten: BelegdatenEingabe,
    /// Money back from the issuer: the Buchung has the opposite sign.
    #[serde(default)]
    pub erstattung: bool,
    /// Without it the Buchung is booked as noch offen, with a warning.
    #[serde(default)]
    #[serde(rename = "paid")]
    pub bezahlt: Option<Bezahlt>,
    #[serde(default)]
    pub text: Option<String>,
    /// The Kunde or Lieferant of the Buchung (Books 3), optional.
    #[serde(default)]
    #[serde(rename = "business_partner_id")]
    pub geschaeftspartner_id: Option<Uuid>,
    /// Occasion and participants of a Bewirtung (Kategorie `bewirtung`, § 4 Abs. 5 Satz 1 Nr. 2
    /// Satz 2 und 3 EStG); stored with the Buchung.
    #[serde(default)]
    pub bewirtung: Option<Bewirtung>,
    /// Personengesellschaft, privat ausgelegt: the Gesellschafter who paid, and the answer to "Wird
    /// der Betrag erstattet?" (false: Einlage; true is refused).
    #[serde(default)]
    pub gesellschafter_id: Option<Uuid>,
    #[serde(default)]
    pub erstattet: Option<bool>,
    /// Paid before a supply in a later month: the period of the Vorsteuer the person chose (the
    /// payment's or the supply's); asked when absent.
    #[serde(default)]
    pub prepaid_period: Option<PrepaidPeriod>,
    /// The invoice lacks a mandatory detail and the person waits for the corrected invoice: booked
    /// without Vorsteuer (the gross amount as the expense), in no Voranmeldung, marked "wartet auf
    /// berichtigte Rechnung" until incoming_invoice.receive_amendment.
    #[serde(default)]
    pub auf_berichtigung_warten: bool,
    /// Set by incoming_invoice.receive_amendment when the correction does not work back: the
    /// day it arrived, from which the Vorsteuer counts (Abschnitt 15.2a Abs. 7 Satz 17 UStAE).
    #[serde(default)]
    pub berichtigung_zugang: Option<NaiveDate>,
}

#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Bewirtung {
    pub anlass: String,
    pub teilnehmer: Vec<String>,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "ErfassungErfasst")]
pub struct Erfasst {
    /// None when the capture became a Rückfrage (a duplicate by content).
    pub buchung_id: Option<Uuid>,
    #[serde(rename = "number")]
    pub nummer: Option<i64>,
    #[serde(rename = "case_id")]
    pub vorgang_id: Uuid,
    pub beleg_id: Uuid,
    pub belegdaten_id: Uuid,
    #[serde(rename = "question_id")]
    pub rueckfrage_id: Option<Uuid>,
}

fn unstimmig(ctx: &mut Ctx, en: String, de: String) {
    ctx.warn("amounts_inconsistent", &en, &de);
}

/// Books a capture. `korrektur_von` names the Buchung it replaces; `belegdaten_id` a record the
/// caller wrote already.
pub(crate) async fn erfassen(
    ctx: &mut Ctx,
    mut e: Erfassung,
    korrektur_von: Option<Uuid>,
    belegdaten_id: Option<Uuid>,
    bank: Option<(String, Option<Uuid>)>,
) -> Result<Erfasst, Error> {
    let betrieb = betrieb(ctx, e.betrieb_id).await?;
    match (&e.beleg_id, &e.eigenbeleg) {
        (None, None) => return Err(journal::ohne_beleg()),
        (Some(_), Some(_)) => {
            return Err(validation(
                "give either beleg_id or eigenbeleg",
                "Gib entweder beleg_id oder eigenbeleg an.",
            ));
        }
        _ => {}
    }
    // The day of the supply a person confirmed for this Beleg (invoice_receipt.confirm).
    if e.belegdaten.leistungsdatum.is_none()
        && let Some(b) = e.beleg_id
    {
        e.belegdaten.leistungsdatum = crate::rechnungsbesitz::supply_confirmed(ctx, b).await?;
    }
    let mut d = e.belegdaten.clone();
    let belegdatum = d.belegdatum.ok_or_else(|| {
        validation("the Belegdatum is required", "Das Belegdatum fehlt.")
            .next("Enter the date of the Beleg.")
            .next_de("Trag das Belegdatum ein.")
    })?;
    if d.zeilen.is_empty() {
        return Err(validation(
            "a capture has one line per tax rate",
            "Eine Erfassung hat eine Zeile je Steuersatz.",
        ));
    }
    let (_, kategorien) = regeln::kategorien(ctx, belegdatum).await?;
    let plan = journal::plan(ctx, betrieb, belegdatum, true).await?;
    let eingang = match e.beleg_id {
        Some(b) => journal::belegtage(ctx, b).await?.eingang,
        None => None,
    };
    if e.auf_berichtigung_warten && e.eigenbeleg.is_some() {
        return Err(validation(
            "an Eigenbeleg is no invoice: there is no corrected invoice to wait for",
            "Ein Eigenbeleg ist keine Rechnung: Es gibt keine berichtigte Rechnung, auf die du warten kannst.",
        ));
    }
    let tage = Tage {
        leistung: d.leistungsdatum,
        // An Eigenbeleg is no invoice (§ 14 Abs. 1 UStG; kb buchfuehrung/eigenbeleg.md).
        rechnung: if e.eigenbeleg.is_some() { None } else { Some(belegdatum) },
        erhalten: match (d.rechnung_erhalten_am, e.beleg_id) {
            // The day the person confirmed for this Beleg (invoice_receipt.confirm).
            (None, Some(b)) => crate::rechnungsbesitz::bestaetigt(ctx, b).await?,
            (x, _) => x,
        },
        eingang,
    };
    let tage = match (e.berichtigung_zugang, e.auf_berichtigung_warten) {
        // A correction that does not work back: possession of a proper invoice from its arrival.
        (Some(z), _) => Tage {
            rechnung: Some(z),
            erhalten: Some(z),
            eingang: Some(z),
            ..tage
        },
        // Waiting: no Vorsteuer, so the day of possession decides nothing; the days are cleared below.
        (None, true) => Tage {
            erhalten: tage.rechnung,
            eingang: None,
            ..tage
        },
        (None, false) => tage,
    };
    // The status of the day of the performance (Abschnitt 13.6 Abs. 3 UStAE: on a change the
    // conditions at the performance decide); without a Leistungsdatum only keys without a period
    // reach this, and the Belegdatum stands in.
    let status = regeln::status(ctx, d.leistungsdatum.unwrap_or(belegdatum)).await?;
    // Revenue performed as a Kleinunternehmer but received after the change by the limit is taxed.
    let (status_einnahme, meldetag_einnahme) = crate::kleinunternehmer::status_umsatz(
        ctx,
        status,
        d.leistungsdatum.unwrap_or(belegdatum),
        matches!(e.bezahlt, Some(Bezahlt::Bank | Bezahlt::Bar | Bezahlt::PrivatAusgelegt)).then_some(belegdatum),
        korrektur_von,
    )
    .await?;
    let umrechnung = match umrechnen(ctx, &e, &mut d, &kategorien, &plan, status.ist, betrieb).await? {
        Umgerechnet::Euro(u) => u,
        Umgerechnet::KursFehlt(x) => return Ok(x),
    };
    // An invoice made out to someone other than the Mandant (verdict 7a): asked, never decided.
    let befund = match d.empfaenger.as_deref().filter(|x| !x.trim().is_empty()) {
        Some(x) if e.eigenbeleg.is_none() => {
            empfaenger_befund(ctx, betrieb, x, d.empfaenger_anschrift.as_deref()).await?
        }
        _ => crate::rechnungspruefung::EmpfaengerBefund::Passt,
    };
    let weicht_ab = befund == crate::rechnungspruefung::EmpfaengerBefund::AndererEmpfaenger;
    let empfaenger_antwort = if weicht_ab {
        empfaenger_antwort(ctx, &e).await?
    } else {
        None
    };
    let heute = ctx.heute();
    let bezahlt_sofort = matches!(e.bezahlt, Some(Bezahlt::Bank | Bezahlt::Bar | Bezahlt::PrivatAusgelegt));
    let mut richtung: Option<String> = None;
    let mut zeilen: Vec<Zeile> = vec![];
    let mut brutto_summe = Betrag::ZERO;
    let mut satz_erster = None;
    let mut teile: Vec<Teil> = vec![];
    let mut zusatz = vec![];
    let mut ohne_rechnung = false;
    for (i, z) in d.zeilen.iter().enumerate() {
        let n = i + 1;
        let Some(kname) = z.kategorie.as_deref().filter(|k| !k.trim().is_empty()) else {
            return Err(validation(
                format!("line {n}: choose a Kategorie"),
                format!("Zeile {n}: Wähle eine Kategorie."),
            )
            .next("Choose a Kategorie from category.list.")
            .next_de("Wähle eine Kategorie aus der Liste."));
        };
        let k = kategorien.iter().find(|k| k.schluessel == kname).ok_or_else(|| {
            validation(
                format!("line {n}: no Kategorie {kname:?} is valid on {belegdatum}"),
                format!(
                    "Zeile {n}: Die Kategorie {kname:?} gibt es am {} nicht.",
                    DE.tag(belegdatum)
                ),
            )
            .next("Choose a Kategorie from category.list.")
            .next_de("Wähle eine Kategorie aus der Liste.")
        })?;
        if richtung.get_or_insert(k.richtung.clone()) != &k.richtung {
            return Err(validation(
                "one capture is either an expense or revenue; split it",
                "Eine Erfassung ist entweder Ausgabe oder Einnahme; teile sie auf.",
            ));
        }
        satz_erster.get_or_insert(k.satz.clone());
        // A Kategorie that asks: the person states what the Beleg shows, nothing is assumed.
        if let (Some(frage), None, None) = (&k.nachfrage, &z.steuerschluessel, z.steuersatz) {
            let saetze: Vec<_> = k.steuerschluessel.keys().cloned().collect();
            return Err(validation(
                format!(
                    "line {n}: {kname} needs the tax the Beleg shows (steuersatz {})",
                    saetze.join(", ")
                ),
                format!("Zeile {n}: {frage}"),
            )
            .next(format!(
                "Give steuersatz ({}) as the Beleg shows it.",
                saetze.join(", ")
            ))
            .next_de(format!(
                "Steuersatz angeben, wie er auf dem Beleg steht ({})",
                saetze.join(", ")
            )));
        }
        let key = match (&z.steuerschluessel, z.steuersatz) {
            (Some(s), _) => s.clone(),
            (None, Some(satz)) => k.steuerschluessel.get(&satz_text(Some(satz))).cloned().ok_or_else(|| {
                let saetze: Vec<_> = k.steuerschluessel.keys().cloned().collect();
                validation(
                    format!(
                        "line {n}: Kategorie {kname} has no rate {}; rates: {}",
                        satz_text(Some(satz)),
                        saetze.join(", ")
                    ),
                    format!(
                        "Zeile {n}: Die Kategorie {kname} hat keinen Satz {}; Sätze: {}",
                        satz_text(Some(satz)),
                        saetze.join(", ")
                    ),
                )
            })?,
            (None, None) if k.steuerschluessel.len() == 1 => {
                k.steuerschluessel.values().next().cloned().unwrap_or_default()
            }
            (None, None) => {
                let saetze: Vec<_> = k.steuerschluessel.keys().cloned().collect();
                return Err(validation(
                    format!(
                        "line {n}: give steuersatz; Kategorie {kname} has the rates {}",
                        saetze.join(", ")
                    ),
                    format!(
                        "Zeile {n}: Gib den Steuersatz an; die Kategorie {kname} hat die Sätze {}.",
                        saetze.join(", ")
                    ),
                ));
            }
        };
        let regel = plan.regel(&key)?.clone();
        let passt = (k.richtung == "ausgabe") == (regel.richtung == "eingang");
        if !passt {
            return Err(validation(
                format!(
                    "line {n}: Steuerschlüssel {key} does not fit a Kategorie of kind {}",
                    k.richtung
                ),
                format!(
                    "Zeile {n}: Der Steuerschlüssel {key} passt nicht zu einer Kategorie der Art {}.",
                    k.richtung
                ),
            ));
        }
        if e.eigenbeleg.is_some() {
            journal::eigenbeleg_pruefen(&plan, &key)?;
            ohne_rechnung |= journal::ohne_rechnung_warnen(&regel);
        }
        let status = if k.richtung == "ausgabe" {
            status
        } else {
            status_einnahme
        };
        if e.auf_berichtigung_warten && !(regel.richtung == "eingang" && regel.vorsteuer_aus_rechnung()) {
            return Err(validation(
                format!(
                    "line {n}: waiting for a corrected invoice is for Vorsteuer from an invoice; {key} does not depend on the invoice"
                ),
                format!(
                    "Zeile {n}: Warten auf die berichtigte Rechnung gibt es nur für Vorsteuer aus einer Rechnung; „{}“ hängt nicht von der Rechnung ab.",
                    regel.bezeichnung
                ),
            ));
        }
        let abziehbar = journal::zulassen(&regel, status, &plan.schluessel)?
            && !e.auf_berichtigung_warten
            && empfaenger_antwort != Some(crate::rechnungspruefung::EmpfaengerAntwort::FuerUnsAndererEmpfaenger);
        if e.erstattung && regel.meldezeitraum != "keine" {
            return Err(validation(
                format!("line {n}: a refund changes the tax base in the period in which the money is paid back (§ 17 Abs. 1 Satz 8 UStG, Abschnitt 17.1 Abs. 2 Satz 3 UStAE); the capture does not record that day, so {key} is not booked as erstattung"),
                format!("Zeile {n}: Eine Erstattung ändert die Bemessungsgrundlage im Zeitraum der Rückzahlung (§ 17 Abs. 1 Satz 8 UStG, Abschnitt 17.1 Abs. 2 Satz 3 UStAE); diesen Tag erfasst die Erfassung nicht, deshalb wird {key} nicht als Erstattung gebucht."),
            )
            .next("Refunds with tax come with the matching of payments; until then book it by hand (buchung.post). That depends on your case. Decuma does not decide it.")
            .next_de("Erstattungen mit Steuer kommen mit dem Zahlungsabgleich; buche sie bis dahin von Hand. Das hängt von deinem Fall ab. Decuma entscheidet das nicht."));
        }
        let bezahlt = matches!(e.bezahlt, Some(Bezahlt::Bank | Bezahlt::Bar | Bezahlt::PrivatAusgelegt));
        if regel.anzahlung_bei_zahlung && bezahlt && d.leistungsdatum.is_some_and(|l| l > heute) {
            return Err(validation(
                format!("line {n}: paid before the performance: for an Anzahlung the payment decides the period of {key} (§ 13 Abs. 1 Nr. 1 Buchst. a Satz 4, § 13b Abs. 4 Satz 2, § 15 Abs. 1 Satz 1 Nr. 1 Satz 3 UStG), and the capture does not record its day"),
                format!("Zeile {n}: Vor der Leistung bezahlt: Bei einer Anzahlung bestimmt die Zahlung den Zeitraum für {key} (§ 13 Abs. 1 Nr. 1 Buchst. a Satz 4, § 13b Abs. 4 Satz 2, § 15 Abs. 1 Satz 1 Nr. 1 Satz 3 UStG), und deren Tag erfasst die Erfassung nicht."),
            )
            .next("Capture it as noch_offen if it is not paid yet; Anzahlungen come with the matching of payments, until then book them by hand (buchung.post). That depends on your case. Decuma does not decide it.")
            .next_de("Ist sie noch nicht bezahlt, erfasse sie als noch offen; Anzahlungen kommen mit dem Zahlungsabgleich, buche sie bis dahin von Hand. Das hängt von deinem Fall ab. Decuma entscheidet das nicht."));
        }
        let empfaenger = regel.steuer_schuldet.as_deref() == Some("empfaenger") && regel.richtung == "eingang";
        let (betrag, ist_brutto) = match (z.netto, z.brutto) {
            (Some(net), _) => (net, false),
            (None, Some(b)) => (b, !empfaenger),
            (None, None) => {
                return Err(validation(
                    format!("line {n}: give netto or brutto"),
                    format!("Zeile {n}: Gib netto oder brutto an."),
                ));
            }
        };
        let seite = match (k.richtung == "ausgabe", e.erstattung) {
            (true, false) | (false, true) => Seite::Soll,
            _ => Seite::Haben,
        };
        // The day of the supply decides the period of the Vorsteuer: a Beleg that names none is
        // asked with the Belegdatum as the proposal; one paid before a supply in a later month
        // waits for the person's choice of the period (kb belegfunktion-und-aufbewahrung.md, "Tag
        // der Leistung, wenn der Beleg keinen nennt", rules 4 to 6).
        let mut leistung = meldetag_einnahme
            .filter(|_| k.richtung != "ausgabe")
            .or(z.leistungsdatum)
            .or(tage.leistung);
        if regel.meldezeitraum == "leistung_und_rechnung" {
            match (leistung, tage.rechnung) {
                (None, Some(r)) => {
                    let brutto = d.brutto.or_else(|| d.zeilen.iter().map(|x| x.brutto).sum());
                    return Err(crate::supply_date::question(r, d.belegart, brutto).error(n, &regel.bezeichnung));
                }
                (Some(l), Some(r)) if bezahlt_sofort && crate::supply_date::prepaid_open(l, r) => {
                    match e.prepaid_period {
                        Some(PrepaidPeriod::Payment) => leistung = Some(r),
                        Some(PrepaidPeriod::Supply) => {}
                        None => {
                            let (zr, zl) = (DE.monat(r), DE.monat(l));
                            return Err(validation(
                            format!("line {n}: paid on {r} before the supply on {l}; whether the Vorsteuer counts with the payment or with the supply is yours to decide"),
                            format!("Zeile {n}: Bezahlt am {} vor der Leistung am {}; ob die Vorsteuer mit der Zahlung ({zr}) oder mit der Leistung ({zl}) zählt, entscheidest du.", DE.tag(r), DE.tag(l)),
                        )
                        .next("Choose prepaid_period: payment or supply.")
                        .next_de(format!("Wähle den Zeitraum: Zahlung ({zr}) oder Leistung ({zl}).")));
                        }
                    }
                }
                _ => {}
            }
        }
        let a = journal::ableiten(
            &plan,
            &Basis {
                konto: plan.konto_der_regel(k.konto_fuer(&key))?,
                seite,
                betrag,
                ist_brutto,
                steuer: z.steuer,
                schluessel: key.clone(),
                vorsteuer_abziehbar: abziehbar,
                kostenstelle_id: z.kostenstelle_id,
            },
            &Tage { leistung, ..tage },
        )?;
        teile.push(Teil {
            schluessel: key.clone(),
            ist_brutto,
            getippt: z.steuer.is_some(),
            betrag,
            a,
        });
        zusatz.push((n, z.clone(), regel.clone(), empfaenger));
    }
    if ohne_rechnung {
        journal::warnen_ohne_rechnung(ctx);
    }
    journal::je_rechnung(&plan, &mut teile)?;
    for (a, (n, z, regel, empfaenger)) in teile.into_iter().map(|t| t.a).zip(zusatz) {
        // Consistency of what was typed: net, tax and gross against each other and the rate.
        if let Some(satz) = regel.satz {
            let soll_steuer = regeln::steuer_aus_netto(a.netto, satz);
            if z.steuer.is_some_and(|s| s != soll_steuer) {
                unstimmig(
                    ctx,
                    format!(
                        "line {n}: the tax {} does not fit {}% of {} ({soll_steuer})",
                        a.steuer,
                        satz_text(Some(satz)),
                        a.netto
                    ),
                    format!(
                        "Zeile {n}: Die Steuer {} passt nicht zu {} % von {} ({}).",
                        DE.eur(a.steuer),
                        satz_text(Some(satz)),
                        DE.eur(a.netto),
                        DE.eur(soll_steuer)
                    ),
                );
            }
        }
        let zeile_brutto = if empfaenger { a.netto } else { a.netto + a.steuer };
        if let (Some(_), Some(b)) = (z.netto, z.brutto)
            && b != zeile_brutto
        {
            unstimmig(
                ctx,
                format!(
                    "line {n}: net {} and tax {} make {zeile_brutto}, not the gross {b}",
                    a.netto, a.steuer
                ),
                format!(
                    "Zeile {n}: Netto {} und Steuer {} ergeben {}, nicht brutto {}.",
                    DE.eur(a.netto),
                    DE.eur(a.steuer),
                    DE.eur(zeile_brutto),
                    DE.eur(b)
                ),
            );
        }
        brutto_summe += zeile_brutto;
        let mut a = a;
        if z.kategorie.as_deref() == Some("bewirtung") {
            bewirtung_aufteilen(&e, &mut a.zeilen, plan.konto_der_regel("6644")?)?;
        }
        zeilen.extend(a.zeilen);
    }
    if e.auf_berichtigung_warten {
        for z in &mut zeilen {
            z.meldedatum = None;
        }
    }
    if let Some(b) = d.brutto
        && b != brutto_summe
    {
        unstimmig(
            ctx,
            format!("the lines make {brutto_summe} gross, the Beleg says {b}"),
            format!(
                "Die Zeilen ergeben {} brutto, der Beleg nennt {}.",
                DE.eur(brutto_summe),
                DE.eur(b)
            ),
        );
    }
    // Cash goes through the Kassenbuch of a Kasse (D-279): "bar" needs one.
    let kasse_bar = match e.bezahlt {
        Some(Bezahlt::Bar) => Some(crate::kasse::fuer_bar(ctx, bank.as_ref().map(|(k, _)| k.as_str())).await?),
        _ => None,
    };
    let ausgabe = richtung.as_deref() == Some("ausgabe");
    let gegenkonto = match e.bezahlt {
        None | Some(Bezahlt::NochOffen) => {
            plan.konto_der_rolle(if ausgabe { "verbindlichkeiten" } else { "forderungen" })?
        }
        Some(Bezahlt::Bank) => match &bank {
            Some((k, _)) => k.clone(),
            None => plan.konto_der_rolle("bank")?,
        },
        Some(Bezahlt::Bar) => match &kasse_bar {
            Some(k) => k.konto.clone(),
            None => plan.konto_der_rolle("kasse")?,
        },
        Some(Bezahlt::PrivatAusgelegt) => {
            if !ausgabe {
                return Err(validation(
                    "revenue is not paid out privately; choose noch_offen, bank or bar",
                    "Eine Einnahme wird nicht privat ausgelegt; wähle noch offen, Bank oder bar.",
                ));
            }
            // kb buchfuehrung/zahlungsstand-eines-belegs.md: a Gesellschafter of a GmbH is owed the
            // refund (SKR04 3510); the Einzelunternehmer makes a Privateinlage (2181); the
            // Gesellschafter of a Personengesellschaft an Einlage on their own Konto (verdict 11).
            match crate::gesellschafter::auslage(ctx, e.gesellschafter_id, e.erstattet).await? {
                Some(k) => k,
                None => {
                    let rolle = crate::zahlung::privat_rolle(ctx).await?;
                    plan.konto_der_rolle(rolle)?
                }
            }
        }
    };
    if e.bezahlt.is_none() {
        ctx.warn(
            "counter_konto_missing",
            "\"Wie bezahlt?\" was not answered; booked as noch offen (Verbindlichkeiten or Forderungen).",
            "„Wie bezahlt?“ fehlt; gebucht als noch offen (Verbindlichkeiten oder Forderungen).",
        );
    }
    // Istversteuerung: revenue paid at once is due with its date (Abschnitt 13.6 Abs. 1 UStAE: the
    // receipt decides); the lines whose tax the Unternehmer owes are posted as paid (ADR 0028).
    let sofort = matches!(e.bezahlt, Some(Bezahlt::Bank | Bezahlt::Bar));
    if sofort && !ausgabe && !e.erstattung && d.leistungsdatum.is_some_and(|l| l > belegdatum) {
        ctx.warn(
            "payment_before_supply",
            "Received before the performance: the tax arises with the receipt already (§ 13 Abs. 1 Nr. 1 Buchst. a Satz 4 UStG); Anzahlungen are not built yet, book this one by hand (buchung.post). That depends on your case. Decuma does not decide it.",
            "Vor der Leistung vereinnahmt: die Steuer entsteht schon mit der Vereinnahmung (§ 13 Abs. 1 Nr. 1 Buchst. a Satz 4 UStG); Anzahlungen sind noch nicht gebaut, buche diese von Hand. Das hängt von deinem Fall ab. Decuma entscheidet das nicht.",
        );
    }
    if status.ist && sofort && !ausgabe {
        bei_zahlung(&plan, &mut zeilen, belegdatum);
    }
    let s = journal::saldo(&zeilen);
    let (seite, betrag) = if s > Betrag::ZERO {
        (Seite::Haben, s)
    } else {
        (Seite::Soll, -s)
    };
    zeilen.push(Zeile {
        konto: gegenkonto.clone(),
        seite,
        betrag,
        steuerschluessel: None,
        steuerschluessel_ab: None,
        rolle: None,
        meldedatum: None,
        bei_zahlung: false,
        leistung_meldedatum: None,
        kostenstelle_id: None,
    });

    // The Vorgang and the Beleg.
    let (beleg, vorgang) = match (&e.beleg_id, &e.eigenbeleg) {
        (Some(b), _) => {
            let v: Option<Option<Uuid>> = sqlx::query_scalar("select vorgang_id from beleg where id = $1")
                .bind(b)
                .fetch_optional(ctx.db())
                .await?;
            let v = v.ok_or_else(|| not_found("Beleg", "Diesen Beleg"))?;
            let vorgang = match e.vorgang_id.or(v) {
                Some(x) => x,
                None => eingang::vorgang_anlegen(ctx, betrieb).await?,
            };
            (*b, vorgang)
        }
        (None, Some(eb)) => {
            let vorgang = match e.vorgang_id {
                Some(x) => x,
                None => eingang::vorgang_anlegen(ctx, betrieb).await?,
            };
            let b = journal::eigenbeleg_anlegen(ctx, eb, belegdatum, brutto_summe, Some(vorgang)).await?;
            (b, vorgang)
        }
        (None, None) => unreachable!("checked above"),
    };
    let zustand: Option<String> = sqlx::query_scalar("select zustand from vorgang where id = $1")
        .bind(vorgang)
        .fetch_optional(ctx.db())
        .await?;
    match zustand.as_deref() {
        None => return Err(not_found("Vorgang", "Diesen Vorgang")),
        Some("gebucht" | "erledigt_ohne_buchung") => {
            return Err(Error::new(Code::Conflict, "this Vorgang is booked or closed already")
                .de("Dieser Vorgang ist schon gebucht oder erledigt.")
                .next("Correct the Buchung with buchung.correct, or the Belegdaten with beleg_data.correct.")
                .next_de("Korrigiere die Buchung oder die Belegdaten."));
        }
        _ => {}
    }
    e.beleg_id = Some(beleg);
    e.eigenbeleg = None;
    e.vorgang_id = Some(vorgang);
    // The Belegdaten keep the amounts in the Beleg's own currency.
    let mut felder = e.belegdaten.felder();
    ust_idnr_format(ctx, &felder).await?;
    // The check of the invoice requirements for Vorsteuer from an invoice (Books 4).
    let vorsteuer_aus_rechnung = zeilen.iter().any(|z| {
        z.rolle == Some(journal::Rolle::Vorsteuer) && matches!(z.steuerschluessel.as_deref(), Some("VST_19" | "VST_7"))
    });
    if vorsteuer_aus_rechnung {
        if crate::rechnungspruefung::keine_rechnung(d.belegart) {
            return Err(validation(
                "this document is no invoice; Vorsteuer needs an invoice (§ 15 Abs. 1 Satz 1 Nr. 1 Satz 2 UStG)",
                "Dieses Dokument ist keine Rechnung; Vorsteuer setzt eine Rechnung voraus (§ 15 Abs. 1 Satz 1 Nr. 1 Satz 2 UStG).",
            )
            .next("Book it without Vorsteuer (VST_KEINE), or ask the supplier for the invoice.")
            .next_de("Buche ohne Vorsteuer (VST_KEINE) oder fordere die Rechnung beim Lieferanten an."));
        }
        if let Some((en, de)) =
            crate::rechnungspruefung::warnung(&crate::rechnungspruefung::pruefen(&felder, brutto_summe))
        {
            ctx.warn("invoice_detail_missing", &en, &de);
        }
        if let Some((en, de)) = crate::rechnungspruefung::kleinbetrag_ueberschritten(d.belegart, brutto_summe) {
            ctx.warn("small_amount_exceeded", &en, &de);
        }
    }
    if beleg_ist_eigen(ctx, beleg).await? {
        felder.belegart = Some(Feld {
            wert: Belegart::Eigenbeleg,
            zustand: Zustand::Gelesen,
        });
    }
    let begruendung = ctx.begruendung().map(str::to_owned);
    let belegdaten_id = match belegdaten_id {
        Some(id) => id,
        None => eingang::belegdaten_schreiben(ctx, beleg, "person", &felder, begruendung.as_deref()).await?,
    };
    abweichung_vom_gelesenen(ctx, beleg, &felder, brutto_summe).await?;

    // A duplicate by content is never booked: it becomes the Rückfrage, unless it was answered.
    let beantwortet: bool = sqlx::query_scalar(
        "select exists(select 1 from rueckfrage where vorgang_id = $1 and art = 'dublette_inhalt' and antwort = 'nicht_derselbe')",
    )
    .bind(vorgang)
    .fetch_one(ctx.db())
    .await?;
    if !beantwortet
        && korrektur_von.is_none()
        && let Some(andere) = eingang::inhaltsdublette(ctx, beleg, &felder).await?
    {
        let satz = eingang::satz(d.aussteller.as_deref(), Some(brutto_summe), None);
        sqlx::query("update vorgang set vorschlag = $2 where id = $1")
            .bind(vorgang)
            .bind(json(&Vorschlag {
                herkunft: vec![],
                satz,
                grund: None,
                erfassung: e.clone(),
            })?)
            .execute(ctx.db())
            .await?;
        let r = eingang::rueckfrage_dublette(ctx, vorgang, andere).await?;
        return Ok(Erfasst {
            buchung_id: None,
            nummer: None,
            vorgang_id: vorgang,
            beleg_id: beleg,
            belegdaten_id,
            rueckfrage_id: Some(r),
        });
    }

    if vorsteuer_aus_rechnung {
        use crate::rechnungspruefung::EmpfaengerBefund as B;
        let wer = d.empfaenger.clone().unwrap_or_default();
        match befund {
            B::AnschriftWeichtAb => ctx.warn(
                "recipient_inexact",
                &format!("The address of the recipient \"{wer}\" differs from yours; the invoice still names you, Vorsteuer is taken."),
                &format!("Die Anschrift des Empfängers „{wer}“ weicht von deiner ab; die Rechnung nennt dich trotzdem, die Vorsteuer wird abgezogen."),
            ),
            B::NameUngenau => ctx.warn(
                "recipient_inexact",
                &format!("The name of the recipient \"{wer}\" is incomplete; at your address it names you, Vorsteuer is taken."),
                &format!("Der Name des Empfängers „{wer}“ ist unvollständig; mit deiner Anschrift nennt er dich, die Vorsteuer wird abgezogen."),
            ),
            _ => {}
        }
    }
    if weicht_ab {
        use crate::rechnungspruefung::{EMPFAENGER_RUECKFRAGE, EmpfaengerAntwort as A};
        let wer = d.empfaenger.clone().unwrap_or_default();
        match empfaenger_antwort {
            None if vorsteuer_aus_rechnung => {
                sqlx::query("update vorgang set vorschlag = $2 where id = $1")
                    .bind(vorgang)
                    .bind(json(&Vorschlag {
                        herkunft: vec![],
                        grund: None,
                        satz: eingang::satz(d.aussteller.as_deref(), Some(brutto_summe), None),
                        erfassung: e.clone(),
                    })?)
                    .execute(ctx.db())
                    .await?;
                let r = eingang::rueckfrage_anlegen(
                    ctx,
                    vorgang,
                    EMPFAENGER_RUECKFRAGE,
                    &A::CODES,
                    serde_json::json!({
                        "frage_de": format!("Die Rechnung nennt „{wer}“ als Empfänger, nicht dich. Was trifft zu?"),
                        "frage_en": format!("The invoice names \"{wer}\" as recipient, not you. Which applies?"),
                        "empfaenger": wer,
                    }),
                )
                .await?;
                return Ok(Erfasst {
                    buchung_id: None,
                    nummer: None,
                    vorgang_id: vorgang,
                    beleg_id: beleg,
                    belegdaten_id,
                    rueckfrage_id: Some(r),
                });
            }
            Some(A::WirSindGemeint) => ctx.warn(
                "empfaenger_weicht_ab",
                &format!("The invoice names \"{wer}\" as recipient; you answered that you are meant. Vorsteuer is taken."),
                &format!("Die Rechnung nennt „{wer}“ als Empfänger; du hast geantwortet, dass du gemeint bist. Die Vorsteuer wird abgezogen."),
            ),
            Some(A::FuerUnsAndererEmpfaenger) => ctx.warn(
                "empfaenger_weicht_ab",
                &format!("The invoice is made out to \"{wer}\": booked without Vorsteuer. Request a corrected invoice from the issuer."),
                &format!("Die Rechnung ist auf „{wer}“ ausgestellt: ohne Vorsteuer gebucht. Fordere beim Aussteller eine berichtigte Rechnung an."),
            ),
            Some(A::NichtFuerUns) => {
                return Err(validation(
                    "the performance was not for this business: no Beleg of the business, nothing is booked",
                    "Die Leistung war nicht für diesen Betrieb: kein Beleg des Betriebs, es wird nichts gebucht.",
                ));
            }
            None => {}
        }
    }

    let text = e.text.clone().unwrap_or_else(|| {
        let mut t = d.aussteller.clone().unwrap_or_default();
        if let Some(n) = &d.rechnungsnummer {
            t = format!("{t} {n}");
        }
        if t.trim().is_empty() {
            satz_erster.clone().unwrap_or_default()
        } else {
            t.trim().to_string()
        }
    });
    let (buchung_id, nummer) = journal::buchen(
        ctx,
        &plan,
        Neu {
            betrieb,
            datum: belegdatum,
            text,
            zeilen,
            belege: vec![beleg],
            vorgang: Some(vorgang),
            storno_von: None,
            korrektur_von,
            erfassung: Some(json(&e)?),
        },
    )
    .await?;
    eingang::als_gebucht(ctx, vorgang).await?;
    if e.auf_berichtigung_warten {
        crate::rechnungspruefung::warten(ctx, beleg, buchung_id, &felder, brutto_summe).await?;
    }
    // A capture "bar" from outside the Kassenbuch writes its entry; cash_book.enter writes its own.
    if let Some(k) = kasse_bar.as_ref().filter(|_| bank.is_none()) {
        let t: String = sqlx::query_scalar("select text from buchung where id = $1")
            .bind(buchung_id)
            .fetch_one(ctx.db())
            .await?;
        crate::kasse::nach_buchung(ctx, k, belegdatum, &t, Some(beleg), buchung_id).await?;
    }
    if let Some((k, betraege)) = umrechnung {
        crate::waehrung::eintragen(ctx, buchung_id, &k, betraege).await?;
        if k.quelle == "person" {
            ctx.warn(
                "exchange_rate_manual",
                &format!(
                    "Converted at the rate {} for {} {} entered by a person ({}).",
                    k.kurs, k.waehrung, k.monat, k.fundstelle
                ),
                &format!(
                    "Umgerechnet mit dem von Hand erfassten Kurs {} für {} im {} ({}).",
                    k.kurs.to_string().replace('.', ","),
                    k.waehrung,
                    format!("{}-01", k.monat)
                        .parse()
                        .map_or(k.monat.clone(), |m| DE.monat(m)),
                    k.fundstelle
                ),
            );
        }
    }
    // A capture paid at once is its own payment: for the Abgleich and the Gesamtumsatz.
    let weg = match e.bezahlt {
        Some(Bezahlt::Bank) => Some(Weg::Bank),
        Some(Bezahlt::Bar) => Some(Weg::Bar),
        Some(Bezahlt::PrivatAusgelegt) => Some(Weg::PrivatAusgelegt),
        _ => None,
    };
    if let Some(weg) = weg {
        let art = if ausgabe { Art::Verbindlichkeit } else { Art::Forderung };
        let b = if e.erstattung { -betrag } else { betrag };
        let bankkonto = bank.as_ref().and_then(|(_, b)| *b);
        zahlung::zahlung_eintragen(
            ctx,
            buchung_id,
            buchung_id,
            art,
            b,
            belegdatum,
            weg,
            &gegenkonto,
            bankkonto,
        )
        .await?;
        if !ausgabe && !e.erstattung {
            crate::kleinunternehmer::nach_zahlung(ctx, buchung_id, belegdatum).await?;
        }
    }
    if let Some(g) = e.geschaeftspartner_id {
        crate::partner::einer(ctx, g).await?;
        sqlx::query("insert into buchung_partner (mandant_id, buchung_id, geschaeftspartner_id) values ($1, $2, $3)")
            .bind(ctx.target.id())
            .bind(buchung_id)
            .bind(g)
            .execute(ctx.db())
            .await?;
    }
    Ok(Erfasst {
        buchung_id: Some(buchung_id),
        nummer: Some(nummer),
        vorgang_id: vorgang,
        beleg_id: beleg,
        belegdaten_id,
        rueckfrage_id: None,
    })
}

/// The recipient named on the invoice against the Mandant's or the Betrieb's name and the
/// Mandant's Anschrift of the master data.
async fn empfaenger_befund(
    ctx: &mut Ctx,
    betrieb: Uuid,
    empfaenger: &str,
    anschrift: Option<&str>,
) -> Result<crate::rechnungspruefung::EmpfaengerBefund, Error> {
    type Row = (String, String, Option<String>, Option<String>, Option<String>);
    let (a, b, strasse, plz, ort): Row = sqlx::query_as(
        "select m.anzeigename, b.bezeichnung, m.strasse, m.plz, m.ort from mandant m join betrieb b on b.mandant_id = m.mandant_id where b.id = $1",
    )
    .bind(betrieb)
    .fetch_one(ctx.db())
    .await?;
    let eigene = [strasse, plz, ort].into_iter().flatten().collect::<Vec<_>>().join(" ");
    Ok(crate::rechnungspruefung::empfaenger_befund(
        empfaenger,
        anschrift,
        &[&a, &b],
        Some(eigene.as_str()),
    ))
}

/// The answer given to `empfaenger_weicht_ab` on the Vorgang of this capture.
async fn empfaenger_antwort(
    ctx: &mut Ctx,
    e: &Erfassung,
) -> Result<Option<crate::rechnungspruefung::EmpfaengerAntwort>, Error> {
    let vorgang = match (e.vorgang_id, e.beleg_id) {
        (Some(v), _) => Some(v),
        (None, Some(b)) => sqlx::query_scalar::<_, Option<Uuid>>("select vorgang_id from beleg where id = $1")
            .bind(b)
            .fetch_optional(ctx.db())
            .await?
            .flatten(),
        _ => None,
    };
    let Some(v) = vorgang else { return Ok(None) };
    let a: Option<String> = sqlx::query_scalar(
        "select antwort from rueckfrage where vorgang_id = $1 and art = $2 and zustand = 'beantwortet' order by beantwortet_am desc limit 1",
    )
    .bind(v)
    .bind(crate::rechnungspruefung::EMPFAENGER_RUECKFRAGE)
    .fetch_optional(ctx.db())
    .await?;
    Ok(a.as_deref().and_then(crate::rechnungspruefung::EmpfaengerAntwort::aus))
}

pub(crate) async fn beleg_ist_eigen(ctx: &mut Ctx, beleg: Uuid) -> Result<bool, Error> {
    Ok(
        sqlx::query_scalar("select eigenbeleg is not null from beleg where id = $1")
            .bind(beleg)
            .fetch_one(ctx.db())
            .await?,
    )
}

/// Warns when an amount of the capture differs from what the reading port read.
async fn abweichung_vom_gelesenen(ctx: &mut Ctx, beleg: Uuid, f: &Felder, brutto_summe: Betrag) -> Result<(), Error> {
    let gelesen: Option<Value> = sqlx::query_scalar(
        "select felder from belegdaten where beleg_id = $1 and quelle in ('port', 'struktur') order by erfasst_am desc, id desc limit 1",
    )
    .bind(beleg)
    .fetch_optional(ctx.db())
    .await?;
    let Some(g) = gelesen else { return Ok(()) };
    let g: Felder = serde_json::from_value(g).map_err(internal)?;
    let mut paare: Vec<(String, String, Betrag, Betrag)> = vec![];
    if let Some(gb) = &g.brutto {
        paare.push((
            "Betrag brutto".into(),
            "gross amount".into(),
            gb.wert,
            f.brutto.as_ref().map_or(brutto_summe, |b| b.wert),
        ));
    }
    for (i, (gz, z)) in g.zeilen.iter().zip(&f.zeilen).enumerate() {
        for (de, en, a, b) in [
            ("Betrag netto", "net amount", &gz.netto, &z.netto),
            ("Steuerbetrag", "tax", &gz.steuer, &z.steuer),
            ("Betrag brutto", "gross amount", &gz.brutto, &z.brutto),
        ] {
            if let (Some(a), Some(b)) = (a, b) {
                paare.push((
                    format!("{de}, Zeile {}", i + 1),
                    format!("{en}, line {}", i + 1),
                    a.wert,
                    b.wert,
                ));
            }
        }
    }
    for (de, en, gelesen, gebucht) in paare {
        if gelesen != gebucht {
            ctx.warn(
                "amount_differs_from_beleg",
                &format!("The {en} differs from the Beleg: read {gelesen}, booked {gebucht}."),
                &format!("{de} weicht vom Beleg ab: gelesen {gelesen}, gebucht {gebucht}."),
            );
        }
    }
    Ok(())
}

/// Capture a Beleg (or an entry without one, as an Eigenbeleg) into a Buchung.
pub struct Erfassen;

impl Command for Erfassen {
    const NAME: &'static str = "buchung.record";
    const DESCRIPTION: &'static str = "Capture a Beleg: its Belegdaten with one line per tax rate and a Kategorie, and \"Wie bezahlt?\", become the Vorgang, a Belegdaten record and a balanced Buchung with the derived tax lines. Without a document: an Eigenbeleg with a Begründung.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    const IDEMPOTENT: bool = true;
    type Payload = Erfassung;
    type Output = Erfasst;
    async fn handle(p: Erfassung, ctx: &mut Ctx) -> Result<Erfasst, Error> {
        erfassen(ctx, p, None, None, None).await
    }
    /// The gross total of the Beleg, else the sum of its lines (gross, else net).
    fn betrag(p: &Erfassung) -> Option<Betrag> {
        p.belegdaten.brutto.or_else(|| {
            p.belegdaten
                .zeilen
                .iter()
                .map(|z| z.brutto.or(z.netto))
                .sum::<Option<Betrag>>()
                .filter(|_| !p.belegdaten.zeilen.is_empty())
        })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct KorrekturPayload {
    pub beleg_id: Uuid,
    pub belegdaten: BelegdatenEingabe,
    /// On a booked Beleg: post the Korrektur (Storno and new Buchung). Without it the Command is
    /// refused, so that the person is asked first.
    #[serde(default)]
    pub korrektur_buchen: bool,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "ErfassungKorrigiert")]
pub struct Korrigiert {
    pub belegdaten_id: Uuid,
    pub storno_id: Option<Uuid>,
    pub buchung_id: Option<Uuid>,
}

/// "Korrektur speichern": a new Belegdaten record; on a booked Beleg also the Korrektur.
pub struct BelegdatenKorrigieren;

impl Command for BelegdatenKorrigieren {
    const NAME: &'static str = "beleg_data.correct";
    const DESCRIPTION: &'static str = "Correct the Belegdaten of a Beleg: a new record, the earlier stays readable; on a booked Beleg (with korrektur_buchen) also a Storno and a new Buchung from the corrected values.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    const IDEMPOTENT: bool = true;
    type Payload = KorrekturPayload;
    type Output = Korrigiert;
    async fn handle(p: KorrekturPayload, ctx: &mut Ctx) -> Result<Korrigiert, Error> {
        let da: bool = sqlx::query_scalar("select exists(select 1 from beleg where id = $1)")
            .bind(p.beleg_id)
            .fetch_one(ctx.db())
            .await?;
        if !da {
            return Err(not_found("Beleg", "Diesen Beleg"));
        }
        let aktiv: Option<(Uuid, Option<Value>, Option<Uuid>)> = sqlx::query_as(
            "select x.id, x.erfassung, x.vorgang_id from buchung_beleg bb join buchung x on x.id = bb.buchung_id
             where bb.beleg_id = $1 and x.storno_von is null and not exists(select 1 from buchung s where s.storno_von = x.id)
             order by x.nummer desc limit 1",
        )
        .bind(p.beleg_id)
        .fetch_optional(ctx.db())
        .await?;
        if aktiv.is_some() && !p.korrektur_buchen {
            return Err(Error::new(
                Code::Conflict,
                "this Beleg is booked: saving the correction posts a Korrektur (Storno and new Buchung)",
            )
            .de("Dieser Beleg ist gebucht: Die Korrektur wird als Storno und neue Buchung gebucht.")
            .next("Confirm with korrektur_buchen: true.")
            .next_de("Bestätige mit korrektur_buchen: true."));
        }
        let mut felder = p.belegdaten.felder();
        if aktiv.is_none() {
            ust_idnr_format(ctx, &felder).await?;
        }
        if beleg_ist_eigen(ctx, p.beleg_id).await? {
            felder.belegart = Some(Feld {
                wert: Belegart::Eigenbeleg,
                zustand: Zustand::Gelesen,
            });
        }
        let begruendung = ctx.begruendung().map(str::to_owned);
        let belegdaten_id =
            eingang::belegdaten_schreiben(ctx, p.beleg_id, "person", &felder, begruendung.as_deref()).await?;
        let Some((alt, erfassung, vorgang)) = aktiv else {
            vorschlag_nach_korrektur(ctx, p.beleg_id, &felder).await?;
            return Ok(Korrigiert {
                belegdaten_id,
                storno_id: None,
                buchung_id: None,
            });
        };
        let mut e: Erfassung = erfassung.and_then(|v| serde_json::from_value(v).ok()).ok_or_else(|| {
            validation(
                "this Buchung was posted by hand, not captured; correct it with buchung.correct",
                "Diese Buchung wurde von Hand gebucht, nicht erfasst; korrigiere die Buchung selbst.",
            )
        })?;
        e.belegdaten = p.belegdaten;
        e.vorgang_id = vorgang;
        let s = journal::stornieren(ctx, alt).await?;
        let neu = erfassen(ctx, e, Some(alt), Some(belegdaten_id), None).await?;
        Ok(Korrigiert {
            belegdaten_id,
            storno_id: Some(s.storno_id),
            buchung_id: neu.buchung_id,
        })
    }
}

/// The offline format check of the issuer's USt-IdNr. (kb umsatzsteuer/ust-idnr-pruefung.md,
/// "Folgen für die Software"): a number without the format of its member state is a warning.
async fn ust_idnr_format(ctx: &mut Ctx, f: &Felder) -> Result<(), Error> {
    let Some(n) = f.issuer_ust_idnr.as_ref().map(|x| x.wert.clone()) else {
        return Ok(());
    };
    let formate = crate::partner::ustid_formate(ctx).await?;
    if !crate::partner::format_gueltig(&n, &formate) {
        ctx.warn(
            "ust_idnr_format",
            &format!("USt-IdNr. {n} does not have the format of its member state."),
            &format!("Die USt-IdNr. {n} hat nicht das Format ihres Mitgliedstaats."),
        );
    }
    Ok(())
}

/// An unbooked Vorgang waiting with its Belegdaten (gelesen or vorgeschlagen) follows the corrected
/// record: the Vorschlag from it when every line has a Kategorie; else none, and the Event
/// `beleg_data.corrected` lets the decision port answer the lines without one, once per correction.
async fn vorschlag_nach_korrektur(ctx: &mut Ctx, beleg: Uuid, felder: &Felder) -> Result<(), Error> {
    let Some(vorgang): Option<Uuid> = sqlx::query_scalar(
        "select v.id from beleg b join vorgang v on v.id = b.vorgang_id
         where b.id = $1 and v.zustand in ('gelesen', 'vorgeschlagen')",
    )
    .bind(beleg)
    .fetch_optional(ctx.db())
    .await?
    else {
        return Ok(());
    };
    let vs = eingang::vorschlag_aus(beleg, felder);
    sqlx::query("update vorgang set vorschlag = $2 where id = $1")
        .bind(vorgang)
        .bind(vs.as_ref().map(json).transpose()?)
        .execute(ctx.db())
        .await?;
    let zustand = if vs.is_some() {
        eingang::zustand_mit_vorschlag(felder)
    } else {
        "gelesen"
    };
    eingang::zustand_setzen(ctx, vorgang, zustand).await?;
    if felder.zeilen.iter().any(|z| z.kategorie.is_none()) {
        ctx.emit(
            "beleg_data.corrected",
            serde_json::json!({ "vorgang_id": vorgang, "beleg_id": beleg }),
        );
    }
    Ok(())
}

/// Revenue paid at once under Istversteuerung: the lines whose tax the Unternehmer owes are due
/// on the day of payment (Abschnitt 13.6 Abs. 1 UStAE) and remember their Soll deciding day.
pub fn bei_zahlung(plan: &journal::Plan, zeilen: &mut [Zeile], tag: NaiveDate) {
    for z in zeilen {
        let schuldet = z
            .steuerschluessel
            .as_deref()
            .and_then(|k| plan.regel(k).ok())
            .is_some_and(|r| r.eigene_steuer());
        if schuldet {
            z.bei_zahlung = true;
            z.leistung_meldedatum = z.meldedatum;
            z.meldedatum = Some(tag);
        }
    }
}

enum Umgerechnet {
    /// The amounts are in euro now; the rate and the original amounts per line, or None for EUR.
    Euro(Option<(crate::waehrung::Kurs, Value)>),
    /// No rate for the month: the capture waits with the Rückfrage `kurs_fehlt`.
    KursFehlt(Erfasst),
}

/// Converts the amounts of a capture in a foreign currency to euro, line by line before any sum,
/// with the BMF monthly rate of the month § 16 Abs. 6 UStG names (ausgaben::kursmonat).
async fn umrechnen(
    ctx: &mut Ctx,
    e: &Erfassung,
    d: &mut BelegdatenEingabe,
    kategorien: &[regeln::KategorieRegel],
    plan: &journal::Plan,
    ist: bool,
    betrieb: Uuid,
) -> Result<Umgerechnet, Error> {
    let Some(w) = d.waehrung.clone().filter(|w| w != "EUR") else {
        return Ok(Umgerechnet::Euro(None));
    };
    crate::waehrung::waehrung_pruefen(&w)?;
    if e.eigenbeleg.is_some() {
        return Err(validation(
            "an Eigenbeleg is written in euro",
            "Ein Eigenbeleg wird in Euro geschrieben.",
        )
        .next("Enter the amounts in euro, or capture the Beleg of the foreign supplier.")
        .next_de("Gib die Beträge in Euro an oder erfasse den Beleg des ausländischen Anbieters."));
    }
    let leistung = d.leistungsdatum.ok_or_else(|| {
        validation(
            "a Beleg in a foreign currency needs the Leistungsdatum: its month decides the rate (§ 16 Abs. 6 Satz 1 UStG)",
            "Ein Beleg in fremder Währung braucht das Leistungsdatum: dessen Monat bestimmt den Kurs (§ 16 Abs. 6 Satz 1 UStG).",
        )
        .next("Enter the Leistungsdatum.")
        .next_de("Trag das Leistungsdatum ein.")
    })?;
    let ks: Vec<&regeln::KategorieRegel> = d
        .zeilen
        .iter()
        .filter_map(|z| kategorien.iter().find(|k| Some(&k.schluessel) == z.kategorie.as_ref()))
        .collect();
    let einnahme = ks.iter().any(|k| k.richtung == "einnahme");
    let empfaenger = ks.iter().flat_map(|k| k.steuerschluessel.values()).any(|key| {
        plan.regel(key)
            .is_ok_and(|r| r.steuer_schuldet.as_deref() == Some("empfaenger") && r.richtung == "eingang")
    });
    let gezahlt = matches!(e.bezahlt, Some(Bezahlt::Bank | Bezahlt::Bar | Bezahlt::PrivatAusgelegt));
    let belegdatum = d.belegdatum.unwrap_or(leistung);
    let monat = crate::ausgaben::kursmonat(einnahme, ist, empfaenger, leistung, gezahlt.then_some(belegdatum))
        .map_err(|x| match x {
            crate::ausgaben::OhneKursmonat::IstOhneVereinnahmung => validation(
                "under Istversteuerung revenue in a foreign currency is converted at the rate of the month of receipt (§ 16 Abs. 6 Satz 2 UStG), which this capture does not record",
                "Bei Istversteuerung wird eine Einnahme in fremder Währung mit dem Kurs des Monats der Vereinnahmung umgerechnet (§ 16 Abs. 6 Satz 2 UStG); diesen Monat kennt die Erfassung nicht.",
            )
            .next("Capture it when it is paid (Wie bezahlt? bank or bar).")
            .next_de("Erfasse sie, wenn sie bezahlt ist (Wie bezahlt? Bank oder bar)."),
            crate::ausgaben::OhneKursmonat::IstEmpfaengerSchuldet => validation(
                "the rate month of tax you owe as recipient under Istversteuerung is not decided by this product",
                "Den Kursmonat für Steuer, die du als Leistungsempfänger bei Istversteuerung schuldest, legt dieses Produkt nicht fest.",
            )
            .next("That depends on your case. Decuma does not decide it. Capture the amounts in euro, month by month.")
            .next_de("Das hängt von deinem Fall ab. Decuma entscheidet das nicht. Erfasse die Beträge in Euro, Monat für Monat."),
        })?;
    let Some(k) = crate::waehrung::finden(ctx, &w, monat).await? else {
        return kurs_fehlt(ctx, e, betrieb, &w, monat).await.map(Umgerechnet::KursFehlt);
    };
    let um = |b: &mut Option<Betrag>| {
        if let Some(x) = b {
            *x = crate::ausgaben::umrechnen(*x, k.kurs);
        }
    };
    let mut betraege = vec![];
    for (i, z) in d.zeilen.iter_mut().enumerate() {
        let vorher = (z.netto, z.steuer, z.brutto);
        um(&mut z.netto);
        um(&mut z.steuer);
        um(&mut z.brutto);
        betraege.push(serde_json::json!({
            "zeile": i + 1, "netto": vorher.0, "steuer": vorher.1, "brutto": vorher.2,
            "netto_euro": z.netto, "steuer_euro": z.steuer, "brutto_euro": z.brutto,
        }));
    }
    um(&mut d.brutto);
    d.waehrung = None;
    Ok(Umgerechnet::Euro(Some((k, Value::Array(betraege)))))
}

/// A Beleg in a currency and month without a rate: the capture becomes the Vorschlag and the
/// Vorgang waits with the Rückfrage `kurs_fehlt`, answered by `exchange_rate.record`.
async fn kurs_fehlt(
    ctx: &mut Ctx,
    e: &Erfassung,
    betrieb: Uuid,
    w: &str,
    monat: chrono::NaiveDate,
) -> Result<Erfasst, Error> {
    let beleg = e.beleg_id.ok_or_else(journal::ohne_beleg)?;
    let v: Option<Option<Uuid>> = sqlx::query_scalar("select vorgang_id from beleg where id = $1")
        .bind(beleg)
        .fetch_optional(ctx.db())
        .await?;
    let v = v.ok_or_else(|| not_found("Beleg", "Diesen Beleg"))?;
    let vorgang = match e.vorgang_id.or(v) {
        Some(x) => x,
        None => eingang::vorgang_anlegen(ctx, betrieb).await?,
    };
    let (monat_text, monat_de) = (Sprache::En.monat(monat), DE.monat(monat));
    let offen: Option<Uuid> = sqlx::query_scalar(
        "select id from rueckfrage where vorgang_id = $1 and art = 'kurs_fehlt' and zustand = 'offen'",
    )
    .bind(vorgang)
    .fetch_optional(ctx.db())
    .await?;
    if let Some(r) = offen {
        return Err(Error::new(
            Code::Conflict,
            format!("no rate for {w} {monat_text}; the Vorgang waits for it"),
        )
        .de(format!(
            "Für {w} im {monat_de} fehlt der Kurs; der Vorgang wartet darauf."
        ))
        .next(format!(
            "Enter the rate of the official publication with exchange_rate.record (rueckfrage_id {r})."
        ))
        .next_de("Trag den Kurs der amtlichen Veröffentlichung in der offenen Rückfrage dieses Vorgangs ein."));
    }
    let begruendung = ctx.begruendung().map(str::to_owned);
    let belegdaten_id =
        eingang::belegdaten_schreiben(ctx, beleg, "person", &e.belegdaten.felder(), begruendung.as_deref()).await?;
    let mut vs = e.clone();
    vs.vorgang_id = Some(vorgang);
    sqlx::query("update vorgang set vorschlag = $2 where id = $1")
        .bind(vorgang)
        .bind(json(&Vorschlag {
            herkunft: vec![],
            grund: None,
            satz: format!("{}, {w}", e.belegdaten.aussteller.as_deref().unwrap_or("Beleg")),
            erfassung: vs,
        })?)
        .execute(ctx.db())
        .await?;
    let r = eingang::rueckfrage_anlegen(
        ctx,
        vorgang,
        "kurs_fehlt",
        &[],
        serde_json::json!({
            "frage_de": format!("Für {w} im {monat_de} ist kein Umrechnungskurs vorhanden. Trag den Monatsdurchschnittskurs des BMF ein."),
            "frage_en": format!("There is no exchange rate for {w} in {monat_text}. Enter the BMF monthly average rate."),
            "waehrung": w,
            "monat": format!("{:04}-{:02}", chrono::Datelike::year(&monat), chrono::Datelike::month(&monat)),
        }),
    )
    .await?;
    Ok(Erfasst {
        buchung_id: None,
        nummer: None,
        vorgang_id: vorgang,
        beleg_id: beleg,
        belegdaten_id,
        rueckfrage_id: Some(r),
    })
}

/// A Bewirtung: occasion and participants are required; the net amount splits into 70 percent
/// deductible (the Kategorie's Konto) and 30 percent not deductible (6644), the Vorsteuer stays in
/// full (§ 4 Abs. 5 Satz 1 Nr. 2, Abs. 7 EStG; § 15 Abs. 1a Satz 2 UStG; Abschnitt 15.6 Abs. 6 UStAE).
fn bewirtung_aufteilen(e: &Erfassung, zeilen: &mut Vec<Zeile>, nicht_abziehbar: String) -> Result<(), Error> {
    let ok = e
        .bewirtung
        .as_ref()
        .is_some_and(|b| !b.anlass.trim().is_empty() && b.teilnehmer.iter().any(|t| !t.trim().is_empty()));
    if !ok {
        return Err(validation(
            "a Bewirtung needs its occasion and participants (bewirtung: anlass, teilnehmer)",
            "Eine Bewirtung braucht Anlass und Teilnehmer (bewirtung: anlass, teilnehmer).",
        )
        .next("Enter occasion and participants; without a business occasion it is no business expense: close the Vorgang with grund privat.")
        .next_de("Trag Anlass und Teilnehmer ein; ohne geschäftlichen Anlass ist es keine Betriebsausgabe: erledige den Vorgang mit grund privat."));
    }
    let Some(i) = zeilen.iter().position(|z| z.rolle == Some(journal::Rolle::Basis)) else {
        return Ok(());
    };
    let (abziehbar, nicht) = crate::ausgaben::bewirtung(zeilen[i].betrag, Betrag::from(70));
    zeilen[i].betrag = abziehbar;
    if nicht > Betrag::ZERO {
        let mut n = zeilen[i].clone();
        n.konto = nicht_abziehbar;
        n.betrag = nicht;
        zeilen.insert(i + 1, n);
    }
    Ok(())
}
