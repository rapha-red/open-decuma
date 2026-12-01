//! Books 4 (#124): Fixkosten, recurring expenses from a contract (kb
//! buchfuehrung/dauerschuldverhaeltnis-vertrag-als-beleg.md). A series names Lieferant, Kategorie,
//! amount, interval, first date, end or none, and the contract as the Beleg of the whole series.
//! The run of a series never books: on each date it records the expected expense (a `Lauf`). The
//! payment (a Bankumsatz with the Lieferant's name and the amount) or the Beleg of the month
//! completes it, exactly once ("Folgen für die Software" Nr. 1 to 9).
//!
//! The pure rules come first; the Commands below read the database and call them.

use chrono::{Months, NaiveDate};
use decuma_core::Betrag;
use rust_decimal::RoundingStrategy;

use crate::serie::Intervall;

/// One rate as the contract (or a Nachtrag) states it: the gross amount and, where the contract
/// shows them separately, Entgelt and tax (§ 14 Abs. 4 Satz 1 Nr. 7 und 8 UStG).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rate {
    pub brutto: Betrag,
    pub netto: Option<Betrag>,
    pub steuer: Option<Betrag>,
}

/// How a rate is booked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Behandlung {
    /// Entgelt as expense, the deductible tax as Vorsteuer (`abziehbar`), the rest of the gross
    /// amount stays expense.
    Vorsteuer { aufwand: Betrag, abziehbar: Betrag },
    /// No Vorsteuer: tax-exempt rent without the landlord's waiver, insurance (§ 4 Nr. 10 und 12
    /// UStG); the gross amount is expense. Versicherungsteuer is never Vorsteuer.
    Ohne,
    /// The Kategorie carries Vorsteuer but the contract shows no Entgelt and tax amount ("zuzüglich
    /// der gesetzlichen Umsatzsteuer", Abschnitt 15.2a Abs. 1 Satz 5 UStAE): nothing is booked on
    /// its own and the tax is never computed from the gross amount; a Rückfrage asks for the
    /// document.
    Ungeklaert,
}

fn cent(b: Betrag) -> Betrag {
    b.round_dp_with_strategy(2, RoundingStrategy::MidpointAwayFromZero)
}

/// The treatment of a rate. `vorsteuer` is whether the Kategorie has a key with Vorsteuer;
/// `satz` is the statutory rate of the rate's period in percent, when known. After a change of the
/// amount or the rate at most the tax shown and at most the statutory tax is deductible (§ 15
/// Abs. 1 Satz 1 Nr. 1 UStG, Abschnitt 15.2 Abs. 1 Satz 1 und 14c.1 Abs. 9 UStAE).
pub fn behandlung(r: &Rate, vorsteuer: bool, satz: Option<Betrag>) -> Behandlung {
    match (vorsteuer, r.netto, r.steuer) {
        (false, _, _) => Behandlung::Ohne,
        (true, Some(netto), Some(steuer)) => {
            let gesetzlich = satz.map(|s| cent(netto * s / Betrag::ONE_HUNDRED));
            let abziehbar = gesetzlich.map_or(steuer, |g| g.min(steuer));
            Behandlung::Vorsteuer {
                aufwand: r.brutto - abziehbar,
                abziehbar,
            }
        }
        (true, _, _) => Behandlung::Ungeklaert,
    }
}

/// The dates of a series from its first date on, within its end.
pub fn termine(erster: NaiveDate, intervall: Intervall, ende: Option<NaiveDate>) -> impl Iterator<Item = NaiveDate> {
    (0..)
        .map_while(move |k| erster.checked_add_months(Months::new(intervall.monate() * k)))
        .take_while(move |d| ende.is_none_or(|e| *d <= e))
}

/// The day the contract is a complete invoice for a rate (kb table "Zeitraum der Vorsteuer je
/// Rate"): when it names the period of every rate, the contract date; otherwise the period comes
/// from the payment document or the Beleg of the month (Abschnitt 14.5 Abs. 17 Satz 1 UStAE), so
/// the invoice is complete on the day that document is there. The Vorsteuer belongs to the period
/// in which this day and the rate's date first coincide (Abschnitt 15.2 Abs. 2 Satz 6 UStAE):
/// `termin.max(vollstaendig(..))`. The payment itself is no condition.
pub fn vollstaendig(vertragsdatum: NaiveDate, zeitraum_je_rate: bool, beleg_tag: NaiveDate) -> NaiveDate {
    if zeitraum_je_rate {
        vertragsdatum
    } else {
        vertragsdatum.max(beleg_tag)
    }
}

/// Whether the statutory tax of the rate's period (`satz` in percent) differs from the tax the
/// contract shows: a change of the rate the contract does not carry ("Folgen" Nr. 7; Abschnitt
/// 12.1 Abs. 4 UStAE). Warned, and a document with the new rate is asked for.
pub fn satz_weicht_ab(r: &Rate, satz: Option<Betrag>) -> bool {
    matches!((r.netto, r.steuer, satz), (Some(n), Some(st), Some(s)) if cent(n * s / Betrag::ONE_HUNDRED) != st)
}

/// Whether a payment of `betrag` completes the expected expense of `rate`: the agreed amount, or
/// after a change of the rate the Entgelt plus the statutory tax. Another amount is a Rückfrage
/// whether the contract changed ("Folgen" Nr. 4).
pub fn passt(r: &Rate, betrag: Betrag, satz: Option<Betrag>) -> bool {
    r.brutto == betrag
        || (satz_weicht_ab(r, satz)
            && r.netto
                .zip(satz)
                .is_some_and(|(n, s)| n + cent(n * s / Betrag::ONE_HUNDRED) == betrag))
}

/// A one-off deviation the person confirmed (Rückfrage "Betrag weicht vom Vertrag ab"): the paid
/// gross amount is booked once; Vorsteuer at most the tax the contract shows and at most the
/// statutory tax in the paid amount at `satz` percent (§ 15 Abs. 1 Satz 1 Nr. 1 UStG, Abschnitt
/// 14c.1 Abs. 9 und 15.2 Abs. 1 Satz 1 UStAE).
pub fn einmalig(r: &Rate, vorsteuer: bool, betrag: Betrag, satz: Betrag) -> Behandlung {
    match behandlung(r, vorsteuer, None) {
        Behandlung::Vorsteuer { abziehbar, .. } => {
            let a = cent(betrag * satz / (Betrag::ONE_HUNDRED + satz)).min(abziehbar);
            Behandlung::Vorsteuer {
                aufwand: betrag - a,
                abziehbar: a,
            }
        }
        x => x,
    }
}

// ---------- the series in the database ----------

use decuma_commands::liste::{Liste, Listenabfrage, Spalten};
use decuma_commands::{Actor, Code, Command, Ctx, Error, Freigabeklasse, Kind};
use decuma_core::Uuid;
use serde::{Deserialize, Serialize};

use crate::automatik::{Ausgelassen, Posten};
use crate::journal::{self, Basis, Neu, Seite};
use crate::regeln::{self, KategorieRegel, Tage};
use crate::{betrieb, eingang, not_found, partner, validation};

use decuma_commands::konflikt;

#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FixkostenEingabe {
    #[serde(default)]
    pub betrieb_id: Option<Uuid>,
    /// The Geschäftspartner with the role lieferant.
    #[serde(rename = "supplier_id")]
    pub lieferant_id: Uuid,
    /// An expense Kategorie (category.list): its Konto and Steuerschlüssel.
    #[serde(rename = "category")]
    pub kategorie: String,
    pub brutto: Betrag,
    /// Entgelt and tax amount, only as the contract shows them separately (§ 14 Abs. 4 Satz 1
    /// Nr. 7 und 8 UStG). Without them no Vorsteuer is taken.
    #[serde(default)]
    pub netto: Option<Betrag>,
    #[serde(default)]
    pub steuer: Option<Betrag>,
    /// The tax rate the contract shows, in percent (§ 14 Abs. 4 Satz 1 Nr. 8 UStG).
    #[serde(default)]
    pub steuersatz: Option<Betrag>,
    /// What else the contract states, with the fields of an Eingangsrechnung.
    #[serde(default)]
    pub angaben: Angaben,
    pub intervall: Intervall,
    pub erster_termin: NaiveDate,
    /// The last day of the contract; none for an open-ended one.
    #[serde(default)]
    #[serde(rename = "end")]
    pub ende: Option<NaiveDate>,
    /// The contract, the Beleg of the whole series.
    pub vertrag_beleg_id: Uuid,
    pub vertragsdatum: NaiveDate,
    /// "Nennt der Vertrag für jede Rate den Monat oder Zeitraum, für den sie gilt?" Yes for a
    /// schedule of the rates or "für den jeweiligen Kalendermonat"; no when it names only amount and
    /// due day. Unanswered, the Vorsteuer of an unpaid rate waits.
    #[serde(default)]
    pub zeitraum_je_rate: Option<bool>,
}

// Internal: § 14 Abs. 4 Satz 1 Nr. 1, 2, 4 und 5 UStG; kb table "Der Vertrag als Rechnung: Prüfung je Angabe"
/// The statements of a contract besides its amounts, with the fields of an Eingangsrechnung (§ 14
/// Abs. 4 Satz 1 Nr. 1, 2, 4 und 5 UStG). A statement the contract does not show stays empty.
#[derive(Clone, Debug, Default, Deserialize, Serialize, schemars::JsonSchema)]
#[schemars(rename = "FixkostenAngaben")]
#[serde(deny_unknown_fields)]
pub struct Angaben {
    #[serde(default)]
    #[serde(rename = "issuer_postal_address", alias = "aussteller_anschrift")]
    pub aussteller_anschrift: Option<String>,
    /// The Lieferant's Steuernummer or USt-IdNr..
    #[serde(default)]
    #[serde(rename = "issuer_steuernummer", alias = "aussteller_steuernummer")]
    pub aussteller_steuernummer: Option<String>,
    #[serde(default)]
    pub empfaenger: Option<String>,
    #[serde(default)]
    #[serde(rename = "recipient_postal_address", alias = "empfaenger_anschrift")]
    pub empfaenger_anschrift: Option<String>,
    /// The contract's unique number (contract, object or tenant number).
    #[serde(default)]
    pub rechnungsnummer: Option<String>,
    /// Kind and extent of the service.
    #[serde(default)]
    pub leistung: Option<String>,
}

/// The statements the contract lacks for the Vorsteuer, by the codes of the check of an
/// Eingangsrechnung; the time of the service is no defect, since a payment document or the Beleg
/// of the month names the period of each rate (Abschnitt 14.5 Abs. 17 Satz 1 UStAE).
fn fehlende(
    lieferant: &str,
    a: &Angaben,
    datum: NaiveDate,
    r: &Rate,
    satz: Option<Betrag>,
    kleinbetrag: Betrag,
) -> Vec<crate::rechnungspruefung::Pruefung> {
    use crate::erfassung::{BelegdatenEingabe, ZeileErfassung};
    let e = BelegdatenEingabe {
        belegart: Some(eingang::Belegart::Vertrag),
        aussteller: Some(lieferant.to_string()),
        belegdatum: Some(datum),
        rechnungsnummer: a.rechnungsnummer.clone(),
        aussteller_anschrift: a.aussteller_anschrift.clone(),
        aussteller_steuernummer: a.aussteller_steuernummer.clone(),
        empfaenger: a.empfaenger.clone(),
        empfaenger_anschrift: a.empfaenger_anschrift.clone(),
        leistung: a.leistung.clone(),
        brutto: Some(r.brutto),
        zeilen: vec![ZeileErfassung {
            netto: r.netto,
            steuer: r.steuer,
            steuersatz: satz,
            brutto: Some(r.brutto),
            ..Default::default()
        }],
        ..Default::default()
    };
    crate::rechnungspruefung::pruefen(&e.felder(), r.brutto, kleinbetrag)
        .pruefungen
        .into_iter()
        .filter(|p| !p.ok && p.code != "leistungszeitpunkt")
        .collect()
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct FixLauf {
    pub lauf_id: Uuid,
    pub termin: NaiveDate,
    pub brutto: Betrag,
    /// erwartet or erfuellt.
    #[serde(rename = "state")]
    pub zustand: String,
    pub buchung_id: Option<Uuid>,
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct Fixkosten {
    #[serde(rename = "recurring_expense_id")]
    pub fixkosten_id: Uuid,
    pub betrieb_id: Uuid,
    #[serde(rename = "supplier_id")]
    pub lieferant_id: Uuid,
    #[serde(rename = "supplier")]
    pub lieferant: String,
    #[serde(rename = "category")]
    pub kategorie: String,
    pub intervall: Intervall,
    pub erster_termin: NaiveDate,
    #[serde(rename = "end")]
    pub ende: Option<NaiveDate>,
    pub vertrag_beleg_id: Uuid,
    pub vertragsdatum: NaiveDate,
    /// The answer whether the contract names the period of each rate; null while unanswered.
    pub zeitraum_je_rate: Option<bool>,
    pub angaben: Angaben,
    /// The statements an invoice needs that the contract lacks (codes of the check of an
    /// Eingangsrechnung); while one is missing no Vorsteuer is taken from the contract.
    pub fehlende_angaben: Vec<String>,
    /// Documents that supplement the contract (Nachtrag, statement of the Steuernummer).
    pub weitere_belege: Vec<Uuid>,
    /// The amount of the next rate (or of the last one of an ended series).
    pub brutto: Betrag,
    pub netto: Option<Betrag>,
    pub steuer: Option<Betrag>,
    pub steuersatz: Option<Betrag>,
    /// aktiv, pausiert or beendet.
    #[serde(rename = "state")]
    pub zustand: String,
    /// Why the series is paused (`downgrade`), else null.
    #[serde(rename = "paused_by")]
    pub pausiert_durch: Option<String>,
    pub naechster_termin: Option<NaiveDate>,
    pub naechste_termine: Vec<NaiveDate>,
    pub laeufe: Vec<FixLauf>,
    /// Dates before this day are not caught up (set on resuming).
    #[serde(skip)]
    ab: Option<NaiveDate>,
    #[serde(skip)]
    betraege: Vec<Stand>,
    /// The Kategorie carries Vorsteuer.
    #[serde(skip)]
    vorsteuer: bool,
    /// The limit of a small-amount invoice on the day of the contract.
    #[serde(skip)]
    kleinbetrag: Betrag,
}

/// One row of fixkosten_betrag.
#[derive(Clone, Debug)]
struct Stand {
    ab: NaiveDate,
    rate: Rate,
    satz: Option<Betrag>,
    beleg_id: Uuid,
    datum: NaiveDate,
}

impl Fixkosten {
    fn stand(&self, termin: NaiveDate) -> &Stand {
        self.betraege
            .iter()
            .rev()
            .find(|s| s.ab <= termin)
            .unwrap_or(&self.betraege[0])
    }
    /// The statements the contract (with the document of the rate) lacks for the Vorsteuer of a
    /// rate; none for a Kategorie without Vorsteuer.
    fn fehlt(&self, s: &Stand) -> Vec<crate::rechnungspruefung::Pruefung> {
        if !self.vorsteuer {
            return vec![];
        }
        fehlende(
            &self.lieferant,
            &self.angaben,
            self.vertragsdatum,
            &s.rate,
            s.satz,
            self.kleinbetrag,
        )
    }
    /// The treatment of a rate: while a statement is missing, nothing is booked on its own.
    fn behandeln(&self, s: &Stand) -> Behandlung {
        if self.vorsteuer && !self.fehlt(s).is_empty() {
            Behandlung::Ungeklaert
        } else {
            behandlung(&s.rate, self.vorsteuer, None)
        }
    }
    fn faellige(&self, bis: NaiveDate) -> impl Iterator<Item = NaiveDate> + '_ {
        termine(self.erster_termin, self.intervall, self.ende)
            .take_while(move |d| *d <= bis)
            .filter(|d| self.ab.is_none_or(|a| *d >= a) && !self.laeufe.iter().any(|l| l.termin == *d))
    }
}

type Row = (
    Uuid,
    Uuid,
    Uuid,
    String,
    String,
    String,
    NaiveDate,
    Option<NaiveDate>,
    Uuid,
    NaiveDate,
    Option<bool>,
    Vec<Uuid>,
    serde_json::Value,
);

type BetragRow = (
    Uuid,
    NaiveDate,
    Betrag,
    Option<Betrag>,
    Option<Betrag>,
    Uuid,
    NaiveDate,
    Option<Betrag>,
);

async fn alle(ctx: &mut Ctx, nur: Option<Uuid>) -> Result<Vec<Fixkosten>, Error> {
    let rows: Vec<Row> = sqlx::query_as(
        "select f.id, f.betrieb_id, f.lieferant_id, g.name, f.kategorie, f.intervall, f.erster_termin, f.ende,
           f.vertrag_beleg_id, f.vertragsdatum, f.zeitraum_je_rate, f.weitere_belege, f.angaben
         from fixkosten f join geschaeftspartner g on g.id = f.lieferant_id
         where $1::uuid is null or f.id = $1 order by f.erstellt_am, f.id",
    )
    .bind(nur)
    .fetch_all(ctx.db())
    .await?;
    let betraege: Vec<BetragRow> = sqlx::query_as(
        "select fixkosten_id, ab, brutto, netto, steuer, beleg_id, datum, steuersatz from fixkosten_betrag order by ab, am",
    )
    .fetch_all(ctx.db())
    .await?;
    let laeufe: Vec<(Uuid, Uuid, NaiveDate, Option<Uuid>)> =
        sqlx::query_as("select id, fixkosten_id, termin, buchung_id from fixkosten_lauf order by termin")
            .fetch_all(ctx.db())
            .await?;
    let pausen: Vec<(Uuid, Option<String>, Option<NaiveDate>)> =
        sqlx::query_as("select id, pausiert_durch, ab from fixkosten")
            .fetch_all(ctx.db())
            .await?;
    let heute = ctx.heute();
    let mut out = vec![];
    for r in rows {
        let mut f = Fixkosten {
            fixkosten_id: r.0,
            betrieb_id: r.1,
            lieferant_id: r.2,
            lieferant: r.3,
            kategorie: r.4,
            intervall: partner::aus_text(&r.5)?,
            erster_termin: r.6,
            ende: r.7,
            vertrag_beleg_id: r.8,
            vertragsdatum: r.9,
            zeitraum_je_rate: r.10,
            fehlende_angaben: vec![],
            weitere_belege: r.11,
            angaben: serde_json::from_value(r.12).map_err(crate::internal)?,
            vorsteuer: false,
            kleinbetrag: Betrag::ZERO,
            brutto: Betrag::ZERO,
            netto: None,
            steuer: None,
            steuersatz: None,
            zustand: String::new(),
            pausiert_durch: None,
            ab: None,
            naechster_termin: None,
            naechste_termine: vec![],
            laeufe: vec![],
            betraege: betraege
                .iter()
                .filter(|b| b.0 == r.0)
                .map(|b| Stand {
                    ab: b.1,
                    rate: Rate {
                        brutto: b.2,
                        netto: b.3,
                        steuer: b.4,
                    },
                    beleg_id: b.5,
                    datum: b.6,
                    satz: b.7,
                })
                .collect(),
        };
        f.laeufe = laeufe
            .iter()
            .filter(|l| l.1 == r.0)
            .map(|l| FixLauf {
                lauf_id: l.0,
                termin: l.2,
                brutto: f.stand(l.2).rate.brutto,
                zustand: if l.3.is_some() { "erfuellt" } else { "erwartet" }.into(),
                buchung_id: l.3,
            })
            .collect();
        let naechste: Vec<NaiveDate> = termine(f.erster_termin, f.intervall, f.ende)
            .filter(|d| *d > heute && !f.laeufe.iter().any(|l| l.termin == *d))
            .take(3)
            .collect();
        f.naechster_termin = naechste.first().copied();
        if let Some(p) = pausen.iter().find(|p| p.0 == r.0) {
            (f.pausiert_durch, f.ab) = (p.1.clone(), p.2);
        }
        f.zustand = if f.pausiert_durch.is_some() {
            "pausiert"
        } else if f.naechster_termin.is_some() || f.faellige(heute).next().is_some() {
            "aktiv"
        } else {
            "beendet"
        }
        .into();
        let s = f.stand(f.naechster_termin.unwrap_or(NaiveDate::MAX)).clone();
        (f.brutto, f.netto, f.steuer, f.steuersatz) = (s.rate.brutto, s.rate.netto, s.rate.steuer, s.satz);
        f.vorsteuer = kategorie(ctx, &f.kategorie, f.erster_termin).await?.1;
        f.kleinbetrag = crate::rechnungspruefung::kleinbetrag_grenze(ctx, f.vertragsdatum).await?;
        f.fehlende_angaben = f.fehlt(&s).into_iter().map(|p| p.code.to_string()).collect();
        f.naechste_termine = naechste;
        out.push(f);
    }
    Ok(out)
}

async fn eine(ctx: &mut Ctx, id: Uuid) -> Result<Fixkosten, Error> {
    alle(ctx, Some(id))
        .await?
        .pop()
        .ok_or_else(|| not_found("Fixkosten", "Diese wiederkehrende Ausgabe"))
}

/// The expense Kategorie and whether it carries Vorsteuer.
async fn kategorie(ctx: &mut Ctx, key: &str, tag: NaiveDate) -> Result<(KategorieRegel, bool), Error> {
    let (_, kats) = regeln::kategorien(ctx, tag).await?;
    let k = kats
        .into_iter()
        .find(|k| k.schluessel == key && k.richtung == "ausgabe")
        .ok_or_else(|| {
            validation(
                format!("{key} is no expense Kategorie"),
                format!("{key} ist keine Kategorie für Ausgaben."),
            )
            .next("Choose one of category.list with richtung ausgabe.")
            .next_de("Wähle eine Kategorie für Ausgaben aus der Liste.")
        })?;
    let vorsteuer = k.steuerschluessel.values().any(|s| s != "VST_KEINE");
    Ok((k, vorsteuer))
}

/// Checks a rate against its Kategorie: Entgelt and tax add up to the gross amount; a Kategorie
/// without Vorsteuer takes no tax amount or rate; a rate shown needs a key of the Kategorie.
fn rate_pruefen(r: &Rate, satz: Option<Betrag>, k: &KategorieRegel, vorsteuer: bool) -> Result<(), Error> {
    if r.brutto <= Betrag::ZERO {
        return Err(validation("brutto must be positive", "Der Betrag muss positiv sein."));
    }
    if !vorsteuer && (r.netto.is_some() || r.steuer.is_some() || satz.is_some()) {
        return Err(validation(
            format!(
                "the Kategorie {} carries no Vorsteuer; leave netto, steuer and steuersatz out",
                k.schluessel
            ),
            format!(
                "Die Kategorie {} hat keine Vorsteuer; lass Netto, Steuer und Steuersatz weg.",
                k.schluessel
            ),
        ));
    }
    match (r.netto, r.steuer) {
        (Some(n), Some(s)) if n + s != r.brutto => Err(validation(
            format!("netto {n} and steuer {s} do not add up to brutto {}", r.brutto),
            {
                let de = decuma_commands::Sprache::De;
                format!(
                    "Netto {} und Steuer {} ergeben nicht den Bruttobetrag {}.",
                    de.eur(n),
                    de.eur(s),
                    de.eur(r.brutto)
                )
            },
        )),
        (Some(_), None) | (None, Some(_)) => Err(validation(
            "give netto and steuer together, as the contract shows them",
            "Gib Netto und Steuer zusammen an, wie der Vertrag sie ausweist.",
        )),
        _ => match satz.map(|s| s.normalize().to_string()) {
            Some(s) if !k.steuerschluessel.contains_key(&s) => Err(validation(
                format!("the Kategorie {} has no key for {s} percent", k.schluessel),
                format!("Die Kategorie {} hat keinen Schlüssel für {s} Prozent.", k.schluessel),
            )),
            _ => Ok(()),
        },
    }
}

async fn beleg_da(ctx: &mut Ctx, id: Uuid) -> Result<Option<Uuid>, Error> {
    let v: Option<Option<Uuid>> = sqlx::query_scalar("select vorgang_id from beleg where id = $1")
        .bind(id)
        .fetch_optional(ctx.db())
        .await?;
    v.ok_or_else(|| not_found("Beleg", "Diesen Beleg"))
}

/// Closes the Vorgang of a Beleg that became evidence of a series.
async fn beleg_erledigen(ctx: &mut Ctx, vorgang: Option<Uuid>, grund: &str) -> Result<(), Error> {
    if let Some(v) = vorgang {
        let z: String = sqlx::query_scalar("select zustand from vorgang where id = $1")
            .bind(v)
            .fetch_one(ctx.db())
            .await?;
        if z != "gebucht" && z != "erledigt_ohne_buchung" {
            eingang::erledigen(ctx, v, grund, None).await?;
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn betrag_schreiben(
    ctx: &mut Ctx,
    id: Uuid,
    ab: NaiveDate,
    r: &Rate,
    satz: Option<Betrag>,
    beleg: Uuid,
    datum: NaiveDate,
) -> Result<(), Error> {
    sqlx::query(
        "insert into fixkosten_betrag (mandant_id, id, fixkosten_id, ab, brutto, netto, steuer, steuersatz, beleg_id, datum, am)
         values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)",
    )
    .bind(ctx.target.id())
    .bind(Uuid::new_v4())
    .bind(id)
    .bind(ab)
    .bind(r.brutto)
    .bind(r.netto)
    .bind(r.steuer)
    .bind(satz)
    .bind(beleg)
    .bind(datum)
    .bind(ctx.now)
    .execute(ctx.db())
    .await?;
    Ok(())
}

/// The open Rückfrage of a series (art, series id): (Rückfrage, Vorgang).
async fn offene_rueckfrage(
    ctx: &mut Ctx,
    art: &str,
    schluessel: &str,
    id: Uuid,
) -> Result<Option<(Uuid, Uuid)>, Error> {
    Ok(sqlx::query_as(
        "select id, vorgang_id from rueckfrage where art = $1 and zustand = 'offen' and bezug->>$2 = $3::text limit 1",
    )
    .bind(art)
    .bind(schluessel)
    .bind(id.to_string())
    .fetch_optional(ctx.db())
    .await?)
}

/// Settles a Rückfrage of a series with the answer given through its own Command.
async fn rueckfrage_schliessen(ctx: &mut Ctx, rueckfrage: Uuid, vorgang: Uuid, antwort: &str) -> Result<(), Error> {
    sqlx::query("update rueckfrage set zustand = 'beantwortet', antwort = $2, beantwortet_am = $3 where id = $1")
        .bind(rueckfrage)
        .bind(antwort)
        .bind(ctx.now)
        .execute(ctx.db())
        .await?;
    eingang::erledigen(ctx, vorgang, "rueckfrage_beantwortet", None).await
}

/// The Rückfrage of the kb table "Der Vertrag als Rechnung: Prüfung je Angabe": while the contract
/// (with the document of the next rate) lacks a statement the Vorsteuer needs, one open Rückfrage
/// `fixkosten_angabe_fehlt` names what is missing and asks for the document; it is settled when
/// nothing is missing any more. Returns what is missing.
async fn angaben_rueckfrage(ctx: &mut Ctx, f: &Fixkosten) -> Result<(), Error> {
    let s = f.stand(f.naechster_termin.unwrap_or(NaiveDate::MAX)).clone();
    let fehlt = f.fehlt(&s);
    let offen = offene_rueckfrage(ctx, "fixkosten_angabe_fehlt", "fixkosten_id", f.fixkosten_id).await?;
    match (fehlt.is_empty(), offen) {
        (true, Some((r, v))) => rueckfrage_schliessen(ctx, r, v, "ergaenzt").await,
        (false, None) => {
            let liste: Vec<String> = fehlt.iter().map(|p| format!("{} ({})", p.angabe, p.norm)).collect();
            let dokument = if fehlt.iter().any(|p| p.code == "steuernummer_leistender") {
                "ein ergänzendes Dokument, auf das der Vertrag hinweist (zum Beispiel ein Schreiben mit der Steuernummer), einen Nachtrag oder eine Dauerrechnung"
            } else {
                "einen Nachtrag, eine Dauerrechnung oder eine Rechnung je Rate"
            };
            let de = format!(
                "Der Vertrag mit {} nennt nicht: {}. Ohne diese Angaben gibt es aus dem Vertrag keine Vorsteuer, und keine Rate wird von selbst gebucht. Bitte fordere {dokument} an.",
                f.lieferant,
                liste.join("; ")
            );
            ctx.warn(
                "contract_input_missing",
                &format!(
                    "The contract with {} lacks: {}. No Vorsteuer is taken from it and no rate is booked on its own until a document supplies it.",
                    f.lieferant,
                    liste.join("; ")
                ),
                &de,
            );
            let v = eingang::vorgang_anlegen(ctx, f.betrieb_id).await?;
            eingang::rueckfrage_anlegen(
                ctx,
                v,
                "fixkosten_angabe_fehlt",
                &["ergaenzt"],
                serde_json::json!({
                    "fixkosten_id": f.fixkosten_id.to_string(),
                    "fehlt": fehlt.iter().map(|p| p.code).collect::<Vec<_>>(),
                    "zeile": format!("Vertrag {}: Angaben fehlen", f.lieferant),
                    "frage_de": de,
                    "frage_en": format!("The contract with {} lacks: {}. Please request the document that supplies it.", f.lieferant, liste.join("; ")),
                }),
            )
            .await?;
            Ok(())
        }
        _ => Ok(()),
    }
}

pub struct Anlegen;

impl Command for Anlegen {
    const NAME: &'static str = "recurring_expense.create";
    const DESCRIPTION: &'static str = "Create a recurring expense from a contract: Lieferant, Kategorie, amount (netto, steuer and steuersatz only as the contract shows them), interval (monat, quartal, jahr), first date, end or none, the contract as the Beleg of the whole series with its statements (angaben, the fields of an Eingangsrechnung), and the answer whether it names the period of each rate. A missing statement the Vorsteuer needs raises the question fixkosten_angabe_fehlt. The run never books; a payment or the Beleg of the month completes each rate.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    /// Books nothing itself: it makes the document the evidence every later rate is booked with.
    const BOOKS_BELEGE: bool = true;
    type Payload = FixkostenEingabe;
    type Output = Fixkosten;
    async fn handle(e: FixkostenEingabe, ctx: &mut Ctx) -> Result<Fixkosten, Error> {
        let b = betrieb(ctx, e.betrieb_id).await?;
        let l = partner::einer(ctx, e.lieferant_id).await?;
        if !l.rollen.contains(&partner::PartnerRolle::Lieferant) {
            return Err(validation(
                format!("{} is no Lieferant", l.name),
                format!("{} ist kein Lieferant.", l.name),
            ));
        }
        if e.ende.is_some_and(|x| x < e.erster_termin) {
            return Err(validation(
                "the end lies before the first date",
                "Das Ende liegt vor dem ersten Termin.",
            ));
        }
        let rate = Rate {
            brutto: e.brutto,
            netto: e.netto,
            steuer: e.steuer,
        };
        let (k, vst) = kategorie(ctx, &e.kategorie, e.erster_termin).await?;
        rate_pruefen(&rate, e.steuersatz, &k, vst)?;
        let vorgang = beleg_da(ctx, e.vertrag_beleg_id).await?;
        let id = Uuid::new_v4();
        sqlx::query(
            "insert into fixkosten (mandant_id, id, betrieb_id, lieferant_id, kategorie, intervall, erster_termin, ende,
               vertrag_beleg_id, vertragsdatum, zeitraum_je_rate, angaben, erstellt_am)
             values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13)",
        )
        .bind(ctx.target.id())
        .bind(id)
        .bind(b)
        .bind(e.lieferant_id)
        .bind(&e.kategorie)
        .bind(partner::text_von(&e.intervall))
        .bind(e.erster_termin)
        .bind(e.ende)
        .bind(e.vertrag_beleg_id)
        .bind(e.vertragsdatum)
        .bind(e.zeitraum_je_rate)
        .bind(crate::json(&e.angaben)?)
        .bind(ctx.now)
        .execute(ctx.db())
        .await?;
        betrag_schreiben(
            ctx,
            id,
            e.erster_termin,
            &rate,
            e.steuersatz,
            e.vertrag_beleg_id,
            e.vertragsdatum,
        )
        .await?;
        // The contract waits in the Eingang no longer: it is the Beleg of the series.
        beleg_erledigen(ctx, vorgang, "fixkosten_vertrag").await?;
        crate::serie::takt_melden(ctx).await?;
        let f = eine(ctx, id).await?;
        angaben_rueckfrage(ctx, &f).await?;
        Ok(f)
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[schemars(rename = "FixkostenAendernPayload")]
#[serde(deny_unknown_fields)]
pub struct AendernPayload {
    #[serde(rename = "recurring_expense_id")]
    pub fixkosten_id: Uuid,
    /// The new amount of a rate; absent when only the answer `zeitraum_je_rate` is given.
    #[serde(default)]
    pub brutto: Option<Betrag>,
    #[serde(default)]
    pub netto: Option<Betrag>,
    #[serde(default)]
    pub steuer: Option<Betrag>,
    #[serde(default)]
    pub steuersatz: Option<Betrag>,
    /// The first rate the change applies to; default the next rate not run yet. A rate already
    /// completed never changes.
    #[serde(default)]
    pub ab: Option<NaiveDate>,
    /// The Nachtrag or Dauerrechnung that states the new amount, and its date; default the
    /// contract. A Nachtrag becomes a further Beleg of the contract.
    #[serde(default)]
    pub beleg_id: Option<Uuid>,
    #[serde(default)]
    pub belegdatum: Option<NaiveDate>,
    /// The answer whether the contract names the period of each rate.
    #[serde(default)]
    pub zeitraum_je_rate: Option<bool>,
}

pub struct Aendern;

impl Command for Aendern {
    const NAME: &'static str = "recurring_expense.update";
    const DESCRIPTION: &'static str = "Change the amount of a recurring expense from the next rate on (or from the rate `ab` a Nachtrag names, if it is not completed yet); earlier rates stay. With the Nachtrag as beleg_id its Entgelt, rate and tax carry the Vorsteuer, and a payment waiting with that amount can be linked. Also takes the answer zeitraum_je_rate.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    /// A payment that waited with the amount is linked and its rate booked.
    const BOOKS_BELEGE: bool = true;
    type Payload = AendernPayload;
    type Output = Fixkosten;
    async fn handle(p: AendernPayload, ctx: &mut Ctx) -> Result<Fixkosten, Error> {
        aendern(ctx, p).await
    }
}

pub(crate) async fn aendern(ctx: &mut Ctx, p: AendernPayload) -> Result<Fixkosten, Error> {
    let f = eine(ctx, p.fixkosten_id).await?;
    if let Some(z) = p.zeitraum_je_rate {
        sqlx::query("update fixkosten set zeitraum_je_rate = $2 where id = $1")
            .bind(f.fixkosten_id)
            .bind(z)
            .execute(ctx.db())
            .await?;
    }
    let Some(brutto) = p.brutto else {
        if p.zeitraum_je_rate.is_none() {
            return Err(validation(
                "give the new amount (brutto) or the answer zeitraum_je_rate",
                "Gib den neuen Betrag oder die Antwort zum Zeitraum je Rate an.",
            ));
        }
        return eine(ctx, f.fixkosten_id).await;
    };
    let rate = Rate {
        brutto,
        netto: p.netto,
        steuer: p.steuer,
    };
    let heute = ctx.heute();
    let naechster =
        termine(f.erster_termin, f.intervall, f.ende).find(|d| *d > heute && !f.laeufe.iter().any(|l| l.termin == *d));
    let ab =
        p.ab.or(naechster)
            .ok_or_else(|| konflikt("the series has no rate left", "Die Serie hat keine offene Rate mehr."))?;
    if let Some(l) = f.laeufe.iter().find(|l| l.termin >= ab && l.buchung_id.is_some()) {
        return Err(konflikt(
            format!(
                "the rate of {} is completed already; a change applies from a later rate",
                l.termin
            ),
            format!(
                "Die Rate vom {} ist schon erfüllt; eine Änderung gilt ab einer späteren Rate.",
                crate::rechnung::datum_text(l.termin)
            ),
        ));
    }
    if !termine(f.erster_termin, f.intervall, f.ende).any(|d| d == ab) {
        return Err(validation(
            format!("{ab} is no date of this series"),
            format!("Der {} ist kein Termin dieser Serie.", crate::rechnung::datum_text(ab)),
        ));
    }
    let (k, vst) = kategorie(ctx, &f.kategorie, ab).await?;
    rate_pruefen(&rate, p.steuersatz, &k, vst)?;
    let beleg = match p.beleg_id {
        Some(b) => {
            let v = beleg_da(ctx, b).await?;
            beleg_erledigen(ctx, v, "fixkosten_vertrag").await?;
            sqlx::query("update fixkosten set weitere_belege = array_append(weitere_belege, $2) where id = $1 and not $2 = any(weitere_belege)")
                .bind(f.fixkosten_id)
                .bind(b)
                .execute(ctx.db())
                .await?;
            b
        }
        None => f.vertrag_beleg_id,
    };
    let datum = p
        .belegdatum
        .unwrap_or(if p.beleg_id.is_some() { heute } else { f.vertragsdatum });
    betrag_schreiben(ctx, f.fixkosten_id, ab, &rate, p.steuersatz, beleg, datum).await?;
    let f = eine(ctx, f.fixkosten_id).await?;
    angaben_rueckfrage(ctx, &f).await?;
    crate::abgleich::fixkosten_zuordnen(ctx).await?;
    eine(ctx, f.fixkosten_id).await
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ErgaenzenPayload {
    #[serde(rename = "recurring_expense_id")]
    pub fixkosten_id: Uuid,
    /// The document that supplies the statements (a letter with the Steuernummer, a Nachtrag).
    pub beleg_id: Uuid,
    /// The statements it supplies; the others stay.
    pub angaben: Angaben,
}

pub struct AngabenErgaenzen;

impl Command for AngabenErgaenzen {
    const NAME: &'static str = "recurring_expense.supplement_inputs";
    const DESCRIPTION: &'static str = "Supplement the statements of a contract with a further document (§ 31 Abs. 1 UStDV): its statements are added, the document becomes a further Beleg of the contract, and the question fixkosten_angabe_fehlt is settled when nothing is missing any more.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    /// A payment that waited for the statements is linked and its rate booked.
    const BOOKS_BELEGE: bool = true;
    type Payload = ErgaenzenPayload;
    type Output = Fixkosten;
    async fn handle(p: ErgaenzenPayload, ctx: &mut Ctx) -> Result<Fixkosten, Error> {
        let f = eine(ctx, p.fixkosten_id).await?;
        let v = beleg_da(ctx, p.beleg_id).await?;
        beleg_erledigen(ctx, v, "fixkosten_vertrag").await?;
        let a = f.angaben.clone();
        let n = p.angaben;
        let neu = Angaben {
            aussteller_anschrift: n.aussteller_anschrift.or(a.aussteller_anschrift),
            aussteller_steuernummer: n.aussteller_steuernummer.or(a.aussteller_steuernummer),
            empfaenger: n.empfaenger.or(a.empfaenger),
            empfaenger_anschrift: n.empfaenger_anschrift.or(a.empfaenger_anschrift),
            rechnungsnummer: n.rechnungsnummer.or(a.rechnungsnummer),
            leistung: n.leistung.or(a.leistung),
        };
        sqlx::query(
            "update fixkosten set angaben = $2, weitere_belege = case when $3 = any(weitere_belege) then weitere_belege
               else array_append(weitere_belege, $3) end where id = $1",
        )
        .bind(f.fixkosten_id)
        .bind(crate::json(&neu)?)
        .bind(p.beleg_id)
        .execute(ctx.db())
        .await?;
        let f = eine(ctx, f.fixkosten_id).await?;
        angaben_rueckfrage(ctx, &f).await?;
        crate::abgleich::fixkosten_zuordnen(ctx).await?;
        eine(ctx, f.fixkosten_id).await
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[schemars(rename = "FixkostenBeendenPayload")]
#[serde(deny_unknown_fields)]
pub struct BeendenPayload {
    #[serde(rename = "recurring_expense_id")]
    pub fixkosten_id: Uuid,
    /// The last day of the contract.
    #[serde(rename = "end")]
    pub ende: NaiveDate,
}

pub struct Beenden;

impl Command for Beenden {
    const NAME: &'static str = "recurring_expense.end";
    const ANHALTEN: bool = true;
    const DESCRIPTION: &'static str = "End a recurring expense on the last day of the contract: no rate after it is expected; a later payment to the Lieferant is no rate and is presented.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = BeendenPayload;
    type Output = Fixkosten;
    async fn handle(p: BeendenPayload, ctx: &mut Ctx) -> Result<Fixkosten, Error> {
        let f = eine(ctx, p.fixkosten_id).await?;
        if let Some(l) = f.laeufe.iter().find(|l| l.termin > p.ende) {
            return Err(konflikt(
                format!(
                    "the rate of {} is recorded already; the end lies on or after it",
                    l.termin
                ),
                format!(
                    "Die Rate vom {} ist schon erfasst; das Ende liegt an oder nach ihr.",
                    crate::rechnung::datum_text(l.termin)
                ),
            ));
        }
        if p.ende < f.erster_termin {
            return Err(validation(
                "the end lies before the first date",
                "Das Ende liegt vor dem ersten Termin.",
            ));
        }
        sqlx::query("update fixkosten set ende = $2 where id = $1")
            .bind(p.fixkosten_id)
            .bind(p.ende)
            .execute(ctx.db())
            .await?;
        eine(ctx, p.fixkosten_id).await
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FixkostenId {
    #[serde(rename = "recurring_expense_id")]
    pub fixkosten_id: Uuid,
}

pub struct Lesen;

impl Command for Lesen {
    const NAME: &'static str = "recurring_expense.get";
    const DESCRIPTION: &'static str = "One recurring expense with its state, the amount of the next rate, the next three dates and the expected expenses so far.";
    const KIND: Kind = Kind::Query;
    type Payload = FixkostenId;
    type Output = Fixkosten;
    async fn handle(p: FixkostenId, ctx: &mut Ctx) -> Result<Fixkosten, Error> {
        eine(ctx, p.fixkosten_id).await
    }
}

const SPALTEN: Spalten = Spalten {
    text: &["supplier", "category"],
    datum: None,
    kategorien: &["state", "intervall", "category"],
    sortierbar: &["naechster_termin", "brutto"],
    csv: None,
};

pub struct ListeAbfrage;

impl Command for ListeAbfrage {
    const NAME: &'static str = "recurring_expense.list";
    const DESCRIPTION: &'static str = "The recurring expenses (Fixkosten) with their next date and amount.";
    const KIND: Kind = Kind::Query;
    const COLUMNS: Option<&'static decuma_commands::liste::Spalten> = Some(&SPALTEN);
    type Payload = Listenabfrage;
    type Output = Liste<Fixkosten>;
    async fn handle(q: Listenabfrage, ctx: &mut Ctx) -> Result<Liste<Fixkosten>, Error> {
        let zeilen = alle(ctx, None).await?;
        q.anwenden(zeilen, &SPALTEN)
    }
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct FaelligerTermin {
    #[serde(rename = "recurring_expense_id")]
    pub fixkosten_id: Uuid,
    pub termin: NaiveDate,
}

/// The due dates of every series up to today that have no expected expense yet.
pub(crate) async fn faellige(ctx: &mut Ctx) -> Result<Vec<FaelligerTermin>, Error> {
    let heute = ctx.heute();
    Ok(alle(ctx, None)
        .await?
        .iter()
        .filter(|f| f.pausiert_durch.is_none())
        .flat_map(|f| {
            f.faellige(heute).map(|termin| FaelligerTermin {
                fixkosten_id: f.fixkosten_id,
                termin,
            })
        })
        .collect())
}

/// Pauses every running series with the reason.
pub async fn pausieren_alle(ctx: &mut Ctx, grund: &str) -> Result<Vec<Posten>, Error> {
    let mut out = vec![];
    for f in alle(ctx, None).await?.into_iter().filter(|f| f.zustand == "aktiv") {
        sqlx::query("update fixkosten set pausiert_durch = $2, pausiert_durch_am = $3 where id = $1")
            .bind(f.fixkosten_id)
            .bind(grund)
            .bind(ctx.now)
            .execute(ctx.db())
            .await?;
        out.push(Posten {
            art: "fixkosten".into(),
            id: Some(f.fixkosten_id),
            name: format!("Wiederkehrende Ausgabe an {}", f.lieferant),
            ausgelassen: vec![],
        });
    }
    Ok(out)
}

/// The series paused with the reason and the dates that fell due meanwhile.
pub async fn pausierte(ctx: &mut Ctx, grund: Option<&str>) -> Result<Vec<Posten>, Error> {
    let heute = ctx.heute();
    Ok(alle(ctx, None)
        .await?
        .into_iter()
        .filter(|f| {
            f.pausiert_durch
                .as_deref()
                .is_some_and(|g| grund.is_none_or(|x| x == g))
        })
        .map(|f| Posten {
            art: "fixkosten".into(),
            id: Some(f.fixkosten_id),
            name: format!("Wiederkehrende Ausgabe an {}", f.lieferant),
            ausgelassen: f
                .faellige(heute)
                .filter(|d| *d < heute)
                .map(|datum| Ausgelassen { datum, bezug: None })
                .collect(),
        })
        .collect())
}

/// Runs again from today on: the dates that fell due meanwhile are not caught up.
pub async fn fortsetzen_alle(ctx: &mut Ctx, grund: &str) -> Result<(), Error> {
    let heute = ctx.heute();
    sqlx::query(
        "update fixkosten set pausiert_durch = null, pausiert_durch_am = null, ab = greatest(coalesce(ab, $2), $2)
         where pausiert_durch = $1",
    )
    .bind(grund)
    .bind(heute)
    .execute(ctx.db())
    .await?;
    Ok(())
}

#[derive(Deserialize, Serialize, schemars::JsonSchema)]
#[schemars(rename = "FixkostenAusfuehrenPayload")]
#[serde(deny_unknown_fields)]
pub struct AusfuehrenPayload {
    #[serde(rename = "recurring_expense_id")]
    pub fixkosten_id: Uuid,
    pub termin: NaiveDate,
}

pub struct Ausfuehren;

impl Command for Ausfuehren {
    const NAME: &'static str = "recurring_expense.execute";
    const RUN_BY: decuma_commands::RunBy = decuma_commands::RunBy::Installation;
    const DESCRIPTION: &'static str = "One run of a recurring expense on a due date, started by the instance clock only: records the expected expense and books nothing; a Bankumsatz of the Lieferant with the amount that is the only candidate completes it.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    /// A payment already there is linked and its rate booked.
    const BOOKS_BELEGE: bool = true;
    type Payload = AusfuehrenPayload;
    type Output = FixLauf;
    async fn handle(p: AusfuehrenPayload, ctx: &mut Ctx) -> Result<FixLauf, Error> {
        if !matches!(ctx.actor, Actor::System { .. }) {
            return Err(Error::new(Code::NotAllowed, "a run is started by the instance clock")
                .de("Einen Lauf startet die Uhr der Installation."));
        }
        let f = eine(ctx, p.fixkosten_id).await?;
        if !f.faellige(ctx.heute()).any(|d| d == p.termin) {
            return Err(konflikt("this run is not due", "Dieser Lauf ist nicht fällig."));
        }
        let id = Uuid::new_v4();
        sqlx::query(
            "insert into fixkosten_lauf (mandant_id, id, fixkosten_id, termin, am) values ($1, $2, $3, $4, $5)",
        )
        .bind(ctx.target.id())
        .bind(id)
        .bind(p.fixkosten_id)
        .bind(p.termin)
        .bind(ctx.now)
        .execute(ctx.db())
        .await?;
        crate::abgleich::fixkosten_zuordnen(ctx).await?;
        lauf(ctx, id)
            .await
            .map(|(f, l)| f.laeufe.into_iter().find(|x| x.lauf_id == l).expect("read"))
    }
}

/// The series of a Lauf.
async fn lauf(ctx: &mut Ctx, id: Uuid) -> Result<(Fixkosten, Uuid), Error> {
    let f: Option<Uuid> = sqlx::query_scalar("select fixkosten_id from fixkosten_lauf where id = $1")
        .bind(id)
        .fetch_optional(ctx.db())
        .await?;
    let f = f.ok_or_else(|| not_found("Lauf", "Diese erwartete Ausgabe"))?;
    Ok((eine(ctx, f).await?, id))
}

/// An expected expense not completed yet, for the Abgleich.
#[derive(Clone, Debug)]
pub(crate) struct Offen {
    pub lauf_id: Uuid,
    pub fixkosten_id: Uuid,
    pub termin: NaiveDate,
    pub lieferant: String,
    pub brutto: Betrag,
    /// Whether a payment may complete it on its own (the contract shows the tax where the
    /// Kategorie carries Vorsteuer).
    pub klar: bool,
}

pub(crate) async fn offene(ctx: &mut Ctx) -> Result<Vec<Offen>, Error> {
    let mut out = vec![];
    for f in alle(ctx, None).await? {
        for l in f.laeufe.iter().filter(|l| l.buchung_id.is_none()) {
            let s = f.stand(l.termin);
            out.push(Offen {
                lauf_id: l.lauf_id,
                fixkosten_id: f.fixkosten_id,
                termin: l.termin,
                lieferant: f.lieferant.clone(),
                brutto: s.rate.brutto,
                klar: f.behandeln(s) != Behandlung::Ungeklaert,
            });
        }
    }
    Ok(out)
}

/// What a Buchung of a rate is booked against.
pub(crate) enum Gegen {
    /// The Konto of a Bankkonto: the Bankumsatz paid it.
    Bank(String),
    /// Verbindlichkeiten (SKR04 3300): the Beleg of the month or the confirmed Teilleistung, paid
    /// later through the Offener Posten.
    Offen,
}

/// Books the expense of one expected expense, once: Entgelt and the Vorsteuer the contract shows
/// (in the period of the kb table, `vollstaendig`), or the gross amount without Vorsteuer.
/// `beleg_tag` is the day the payment document or the Beleg of the month is there; `belege` the
/// further Belege (the bank statement, the Beleg of the month). `zahlung` is the amount paid and
/// whether it is a one-off deviation the person confirmed; another amount is refused.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn buchen(
    ctx: &mut Ctx,
    lauf_id: Uuid,
    gegen: Gegen,
    datum: NaiveDate,
    beleg_tag: NaiveDate,
    belege: Vec<Uuid>,
    zahlung: Option<(Betrag, bool)>,
) -> Result<Uuid, Error> {
    ctx.check_books_belege()?;
    let (f, _) = lauf(ctx, lauf_id).await?;
    let l = f.laeufe.iter().find(|l| l.lauf_id == lauf_id).expect("read").clone();
    if l.buchung_id.is_some() {
        return Err(konflikt(
            "this expected expense is completed already; nothing is booked twice",
            "Diese erwartete Ausgabe ist schon erfüllt; nichts wird doppelt gebucht.",
        )
        .next("Add a further Beleg to its Buchung with recurring_expense.assign_beleg.")
        .next_de("Ordne einen weiteren Beleg ihrer Buchung zu."));
    }
    let s = f.stand(l.termin).clone();
    if let Some((b, false)) = zahlung.filter(|(b, e)| !e && !passt(&s.rate, *b, None)) {
        return Err(konflikt(
            format!("{b} differs from the amount of the series ({}); has the contract changed?", s.rate.brutto),
            format!(
                "{b} weicht vom Betrag der Serie ab ({}). Hat sich der Vertrag geändert?",
                s.rate.brutto
            ),
        )
        .next("Answer the Rückfrage \"Betrag weicht vom Vertrag ab\" (recurring_expense.clarify_deviation): Nachtrag, one-off deviation, or not part of the series.")
        .next_de("Beantworte die Rückfrage „Betrag weicht vom Vertrag ab“: Nachtrag liegt vor, einmalige Abweichung oder gehört nicht zur Serie."));
    }
    let (k, _) = kategorie(ctx, &f.kategorie, l.termin).await?;
    let mut h = f.behandeln(&s);
    if h == Behandlung::Ungeklaert {
        return Err(konflikt(
            "the contract lacks a statement the Vorsteuer needs; the rate is not booked with or without Vorsteuer on its own",
            "Dem Vertrag fehlt eine Angabe für die Vorsteuer; die Rate wird nicht von selbst gebucht, weder mit noch ohne Vorsteuer.",
        )
        .next("Answer the Rückfrage fixkosten_angabe_fehlt: record the document that supplies it (recurring_expense.supplement_inputs, or recurring_expense.update with the Nachtrag).")
        .next_de("Beantworte die Rückfrage zu den fehlenden Angaben: erfasse das Dokument, das sie nachreicht."));
    }
    let brutto = zahlung.map_or(s.rate.brutto, |z| z.0);
    let key = |satz: &str| {
        k.steuerschluessel.get(satz).cloned().ok_or_else(|| {
            validation(
                format!("the Kategorie {} has no key for {satz} percent", k.schluessel),
                format!(
                    "Die Kategorie {} hat keinen Schlüssel für {satz} Prozent.",
                    k.schluessel
                ),
            )
        })
    };
    let schluessel = match h {
        Behandlung::Vorsteuer { .. } => key(&s.satz.unwrap_or_default().normalize().to_string())?,
        _ => key("0")?,
    };
    let plan = journal::plan(ctx, f.betrieb_id, datum, true).await?;
    if let (Some((b, true)), Behandlung::Vorsteuer { .. }) = (zahlung, h) {
        let gesetzlich = plan.regel(&schluessel)?.satz.unwrap_or_default();
        h = einmalig(&s.rate, true, b, gesetzlich);
    }
    let tage = Tage {
        leistung: Some(l.termin),
        rechnung: Some(s.datum),
        erhalten: Some(vollstaendig(s.datum, f.zeitraum_je_rate.unwrap_or(false), beleg_tag)),
        eingang: None,
    };
    let konto = plan.konto_der_regel(&k.konto)?;
    let basis = |betrag, steuer| Basis {
        konto: konto.clone(),
        seite: Seite::Soll,
        betrag,
        ist_brutto: true,
        steuer,
        schluessel: schluessel.clone(),
        vorsteuer_abziehbar: true,
        kostenstelle_id: None,
    };
    let zeile = |konto: String, seite, betrag| journal::Zeile {
        konto,
        seite,
        betrag,
        steuerschluessel: None,
        steuerschluessel_ab: None,
        rolle: None,
        meldedatum: None,
        bei_zahlung: false,
        leistung_meldedatum: None,
        kostenstelle_id: None,
    };
    let mut zeilen = match h {
        // Capped by the tax the contract shows: Entgelt and tax of the contract, the rest of the
        // payment is expense without Vorsteuer.
        Behandlung::Vorsteuer { abziehbar, .. } if Some(abziehbar) == s.rate.steuer && brutto > s.rate.brutto => {
            let mut z = journal::ableiten(&plan, &basis(s.rate.brutto, Some(abziehbar)), &tage)?.zeilen;
            z.push(zeile(konto.clone(), Seite::Soll, brutto - s.rate.brutto));
            z
        }
        Behandlung::Vorsteuer { abziehbar, .. } => {
            journal::ableiten(&plan, &basis(brutto, Some(abziehbar)), &tage)?.zeilen
        }
        _ => journal::ableiten(&plan, &basis(brutto, None), &tage)?.zeilen,
    };
    let gegenkonto = match gegen {
        Gegen::Bank(k) => k,
        Gegen::Offen => plan.konto_der_regel("3300")?,
    };
    zeilen.push(zeile(gegenkonto, Seite::Haben, brutto));
    let mut alle_belege = vec![f.vertrag_beleg_id];
    for b in f.weitere_belege.iter().chain([&s.beleg_id]).chain(&belege) {
        if !alle_belege.contains(b) {
            alle_belege.push(*b);
        }
    }
    let (id, _) = journal::buchen(
        ctx,
        &plan,
        Neu {
            betrieb: f.betrieb_id,
            datum,
            text: format!("{}: {} {}", f.lieferant, k.satz, l.termin.format("%m/%Y")),
            zeilen,
            belege: alle_belege,
            vorgang: None,
            storno_von: None,
            korrektur_von: None,
            erfassung: None,
        },
    )
    .await?;
    sqlx::query("insert into buchung_partner (mandant_id, buchung_id, geschaeftspartner_id) values ($1, $2, $3)")
        .bind(ctx.target.id())
        .bind(id)
        .bind(f.lieferant_id)
        .execute(ctx.db())
        .await?;
    let n =
        sqlx::query("update fixkosten_lauf set buchung_id = $2, erfuellt_am = $3 where id = $1 and buchung_id is null")
            .bind(lauf_id)
            .bind(id)
            .bind(ctx.now)
            .execute(ctx.db())
            .await?
            .rows_affected();
    if n != 1 {
        return Err(konflikt(
            "this expected expense is completed already",
            "Diese erwartete Ausgabe ist schon erfüllt.",
        ));
    }
    Ok(id)
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NachtragEingabe {
    /// The Nachtrag; it becomes a further Beleg of the contract.
    pub beleg_id: Uuid,
    pub belegdatum: NaiveDate,
    /// The first rate it names; default the rate of the payment.
    #[serde(default)]
    pub ab: Option<NaiveDate>,
    /// The new gross amount; default the amount paid.
    #[serde(default)]
    pub brutto: Option<Betrag>,
    #[serde(default)]
    pub netto: Option<Betrag>,
    #[serde(default)]
    pub steuer: Option<Betrag>,
    #[serde(default)]
    pub steuersatz: Option<Betrag>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[schemars(rename = "FixkostenKlaerenPayload")]
#[serde(deny_unknown_fields)]
pub struct KlaerenPayload {
    #[serde(rename = "question_id")]
    pub rueckfrage_id: Uuid,
    /// nachtrag (with `nachtrag`), einmalig, gehoert_nicht_dazu.
    #[serde(rename = "answer")]
    pub antwort: String,
    #[serde(default)]
    pub nachtrag: Option<NachtragEingabe>,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "FixkostenGeklaert")]
pub struct Geklaert {
    #[serde(rename = "question_id")]
    pub rueckfrage_id: Uuid,
    #[serde(rename = "answer")]
    pub antwort: String,
    /// The Buchung of the rate the payment completed; none for gehoert_nicht_dazu.
    pub buchung_id: Option<Uuid>,
}

pub struct AbweichungKlaeren;

impl Command for AbweichungKlaeren {
    const NAME: &'static str = "recurring_expense.clarify_deviation";
    const DESCRIPTION: &'static str = "Answer the question fixkosten_betrag_weicht_ab (a payment to the Lieferant with another amount than the contract): nachtrag records the Nachtrag (new amount from the rate it names, a further Beleg of the contract) and links the payment; einmalig books the paid amount once (Vorsteuer at most the contract's tax and at most the statutory tax) and links it; gehoert_nicht_dazu leaves payment and rate open.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    const BOOKS_BELEGE: bool = true;
    type Payload = KlaerenPayload;
    type Output = Geklaert;
    async fn handle(p: KlaerenPayload, ctx: &mut Ctx) -> Result<Geklaert, Error> {
        let row: Option<(Uuid, String, String, serde_json::Value)> =
            sqlx::query_as("select vorgang_id, art, zustand, bezug from rueckfrage where id = $1")
                .bind(p.rueckfrage_id)
                .fetch_optional(ctx.db())
                .await?;
        let (vorgang, art, zustand, bezug) = row.ok_or_else(|| not_found("Rückfrage", "Diese Rückfrage"))?;
        if art != "fixkosten_betrag_weicht_ab" {
            return Err(validation(
                "this Rückfrage is no deviation of a recurring expense",
                "Diese Rückfrage betrifft keine abweichende Zahlung einer wiederkehrenden Ausgabe.",
            ));
        }
        if zustand != "offen" {
            return Err(konflikt(
                format!("this Rückfrage is {zustand} already"),
                format!("Diese Rückfrage ist schon {zustand}."),
            ));
        }
        let id = |k: &str| {
            bezug[k]
                .as_str()
                .and_then(|s| s.parse::<Uuid>().ok())
                .ok_or_else(|| crate::internal(k))
        };
        let (umsatz, lauf_id) = (id("umsatz_id")?, id("lauf_id")?);
        let buchung_id = match p.antwort.as_str() {
            "nachtrag" => {
                let n = p.nachtrag.ok_or_else(|| {
                    validation(
                        "nachtrag needs the Nachtrag: beleg_id, belegdatum and the new amounts",
                        "Für „Nachtrag liegt vor“ brauchst du den Nachtrag mit Datum und neuen Beträgen.",
                    )
                })?;
                let (f, _) = lauf(ctx, lauf_id).await?;
                let termin = f.laeufe.iter().find(|l| l.lauf_id == lauf_id).expect("read").termin;
                let bezahlt: Betrag = bezug["betrag"]
                    .as_str()
                    .and_then(|s| s.parse().ok())
                    .unwrap_or_default();
                rueckfrage_schliessen(ctx, p.rueckfrage_id, vorgang, "nachtrag").await?;
                let f = aendern(
                    ctx,
                    AendernPayload {
                        fixkosten_id: f.fixkosten_id,
                        brutto: Some(n.brutto.unwrap_or(bezahlt)),
                        netto: n.netto,
                        steuer: n.steuer,
                        steuersatz: n.steuersatz,
                        ab: Some(n.ab.unwrap_or(termin)),
                        beleg_id: Some(n.beleg_id),
                        belegdatum: Some(n.belegdatum),
                        zeitraum_je_rate: None,
                    },
                )
                .await?;
                match f
                    .laeufe
                    .iter()
                    .find(|l| l.lauf_id == lauf_id)
                    .and_then(|l| l.buchung_id)
                {
                    Some(b) => Some(b),
                    None => Some(crate::abgleich::fixkosten_verknuepfen(ctx, umsatz, lauf_id, false).await?),
                }
            }
            "einmalig" => {
                rueckfrage_schliessen(ctx, p.rueckfrage_id, vorgang, "einmalig").await?;
                Some(crate::abgleich::fixkosten_verknuepfen(ctx, umsatz, lauf_id, true).await?)
            }
            "gehoert_nicht_dazu" => {
                rueckfrage_schliessen(ctx, p.rueckfrage_id, vorgang, "gehoert_nicht_dazu").await?;
                None
            }
            x => {
                return Err(validation(
                    format!("{x} is no answer; answers: nachtrag, einmalig, gehoert_nicht_dazu"),
                    format!("{x} ist keine Antwort; Antworten: nachtrag, einmalig, gehoert_nicht_dazu"),
                ));
            }
        };
        Ok(Geklaert {
            rueckfrage_id: p.rueckfrage_id,
            antwort: p.antwort,
            buchung_id,
        })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[schemars(rename = "FixkostenBelegPayload")]
#[serde(deny_unknown_fields)]
pub struct BelegPayload {
    pub lauf_id: Uuid,
    /// The Beleg of the month (an invoice of the Lieferant for this rate).
    pub beleg_id: Uuid,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Erfuellt {
    pub lauf_id: Uuid,
    pub buchung_id: Uuid,
    /// Whether this step posted the Buchung (false: a further Beleg of the Buchung there).
    pub neue_buchung: bool,
}

pub struct BelegZuordnen;

impl Command for BelegZuordnen {
    const NAME: &'static str = "recurring_expense.assign_beleg";
    const DESCRIPTION: &'static str = "The Beleg of the month for an expected expense: completed already (by its payment), it becomes a further Beleg of that Buchung, never a second one; otherwise it books the rate against Verbindlichkeiten, which the payment later settles.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    const BOOKS_BELEGE: bool = true;
    type Payload = BelegPayload;
    type Output = Erfuellt;
    async fn handle(p: BelegPayload, ctx: &mut Ctx) -> Result<Erfuellt, Error> {
        let vorgang = beleg_da(ctx, p.beleg_id).await?;
        let (f, _) = lauf(ctx, p.lauf_id).await?;
        let l = f.laeufe.iter().find(|l| l.lauf_id == p.lauf_id).expect("read");
        let (buchung_id, neu) = match l.buchung_id {
            Some(b) => {
                sqlx::query(
                    "insert into buchung_beleg (mandant_id, buchung_id, beleg_id, hinzugefuegt_am) values ($1, $2, $3, $4)
                     on conflict do nothing",
                )
                .bind(ctx.target.id())
                .bind(b)
                .bind(p.beleg_id)
                .bind(ctx.now)
                .execute(ctx.db())
                .await?;
                (b, false)
            }
            None => {
                let tag = journal::belegtage(ctx, p.beleg_id).await?.eingang.unwrap_or(l.termin);
                let datum = tag.max(l.termin);
                let b = buchen(ctx, p.lauf_id, Gegen::Offen, datum, tag, vec![p.beleg_id], None).await?;
                (b, true)
            }
        };
        if let Some(v) = vorgang {
            let z: String = sqlx::query_scalar("select zustand from vorgang where id = $1")
                .bind(v)
                .fetch_one(ctx.db())
                .await?;
            if z != "gebucht" && z != "erledigt_ohne_buchung" {
                eingang::erledigen(ctx, v, eingang::FURTHER_BELEG, None).await?;
            }
        }
        Ok(Erfuellt {
            lauf_id: p.lauf_id,
            buchung_id,
            neue_buchung: neu,
        })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LaufId {
    pub lauf_id: Uuid,
}

pub struct BezugBestaetigen;

impl Command for BezugBestaetigen {
    const NAME: &'static str = "recurring_expense.confirm_received";
    const DESCRIPTION: &'static str = "Confirm that the Teilleistung of an unpaid rate was received (at the end of the Voranmeldungszeitraum): books it against Verbindlichkeiten with the contract as Beleg. Only for a contract that names the period of every rate; otherwise the payment document or the Beleg of the month completes the invoice.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    const BOOKS_BELEGE: bool = true;
    type Payload = LaufId;
    type Output = Erfuellt;
    async fn handle(p: LaufId, ctx: &mut Ctx) -> Result<Erfuellt, Error> {
        let (f, _) = lauf(ctx, p.lauf_id).await?;
        let termin = f.laeufe.iter().find(|l| l.lauf_id == p.lauf_id).expect("read").termin;
        if f.zeitraum_je_rate.is_none() {
            return Err(konflikt(
                "it is not answered yet whether the contract names the period of each rate; the Vorsteuer of an unpaid rate waits",
                "Noch nicht beantwortet ist, ob der Vertrag für jede Rate den Zeitraum nennt; die Vorsteuer einer unbezahlten Rate wartet.",
            )
            .next("Answer zeitraum_je_rate with recurring_expense.update.")
            .next_de("Beantworte bei der wiederkehrenden Ausgabe: Nennt der Vertrag für jede Rate den Monat oder Zeitraum, für den sie gilt?"));
        }
        if f.zeitraum_je_rate == Some(false) {
            return Err(konflikt(
                "the contract does not name the period of each rate; the invoice is complete only with the payment document or the Beleg of the month",
                "Der Vertrag nennt den Zeitraum der einzelnen Rate nicht; vollständig ist die Rechnung erst mit dem Zahlungsbeleg oder dem Beleg des Monats.",
            )
            .next("Link the payment when it comes (bank_transaction.assign), or the Beleg of the month (recurring_expense.assign_beleg).")
            .next_de("Ordne die Zahlung zu, wenn sie kommt, oder den Beleg des Monats."));
        }
        let heute = ctx.heute();
        if heute < termin {
            return Err(konflikt(
                "this rate is not due yet",
                "Diese Rate ist noch nicht fällig.",
            ));
        }
        let b = buchen(ctx, p.lauf_id, Gegen::Offen, heute, f.vertragsdatum, vec![], None).await?;
        Ok(Erfuellt {
            lauf_id: p.lauf_id,
            buchung_id: b,
            neue_buchung: true,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn b(s: &str) -> Betrag {
        s.parse().unwrap()
    }

    #[test]
    fn rules() {
        let r = Rate {
            brutto: b("1190.00"),
            netto: Some(b("1000.00")),
            steuer: Some(b("190.00")),
        };
        assert_eq!(
            behandlung(&r, true, None),
            Behandlung::Vorsteuer {
                aufwand: b("1000.00"),
                abziehbar: b("190.00")
            }
        );
        // A higher statutory rate than shown: only the tax shown.
        assert!(
            matches!(behandlung(&r, true, Some(b("20"))), Behandlung::Vorsteuer { abziehbar, .. } if abziehbar == b("190.00"))
        );
        let ohne = Rate {
            netto: None,
            steuer: None,
            ..r
        };
        assert_eq!(behandlung(&ohne, true, None), Behandlung::Ungeklaert);
        assert_eq!(behandlung(&ohne, false, None), Behandlung::Ohne);
        let d = |s: &str| s.parse::<NaiveDate>().unwrap();
        let t: Vec<_> = termine(d("2026-01-31"), Intervall::Monat, Some(d("2026-03-31"))).collect();
        assert_eq!(t, [d("2026-01-31"), d("2026-02-28"), d("2026-03-31")]);
        assert_eq!(vollstaendig(d("2025-12-10"), false, d("2026-04-08")), d("2026-04-08"));
        assert_eq!(vollstaendig(d("2025-12-10"), true, d("2026-04-08")), d("2025-12-10"));
        assert!(passt(&r, b("1190.00"), None) && !passt(&r, b("1309.00"), None));
        assert!(passt(&r, b("1200.00"), Some(b("20"))) && satz_weicht_ab(&r, Some(b("20"))));
        // A one-off deviation: at most the contract's tax, at most the statutory tax paid.
        let v = |x: Behandlung| match x {
            Behandlung::Vorsteuer { abziehbar, .. } => abziehbar,
            _ => Betrag::ZERO,
        };
        assert_eq!(v(einmalig(&r, true, b("1309.00"), b("19"))), b("190.00"));
        assert_eq!(v(einmalig(&r, true, b("1100.00"), b("19"))), b("175.63"));
    }
}
