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

// ---------- the series in the database ----------

use decuma_commands::liste::{Liste, Listenabfrage, Spalten};
use decuma_commands::{Actor, Code, Command, Ctx, Error, Freigabeklasse, Kind};
use decuma_core::Uuid;
use serde::{Deserialize, Serialize};

use crate::journal::{self, Basis, Neu, Seite};
use crate::regeln::{self, KategorieRegel, Tage};
use crate::{betrieb, eingang, not_found, partner, validation};

fn konflikt(en: impl Into<String>, de: impl Into<String>) -> Error {
    Error::new(Code::Conflict, en).de(de)
}

#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FixkostenEingabe {
    #[serde(default)]
    pub betrieb_id: Option<Uuid>,
    /// The Geschäftspartner with the role lieferant.
    pub lieferant_id: Uuid,
    /// An expense Kategorie (kategorie.liste): its Konto and Steuerschlüssel.
    pub kategorie: String,
    pub brutto: Betrag,
    /// Entgelt and tax amount, only as the contract shows them separately (§ 14 Abs. 4 Satz 1
    /// Nr. 7 und 8 UStG). Without them no Vorsteuer is taken.
    #[serde(default)]
    pub netto: Option<Betrag>,
    #[serde(default)]
    pub steuer: Option<Betrag>,
    pub intervall: Intervall,
    pub erster_termin: NaiveDate,
    /// The last day of the contract; none for an open-ended one.
    #[serde(default)]
    pub ende: Option<NaiveDate>,
    /// The contract, the Beleg of the whole series.
    pub vertrag_beleg_id: Uuid,
    pub vertragsdatum: NaiveDate,
    /// The contract names the period of every rate (a Ratenplan); otherwise the payment document
    /// or the Beleg of the month names it.
    #[serde(default)]
    pub zeitraum_je_rate: bool,
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct FixLauf {
    pub lauf_id: Uuid,
    pub termin: NaiveDate,
    pub brutto: Betrag,
    /// erwartet or erfuellt.
    pub zustand: String,
    pub buchung_id: Option<Uuid>,
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct Fixkosten {
    pub fixkosten_id: Uuid,
    pub betrieb_id: Uuid,
    pub lieferant_id: Uuid,
    pub lieferant: String,
    pub kategorie: String,
    pub intervall: Intervall,
    pub erster_termin: NaiveDate,
    pub ende: Option<NaiveDate>,
    pub vertrag_beleg_id: Uuid,
    pub vertragsdatum: NaiveDate,
    pub zeitraum_je_rate: bool,
    /// The amount of the next rate (or of the last one of an ended series).
    pub brutto: Betrag,
    pub netto: Option<Betrag>,
    pub steuer: Option<Betrag>,
    /// aktiv or beendet.
    pub zustand: String,
    pub naechster_termin: Option<NaiveDate>,
    pub naechste_termine: Vec<NaiveDate>,
    pub laeufe: Vec<FixLauf>,
    #[serde(skip)]
    betraege: Vec<Stand>,
}

/// One row of fixkosten_betrag.
#[derive(Clone, Debug)]
struct Stand {
    ab: NaiveDate,
    rate: Rate,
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
    fn faellige(&self, bis: NaiveDate) -> impl Iterator<Item = NaiveDate> + '_ {
        termine(self.erster_termin, self.intervall, self.ende)
            .take_while(move |d| *d <= bis)
            .filter(|d| !self.laeufe.iter().any(|l| l.termin == *d))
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
    bool,
);

type BetragRow = (Uuid, NaiveDate, Betrag, Option<Betrag>, Option<Betrag>, Uuid, NaiveDate);

async fn alle(ctx: &mut Ctx, nur: Option<Uuid>) -> Result<Vec<Fixkosten>, Error> {
    let rows: Vec<Row> = sqlx::query_as(
        "select f.id, f.betrieb_id, f.lieferant_id, g.name, f.kategorie, f.intervall, f.erster_termin, f.ende,
           f.vertrag_beleg_id, f.vertragsdatum, f.zeitraum_je_rate
         from fixkosten f join geschaeftspartner g on g.id = f.lieferant_id
         where $1::uuid is null or f.id = $1 order by f.erstellt_am, f.id",
    )
    .bind(nur)
    .fetch_all(ctx.db())
    .await?;
    let betraege: Vec<BetragRow> = sqlx::query_as(
        "select fixkosten_id, ab, brutto, netto, steuer, beleg_id, datum from fixkosten_betrag order by ab, am",
    )
    .fetch_all(ctx.db())
    .await?;
    let laeufe: Vec<(Uuid, Uuid, NaiveDate, Option<Uuid>)> =
        sqlx::query_as("select id, fixkosten_id, termin, buchung_id from fixkosten_lauf order by termin")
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
            brutto: Betrag::ZERO,
            netto: None,
            steuer: None,
            zustand: String::new(),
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
        f.zustand = if f.naechster_termin.is_some() || f.faellige(heute).next().is_some() {
            "aktiv"
        } else {
            "beendet"
        }
        .into();
        let s = f.stand(f.naechster_termin.unwrap_or(NaiveDate::MAX)).rate;
        (f.brutto, f.netto, f.steuer) = (s.brutto, s.netto, s.steuer);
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
            .next("Choose one of kategorie.liste with richtung ausgabe.")
            .next_de("Wähle eine Kategorie für Ausgaben aus der Liste.")
        })?;
    let vorsteuer = k.steuerschluessel.values().any(|s| s != "VST_KEINE");
    Ok((k, vorsteuer))
}

/// Checks a rate against its Kategorie: Entgelt and tax add up to the gross amount; a Kategorie
/// without Vorsteuer takes no tax amount; a Kategorie with Vorsteuer and a contract without tax
/// amount warns `vorsteuer_ungeklaert` (no Vorsteuer, never computed from the gross amount).
fn rate_pruefen(ctx: &mut Ctx, r: &Rate, k: &KategorieRegel, vorsteuer: bool) -> Result<(), Error> {
    if r.brutto <= Betrag::ZERO {
        return Err(validation("brutto must be positive", "Der Betrag muss positiv sein."));
    }
    match (r.netto, r.steuer) {
        (Some(n), Some(s)) if n + s != r.brutto => {
            return Err(validation(
                format!("netto {n} and steuer {s} do not add up to brutto {}", r.brutto),
                format!("Netto {n} und Steuer {s} ergeben nicht den Bruttobetrag {}.", r.brutto),
            ));
        }
        (Some(_), None) | (None, Some(_)) => {
            return Err(validation(
                "give netto and steuer together, as the contract shows them",
                "Gib Netto und Steuer zusammen an, wie der Vertrag sie ausweist.",
            ));
        }
        (Some(_), Some(_)) if !vorsteuer => {
            return Err(validation(
                format!("the Kategorie {} carries no Vorsteuer; leave netto and steuer out", k.schluessel),
                format!(
                    "Die Kategorie {} hat keine Vorsteuer; lass Netto und Steuer weg.",
                    k.schluessel
                ),
            ));
        }
        (Some(n), Some(s)) => {
            let satz = (s * Betrag::ONE_HUNDRED / n).round().to_string();
            if !k.steuerschluessel.contains_key(&satz) {
                return Err(validation(
                    format!("the Kategorie {} has no key for {satz} percent", k.schluessel),
                    format!("Die Kategorie {} hat keinen Schlüssel für {satz} Prozent.", k.schluessel),
                ));
            }
        }
        (None, None) if vorsteuer => ctx.warn(
            "vorsteuer_ungeklaert",
            "The contract shows no Entgelt and tax amount: no Vorsteuer is taken from it and a payment does not complete a rate on its own. Ask the Lieferant for a Nachtrag or a Dauerrechnung with both and record it with fixkosten.aendern.",
            "Der Vertrag weist Entgelt und Steuerbetrag nicht getrennt aus: Aus ihm gibt es keine Vorsteuer, und eine Zahlung erfüllt eine Rate nicht von selbst. Fordere beim Lieferanten einen Nachtrag oder eine Dauerrechnung mit beidem an und erfasse sie bei der wiederkehrenden Ausgabe.",
        ),
        (None, None) => {}
    }
    Ok(())
}

async fn beleg_da(ctx: &mut Ctx, id: Uuid) -> Result<Option<Uuid>, Error> {
    let v: Option<Option<Uuid>> = sqlx::query_scalar("select vorgang_id from beleg where id = $1")
        .bind(id)
        .fetch_optional(ctx.db())
        .await?;
    v.ok_or_else(|| not_found("Beleg", "Diesen Beleg"))
}

async fn betrag_schreiben(
    ctx: &mut Ctx,
    id: Uuid,
    ab: NaiveDate,
    r: &Rate,
    beleg: Uuid,
    datum: NaiveDate,
) -> Result<(), Error> {
    sqlx::query(
        "insert into fixkosten_betrag (mandant_id, id, fixkosten_id, ab, brutto, netto, steuer, beleg_id, datum, am)
         values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
    )
    .bind(ctx.target.id())
    .bind(Uuid::new_v4())
    .bind(id)
    .bind(ab)
    .bind(r.brutto)
    .bind(r.netto)
    .bind(r.steuer)
    .bind(beleg)
    .bind(datum)
    .bind(ctx.now)
    .execute(ctx.db())
    .await?;
    Ok(())
}

pub struct Anlegen;

impl Command for Anlegen {
    const NAME: &'static str = "fixkosten.anlegen";
    const DESCRIPTION: &'static str = "Create a recurring expense from a contract: Lieferant, Kategorie, amount (netto and steuer only as the contract shows them), interval (monat, quartal, jahr), first date, end or none, and the contract as the Beleg of the whole series. The run never books; a payment or the Beleg of the month completes each rate.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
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
        rate_pruefen(ctx, &rate, &k, vst)?;
        let vorgang = beleg_da(ctx, e.vertrag_beleg_id).await?;
        let id = Uuid::new_v4();
        sqlx::query(
            "insert into fixkosten (mandant_id, id, betrieb_id, lieferant_id, kategorie, intervall, erster_termin, ende,
               vertrag_beleg_id, vertragsdatum, zeitraum_je_rate, erstellt_am)
             values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12)",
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
        .bind(ctx.now)
        .execute(ctx.db())
        .await?;
        betrag_schreiben(ctx, id, e.erster_termin, &rate, e.vertrag_beleg_id, e.vertragsdatum).await?;
        // The contract waits in the Eingang no longer: it is the Beleg of the series.
        if let Some(v) = vorgang {
            let z: String = sqlx::query_scalar("select zustand from vorgang where id = $1")
                .bind(v)
                .fetch_one(ctx.db())
                .await?;
            if z != "gebucht" && z != "erledigt_ohne_buchung" {
                eingang::erledigen(ctx, v, "fixkosten_vertrag", None).await?;
            }
        }
        crate::serie::takt_melden(ctx).await?;
        eine(ctx, id).await
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AendernPayload {
    pub fixkosten_id: Uuid,
    pub brutto: Betrag,
    #[serde(default)]
    pub netto: Option<Betrag>,
    #[serde(default)]
    pub steuer: Option<Betrag>,
    /// The first rate the change applies to; default the next rate not run yet. A rate already
    /// completed never changes.
    #[serde(default)]
    pub ab: Option<NaiveDate>,
    /// The Nachtrag or Dauerrechnung that states the new amount, and its date; default the
    /// contract.
    #[serde(default)]
    pub beleg_id: Option<Uuid>,
    #[serde(default)]
    pub belegdatum: Option<NaiveDate>,
}

pub struct Aendern;

impl Command for Aendern {
    const NAME: &'static str = "fixkosten.aendern";
    const DESCRIPTION: &'static str = "Change the amount of a recurring expense from the next rate on (or from the rate `ab` a Nachtrag names, if it is not completed yet); earlier rates stay. With the Nachtrag as beleg_id its Entgelt and tax carry the Vorsteuer, and a payment waiting with that amount can be linked.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = AendernPayload;
    type Output = Fixkosten;
    async fn handle(p: AendernPayload, ctx: &mut Ctx) -> Result<Fixkosten, Error> {
        let f = eine(ctx, p.fixkosten_id).await?;
        let rate = Rate {
            brutto: p.brutto,
            netto: p.netto,
            steuer: p.steuer,
        };
        let heute = ctx.heute();
        let naechster = termine(f.erster_termin, f.intervall, f.ende)
            .find(|d| *d > heute && !f.laeufe.iter().any(|l| l.termin == *d));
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
        rate_pruefen(ctx, &rate, &k, vst)?;
        let beleg = match p.beleg_id {
            Some(b) => {
                beleg_da(ctx, b).await?;
                b
            }
            None => f.vertrag_beleg_id,
        };
        let datum = p
            .belegdatum
            .unwrap_or(if p.beleg_id.is_some() { heute } else { f.vertragsdatum });
        betrag_schreiben(ctx, f.fixkosten_id, ab, &rate, beleg, datum).await?;
        crate::abgleich::fixkosten_zuordnen(ctx).await?;
        eine(ctx, f.fixkosten_id).await
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BeendenPayload {
    pub fixkosten_id: Uuid,
    /// The last day of the contract.
    pub ende: NaiveDate,
}

pub struct Beenden;

impl Command for Beenden {
    const NAME: &'static str = "fixkosten.beenden";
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
    pub fixkosten_id: Uuid,
}

pub struct Lesen;

impl Command for Lesen {
    const NAME: &'static str = "fixkosten.lesen";
    const DESCRIPTION: &'static str = "One recurring expense with its state, the amount of the next rate, the next three dates and the expected expenses so far.";
    const KIND: Kind = Kind::Query;
    type Payload = FixkostenId;
    type Output = Fixkosten;
    async fn handle(p: FixkostenId, ctx: &mut Ctx) -> Result<Fixkosten, Error> {
        eine(ctx, p.fixkosten_id).await
    }
}

const SPALTEN: Spalten = Spalten {
    text: &["lieferant", "kategorie"],
    datum: None,
    kategorien: &["zustand", "intervall", "kategorie"],
    sortierbar: &["naechster_termin", "brutto"],
    csv: None,
};

pub struct ListeAbfrage;

impl Command for ListeAbfrage {
    const NAME: &'static str = "fixkosten.liste";
    const DESCRIPTION: &'static str = "The recurring expenses (Fixkosten) with their next date and amount.";
    const KIND: Kind = Kind::Query;
    type Payload = Listenabfrage;
    type Output = Liste<Fixkosten>;
    async fn handle(q: Listenabfrage, ctx: &mut Ctx) -> Result<Liste<Fixkosten>, Error> {
        let zeilen = alle(ctx, None).await?;
        q.anwenden(zeilen, &SPALTEN)
    }
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct FaelligerTermin {
    pub fixkosten_id: Uuid,
    pub termin: NaiveDate,
}

/// The due dates of every series up to today that have no expected expense yet.
pub(crate) async fn faellige(ctx: &mut Ctx) -> Result<Vec<FaelligerTermin>, Error> {
    let heute = ctx.heute();
    Ok(alle(ctx, None)
        .await?
        .iter()
        .flat_map(|f| {
            f.faellige(heute).map(|termin| FaelligerTermin {
                fixkosten_id: f.fixkosten_id,
                termin,
            })
        })
        .collect())
}

#[derive(Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AusfuehrenPayload {
    pub fixkosten_id: Uuid,
    pub termin: NaiveDate,
}

pub struct Ausfuehren;

impl Command for Ausfuehren {
    const NAME: &'static str = "fixkosten.ausfuehren";
    const DESCRIPTION: &'static str = "One run of a recurring expense on a due date, started by the instance clock only: records the expected expense and books nothing; a Bankumsatz of the Lieferant with the amount that is the only candidate completes it.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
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
            let s = f.stand(l.termin).rate;
            let (_, vst) = kategorie(ctx, &f.kategorie, l.termin).await?;
            out.push(Offen {
                lauf_id: l.lauf_id,
                termin: l.termin,
                lieferant: f.lieferant.clone(),
                brutto: s.brutto,
                klar: behandlung(&s, vst, None) != Behandlung::Ungeklaert,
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
/// further Belege (the bank statement, the Beleg of the month).
pub(crate) async fn buchen(
    ctx: &mut Ctx,
    lauf_id: Uuid,
    gegen: Gegen,
    datum: NaiveDate,
    beleg_tag: NaiveDate,
    belege: Vec<Uuid>,
    betrag: Option<Betrag>,
) -> Result<Uuid, Error> {
    let (f, _) = lauf(ctx, lauf_id).await?;
    let l = f.laeufe.iter().find(|l| l.lauf_id == lauf_id).expect("read").clone();
    if l.buchung_id.is_some() {
        return Err(konflikt(
            "this expected expense is completed already; nothing is booked twice",
            "Diese erwartete Ausgabe ist schon erfüllt; nichts wird doppelt gebucht.",
        )
        .next("Add a further Beleg to its Buchung with fixkosten.beleg_zuordnen.")
        .next_de("Ordne einen weiteren Beleg ihrer Buchung zu."));
    }
    let s = f.stand(l.termin).clone();
    if let Some(b) = betrag.filter(|b| !passt(&s.rate, *b, None)) {
        return Err(konflikt(
            format!("{b} differs from the amount of the series ({}); has the contract changed?", s.rate.brutto),
            format!(
                "{b} weicht vom Betrag der Serie ab ({}). Hat sich der Vertrag geändert?",
                s.rate.brutto
            ),
        )
        .next("Record the Nachtrag with the new Entgelt and tax amount (fixkosten.aendern with beleg_id and ab), then link again.")
        .next_de("Erfasse den Nachtrag mit dem neuen Entgelt und Steuerbetrag bei der wiederkehrenden Ausgabe, dann ordne erneut zu."));
    }
    let (k, vst) = kategorie(ctx, &f.kategorie, l.termin).await?;
    let (schluessel, steuer) = match behandlung(&s.rate, vst, None) {
        Behandlung::Ungeklaert => {
            return Err(konflikt(
                "the contract shows no Entgelt and tax amount; the rate is not booked with or without Vorsteuer on its own",
                "Der Vertrag weist Entgelt und Steuerbetrag nicht getrennt aus; die Rate wird nicht von selbst gebucht, weder mit noch ohne Vorsteuer.",
            )
            .next("Ask the Lieferant for a Nachtrag or a Dauerrechnung with Entgelt and tax amount and record it (fixkosten.aendern with beleg_id), or change the Kategorie.")
            .next_de("Fordere beim Lieferanten einen Nachtrag oder eine Dauerrechnung mit Entgelt und Steuerbetrag an und erfasse sie bei der wiederkehrenden Ausgabe."));
        }
        Behandlung::Ohne => (k.steuerschluessel.get("0").cloned(), None),
        Behandlung::Vorsteuer { abziehbar, .. } => {
            let n = s.rate.netto.unwrap_or_default();
            let satz = (abziehbar * Betrag::ONE_HUNDRED / n).round().to_string();
            (k.steuerschluessel.get(&satz).cloned(), Some(abziehbar))
        }
    };
    let schluessel = schluessel.ok_or_else(|| {
        validation(
            format!("the Kategorie {} has no key for this rate", k.schluessel),
            format!("Die Kategorie {} hat keinen Schlüssel für diesen Satz.", k.schluessel),
        )
    })?;
    let plan = journal::plan(ctx, f.betrieb_id, datum, true).await?;
    let mut a = journal::ableiten(
        &plan,
        &Basis {
            konto: plan.konto_der_regel(&k.konto)?,
            seite: Seite::Soll,
            betrag: s.rate.brutto,
            ist_brutto: true,
            steuer,
            schluessel,
            vorsteuer_abziehbar: true,
            kostenstelle_id: None,
        },
        &Tage {
            leistung: Some(l.termin),
            rechnung: Some(s.datum),
            erhalten: Some(vollstaendig(s.datum, f.zeitraum_je_rate, beleg_tag)),
            eingang: None,
        },
    )?;
    let konto = match gegen {
        Gegen::Bank(k) => k,
        Gegen::Offen => plan.konto_der_regel("3300")?,
    };
    a.zeilen.push(journal::Zeile {
        konto,
        seite: Seite::Haben,
        betrag: s.rate.brutto,
        steuerschluessel: None,
        steuerschluessel_ab: None,
        rolle: None,
        meldedatum: None,
        bei_zahlung: false,
        leistung_meldedatum: None,
        kostenstelle_id: None,
    });
    let mut alle_belege = vec![s.beleg_id];
    if s.beleg_id != f.vertrag_beleg_id {
        alle_belege.insert(0, f.vertrag_beleg_id);
    }
    alle_belege.extend(belege);
    let (id, _) = journal::buchen(
        ctx,
        &plan,
        Neu {
            betrieb: f.betrieb_id,
            datum,
            text: format!("{}: {} {}", f.lieferant, k.satz, l.termin.format("%m/%Y")),
            zeilen: a.zeilen,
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
    const NAME: &'static str = "fixkosten.beleg_zuordnen";
    const DESCRIPTION: &'static str = "The Beleg of the month for an expected expense: completed already (by its payment), it becomes a further Beleg of that Buchung, never a second one; otherwise it books the rate against Verbindlichkeiten, which the payment later settles.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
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
                eingang::erledigen(ctx, v, "weiterer_beleg", None).await?;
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
    const NAME: &'static str = "fixkosten.bezug_bestaetigen";
    const DESCRIPTION: &'static str = "Confirm that the Teilleistung of an unpaid rate was received (at the end of the Voranmeldungszeitraum): books it against Verbindlichkeiten with the contract as Beleg. Only for a contract that names the period of every rate; otherwise the payment document or the Beleg of the month completes the invoice.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = LaufId;
    type Output = Erfuellt;
    async fn handle(p: LaufId, ctx: &mut Ctx) -> Result<Erfuellt, Error> {
        let (f, _) = lauf(ctx, p.lauf_id).await?;
        let termin = f.laeufe.iter().find(|l| l.lauf_id == p.lauf_id).expect("read").termin;
        if !f.zeitraum_je_rate {
            return Err(konflikt(
                "the contract does not name the period of each rate; the invoice is complete only with the payment document or the Beleg of the month",
                "Der Vertrag nennt den Zeitraum der einzelnen Rate nicht; vollständig ist die Rechnung erst mit dem Zahlungsbeleg oder dem Beleg des Monats.",
            )
            .next("Link the payment when it comes (bankumsatz.zuordnen), or the Beleg of the month (fixkosten.beleg_zuordnen).")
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
    }
}
