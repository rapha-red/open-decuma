//! The Kassenbuch (Books 4, #124, owner decision D-279; kb buchfuehrung/kassenbuch-und-bargeld.md,
//! section "Folgen für die Software"): one book per Kasse with a fixed opening balance, entries
//! numbered without gaps with a running balance, never below zero on any day, insert-only
//! (a mistake is a Storno entry), the day of the event and the time of recording both kept, the
//! Kassensturz as its own step. Every entry is a Buchung against the Kasse Konto. It is no cash
//! register: no sales dialog, no receipt for a cash customer, no change.

use chrono::{DateTime, Datelike, NaiveDate, Utc, Weekday};
use decuma_commands::{Code, Command, Ctx, Error, Freigabeklasse, Kind};
use decuma_core::{Betrag, Uuid};
use serde::{Deserialize, Serialize};

use crate::erfassung::{self, Bezahlt, Erfassung};
use crate::journal::{self, EigenbelegEingabe, Line, Neu, Seite};
use crate::{DE, actor_json, betrieb, not_found, validation, zahlung};

// Internal: kb, "Feste Vorgangsarten"
/// The fixed kinds of an entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[schemars(rename = "KasseArt")]
#[serde(rename_all = "snake_case")]
pub enum Art {
    Betriebseinnahme,
    Betriebsausgabe,
    Privateinlage,
    // Internal: kb: a GmbH has no Privatentnahme
    /// Not for a Kapitalgesellschaft.
    Privatentnahme,
    /// Cash paid into or taken from a bank account, through the Geldtransit Konto 1460.
    Geldtransit,
    /// The daily close of an external cash register: sums per rate, with its Beleg.
    Tagesabschluss,
    Kassendifferenz,
    Storno,
}

impl Art {
    fn as_str(self) -> &'static str {
        match self {
            Art::Betriebseinnahme => "betriebseinnahme",
            Art::Betriebsausgabe => "betriebsausgabe",
            Art::Privateinlage => "privateinlage",
            Art::Privatentnahme => "privatentnahme",
            Art::Geldtransit => "geldtransit",
            Art::Tagesabschluss => "tagesabschluss",
            Art::Kassendifferenz => "kassendifferenz",
            Art::Storno => "storno",
        }
    }
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct Kasse {
    pub kasse_id: Uuid,
    pub name: String,
    pub konto: String,
    pub anfangsbestand: Betrag,
    #[serde(rename = "opened_on", alias = "eroeffnet_am")]
    pub eroeffnet_am: NaiveDate,
    pub bestand: Betrag,
}

type KasseRow = (Uuid, String, String, Betrag, NaiveDate);

async fn kassen(ctx: &mut Ctx) -> Result<Vec<Kasse>, Error> {
    let rows: Vec<KasseRow> =
        sqlx::query_as("select id, name, konto, anfangsbestand, eroeffnet_am from kasse order by angelegt_am, id")
            .fetch_all(ctx.db())
            .await?;
    let mut out = vec![];
    for (id, name, konto, anfang, ab) in rows {
        let s: Betrag =
            sqlx::query_scalar("select coalesce(sum(betrag), 0) from kassenbuch_eintrag where kasse_id = $1")
                .bind(id)
                .fetch_one(ctx.db())
                .await?;
        out.push(Kasse {
            kasse_id: id,
            name,
            konto,
            anfangsbestand: anfang,
            eroeffnet_am: ab,
            bestand: anfang + s,
        });
    }
    Ok(out)
}

/// The Kasse cash is paid from in a capture or payment "bar": the one with `konto`, else the
/// only one. Without a Kasse "bar" is refused (D-279).
pub(crate) async fn fuer_bar(ctx: &mut Ctx, konto: Option<&str>) -> Result<Kasse, Error> {
    let alle = kassen(ctx).await?;
    if let Some(k) = konto.and_then(|k| alle.iter().find(|x| x.konto == k)) {
        return Ok(k.clone());
    }
    match alle.as_slice() {
        [k] => Ok(k.clone()),
        [] => Err(validation(
            "\"bar\" needs a Kasse; this Mandant has none",
            "„Bar“ braucht eine Kasse; hier gibt es keine.",
        )
        .next("Add a Kasse with its opening balance (cash_box.create), then record cash in its Kassenbuch.")
        .next_de("Lege eine Kasse mit ihrem Anfangsbestand an und erfasse Bargeld dann in ihrem Kassenbuch.")),
        _ => Err(validation(
            "this Mandant has several Kassen; record cash with cash_book.enter and its kasse_id",
            "Es gibt mehrere Kassen; erfasse Bargeld im Kassenbuch der passenden Kasse.",
        )),
    }
}

/// Business days between the event and its recording, Monday to Friday.
fn geschaeftstage(von: NaiveDate, bis: NaiveDate) -> i64 {
    let mut n = 0;
    let mut d = von;
    while d < bis {
        d = d.succ_opt().expect("a next day");
        if !matches!(d.weekday(), Weekday::Sat | Weekday::Sun) {
            n += 1;
        }
    }
    n
}

/// Appends an entry for Buchung `buchung` moving `betrag` (signed: in positive) on the Kasse,
/// then checks that no day ends below zero (late entries take their place in the order of days,
/// and every following day is checked again).
#[allow(clippy::too_many_arguments)]
pub(crate) async fn eintragen(
    ctx: &mut Ctx,
    k: &Kasse,
    datum: NaiveDate,
    art: Art,
    betrag: Betrag,
    text: &str,
    beleg: Option<Uuid>,
    buchung: Uuid,
    storno_von: Option<Uuid>,
) -> Result<(Uuid, i64), Error> {
    if datum < k.eroeffnet_am {
        return Err(validation(
            format!(
                "the Kasse opens on {}; an entry dated {datum} lies before",
                k.eroeffnet_am
            ),
            format!(
                "Die Kasse beginnt am {}; ein Eintrag vom {} liegt davor.",
                DE.tag(k.eroeffnet_am),
                DE.tag(datum)
            ),
        ));
    }
    let nummer: i64 =
        sqlx::query_scalar("select coalesce(max(nummer), 0) + 1 from kassenbuch_eintrag where kasse_id = $1")
            .bind(k.kasse_id)
            .fetch_one(ctx.db())
            .await?;
    let id = Uuid::new_v4();
    sqlx::query(
        "insert into kassenbuch_eintrag (mandant_id, id, kasse_id, nummer, datum, erfasst_am, art, betrag, text, beleg_id, buchung_id, storno_von, actor)
         values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13)",
    )
    .bind(ctx.target.id())
    .bind(id)
    .bind(k.kasse_id)
    .bind(nummer)
    .bind(datum)
    .bind(ctx.now)
    .bind(art.as_str())
    .bind(betrag)
    .bind(text)
    .bind(beleg)
    .bind(buchung)
    .bind(storno_von)
    .bind(actor_json(ctx)?)
    .execute(ctx.db())
    .await?;
    let tage: Vec<(NaiveDate, Betrag)> = sqlx::query_as(
        "select datum, sum(betrag) from kassenbuch_eintrag where kasse_id = $1 group by datum order by datum",
    )
    .bind(k.kasse_id)
    .fetch_all(ctx.db())
    .await?;
    let mut bestand = k.anfangsbestand;
    for (tag, s) in tage {
        bestand += s;
        if bestand < Betrag::ZERO {
            return Err(Error::new(
                Code::Conflict,
                format!("the Kasse would end {tag} at {bestand}; cash cannot go below zero (entry of {betrag})"),
            )
            .de(format!(
                "Die Kasse stünde am {} bei {}; Bargeld kann nicht unter null sinken (Eintrag über {}).",
                DE.tag(tag),
                DE.eur(bestand),
                DE.eur(betrag)
            ))
            .next("Record the missing receipt first, for example a Privateinlage or cash taken from the bank (Geldtransit), or check the day of the entry.")
            .next_de("Trag zuerst die fehlende Einnahme ein, etwa eine Privateinlage oder eine Abhebung vom Bankkonto (Geldtransit), oder prüfe das Datum des Eintrags."));
        }
    }
    if geschaeftstage(datum, ctx.heute()) > 1 {
        ctx.warn(
            "cash_box_recorded_late",
            &format!("The cash event of {datum} is recorded more than one business day later; cash receipts and payments are recorded daily (§ 146 Abs. 1 Satz 2 AO)."),
            &format!("Der Barvorgang vom {} wird mehr als einen Geschäftstag später erfasst; Kasseneinnahmen und Kassenausgaben sind täglich festzuhalten (§ 146 Abs. 1 Satz 2 AO).", DE.tag(datum)),
        );
    }
    Ok((id, nummer))
}

/// The signed amount a Buchung moved on a Konto (Soll positive).
async fn auf_konto(ctx: &mut Ctx, buchung: Uuid, konto: &str) -> Result<Betrag, Error> {
    Ok(sqlx::query_scalar(
        "select coalesce(sum(case when seite = 'soll' then betrag else -betrag end), 0) from buchungszeile where buchung_id = $1 and konto = $2",
    )
    .bind(buchung)
    .bind(konto)
    .fetch_one(ctx.db())
    .await?)
}

/// The entry of a capture or payment "bar" (Books 1 and 2 route their cash here).
pub(crate) async fn nach_buchung(
    ctx: &mut Ctx,
    k: &Kasse,
    datum: NaiveDate,
    text: &str,
    beleg: Option<Uuid>,
    buchung: Uuid,
) -> Result<(), Error> {
    let b = auf_konto(ctx, buchung, &k.konto).await?;
    let art = if b >= Betrag::ZERO {
        Art::Betriebseinnahme
    } else {
        Art::Betriebsausgabe
    };
    eintragen(ctx, k, datum, art, b, text, beleg, buchung, None).await?;
    Ok(())
}

fn linie(konto: &str, seite: Seite, betrag: Betrag) -> Line {
    Line {
        konto: konto.into(),
        seite,
        betrag,
        steuerschluessel: None,
        steuerschluessel_ab: None,
        rolle: None,
        meldedatum: None,
        bei_zahlung: false,
        leistung_meldedatum: None,
        kostenstelle_id: None,
    }
}

async fn kasse_von(ctx: &mut Ctx, id: Uuid) -> Result<Kasse, Error> {
    kassen(ctx)
        .await?
        .into_iter()
        .find(|k| k.kasse_id == id)
        .ok_or_else(|| not_found("Kasse", "Diese Kasse"))
}

// ---------- Commands ----------

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct KasseNeu {
    #[serde(default)]
    pub betrieb_id: Option<Uuid>,
    pub name: String,
    /// The Konto of the Kasse (default the Kasse Konto of the Kontenplan, SKR04 1600; a further Kasse needs an own Konto of kind aktiv).
    #[serde(default)]
    pub konto: Option<String>,
    /// The counted cash at the start of `eroeffnet_am`.
    pub anfangsbestand: Betrag,
    #[serde(rename = "opened_on", alias = "eroeffnet_am")]
    pub eroeffnet_am: NaiveDate,
}

/// `cash_box.create`: the Kassenbuch exists only once the Mandant adds a Kasse.
pub struct KasseAnlegen;

impl Command for KasseAnlegen {
    const NAME: &'static str = "cash_box.create";
    const DESCRIPTION: &'static str =
        "Add a Kasse with its fixed opening balance; from then on cash is recorded in its Kassenbuch.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = KasseNeu;
    type Output = Kasse;
    async fn handle(p: KasseNeu, ctx: &mut Ctx) -> Result<Kasse, Error> {
        let b = betrieb(ctx, p.betrieb_id).await?;
        let plan = journal::plan(ctx, b, p.eroeffnet_am, true).await?;
        let konto = match p.konto {
            Some(k) => k,
            None => plan.konto_der_rolle("kasse")?,
        };
        if plan.konten.get(&konto).is_none_or(|k| k.art != "aktiv") {
            return Err(validation(
                format!("{konto} is no Konto of kind aktiv in the Kontenplan"),
                format!("{konto} ist kein Konto der Art aktiv im Kontenplan."),
            ));
        }
        if p.anfangsbestand < Betrag::ZERO || p.name.trim().is_empty() {
            return Err(validation(
                "a Kasse has a name and an opening balance of zero or more",
                "Eine Kasse hat einen Namen und einen Anfangsbestand von null oder mehr.",
            ));
        }
        let id = Uuid::new_v4();
        sqlx::query(
            "insert into kasse (mandant_id, id, betrieb_id, name, konto, anfangsbestand, eroeffnet_am, angelegt_am) values ($1, $2, $3, $4, $5, $6, $7, $8)",
        )
        .bind(ctx.target.id())
        .bind(id)
        .bind(b)
        .bind(p.name.trim())
        .bind(&konto)
        .bind(p.anfangsbestand)
        .bind(p.eroeffnet_am)
        .bind(ctx.now)
        .execute(ctx.db())
        .await
        .map_err(|e| match e.as_database_error().and_then(|d| d.code()).as_deref() {
            Some("23505") => Error::new(Code::Conflict, "a Kasse with this Konto exists")
                .de("Eine Kasse mit diesem Konto gibt es schon.")
                .next("Give the new Kasse an own Konto (konto.create).")
                .next_de("Gib der neuen Kasse ein eigenes Konto."),
            _ => e.into(),
        })?;
        kasse_von(ctx, id).await
    }
}

pub use decuma_commands::chain::Leer;

/// `cash_box.list`.
pub struct KasseListe;

impl Command for KasseListe {
    const NAME: &'static str = "cash_box.list";
    const DESCRIPTION: &'static str = "The Kassen of the Mandant with opening balance and current balance.";
    const KIND: Kind = Kind::Query;
    type Payload = Leer;
    type Output = Vec<Kasse>;
    async fn handle(_: Leer, ctx: &mut Ctx) -> Result<Vec<Kasse>, Error> {
        betrieb(ctx, None).await?;
        kassen(ctx).await
    }
}

/// One rate of the daily close of an external register; only cash sums go into the Kassenbuch.
#[derive(Clone, Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Summe {
    pub steuersatz: Betrag,
    pub brutto: Betrag,
    /// bar (only cash); card and other non-cash sums are booked against the payment provider's
    /// Konto, not in the Kassenbuch (GoBD Rz. 55).
    pub zahlungsart: String,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EintragNeu {
    pub kasse_id: Uuid,
    #[serde(rename = "kind")]
    pub art: Art,
    /// The day of the cash event.
    #[serde(rename = "date")]
    pub datum: NaiveDate,
    /// Amount (positive) for Privateinlage, Privatentnahme and Geldtransit.
    #[serde(default)]
    #[serde(rename = "amount")]
    pub betrag: Option<Betrag>,
    #[serde(default)]
    pub text: Option<String>,
    /// Geldtransit: true when cash goes to the bank (Einzahlung), false when it comes from it.
    #[serde(default)]
    pub zur_bank: Option<bool>,
    // Internal: section Books 1
    /// Betriebseinnahme and Betriebsausgabe: the capture, paid "bar".
    #[serde(default)]
    pub erfassung: Option<Erfassung>,
    /// Tagesabschluss: its number, its Beleg and the sums per rate.
    #[serde(default)]
    pub tagesabschluss: Option<Tagesabschluss>,
    /// The Beleg (Geldtransit: the deposit slip), or the Eigenbeleg (Privateinlage, Privatentnahme).
    #[serde(default)]
    pub beleg_id: Option<Uuid>,
    #[serde(default)]
    pub eigenbeleg: Option<EigenbelegEingabe>,
    /// Personengesellschaft: the Gesellschafter of a Privateinlage or Privatentnahme.
    #[serde(default)]
    pub gesellschafter_id: Option<Uuid>,
}

#[derive(Clone, Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Tagesabschluss {
    #[serde(rename = "number")]
    pub nummer: String,
    pub beleg_id: Uuid,
    #[serde(rename = "totals")]
    pub summen: Vec<Summe>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Eingetragen {
    pub eintrag_id: Uuid,
    #[serde(rename = "number")]
    pub nummer: i64,
    pub buchung_id: Uuid,
    pub bestand: Betrag,
}

async fn juristisch(ctx: &mut Ctx) -> Result<bool, Error> {
    let art: String = sqlx::query_scalar("select mandantenart from mandant")
        .fetch_one(ctx.db())
        .await?;
    Ok(art == "juristische_person")
}

/// `cash_book.enter`.
pub struct Eintragen;

impl Command for Eintragen {
    const NAME: &'static str = "cash_book.enter";
    const DESCRIPTION: &'static str = "Record a cash event in the Kassenbuch of a Kasse: Betriebseinnahme or Betriebsausgabe (a capture paid bar), Privateinlage, Privatentnahme, Geldtransit, or the Tagesabschluss of an external register. Numbered without gaps; refused when the balance would go below zero on any day.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    const BOOKS_BELEGE: bool = true;
    type Payload = EintragNeu;
    type Output = Eingetragen;
    /// A capture paid bar: the gross of the Belegdaten it creates.
    fn betrag(p: &EintragNeu) -> Option<Betrag> {
        p.erfassung.as_ref().and_then(crate::erfassung::capture_amount)
    }
    async fn handle(p: EintragNeu, ctx: &mut Ctx) -> Result<Eingetragen, Error> {
        let b = betrieb(ctx, None).await?;
        let k = kasse_von(ctx, p.kasse_id).await?;
        let text = p.text.clone().unwrap_or_default();
        let positiv = || {
            p.betrag
                .filter(|x| *x > Betrag::ZERO)
                .ok_or_else(|| validation("give betrag, above zero", "Gib den Betrag an, über null."))
        };
        let buchung = match p.art {
            Art::Betriebseinnahme | Art::Betriebsausgabe => {
                let mut e = p.erfassung.clone().ok_or_else(|| {
                    validation(
                        "a Betriebseinnahme or Betriebsausgabe is a capture (erfassung)",
                        "Eine Betriebseinnahme oder Betriebsausgabe ist eine Erfassung (erfassung).",
                    )
                })?;
                e.bezahlt = Some(Bezahlt::Bar);
                e.belegdaten.belegdatum = e.belegdaten.belegdatum.or(Some(p.datum));
                let r = erfassung::erfassen(ctx, e, None, None, Some((k.konto.clone(), None)))
                    .await
                    .map_err(|e| e.nest("erfassung"))?;
                let id = r.buchung_id.ok_or_else(|| {
                    validation(
                        "the capture became a Rückfrage, not a Buchung; answer it first",
                        "Die Erfassung wurde zur Rückfrage, nicht zur Buchung; beantworte sie zuerst.",
                    )
                })?;
                (id, r.beleg_id)
            }
            Art::Tagesabschluss => {
                let t = p.tagesabschluss.clone().ok_or_else(|| {
                    validation(
                        "a Tagesabschluss needs its number, Beleg and sums",
                        "Ein Tagesabschluss braucht Nummer, Beleg und Summen.",
                    )
                })?;
                if t.summen.is_empty() || t.summen.iter().any(|s| s.zahlungsart != "bar") {
                    return Err(validation(
                        "only the cash sums of a Tagesabschluss go into the Kassenbuch",
                        "In das Kassenbuch gehen nur die Barsummen eines Tagesabschlusses.",
                    )
                    .next("Book card and other non-cash sums against the Konto of the payment provider, not here.")
                    .next_de("Buche Karten- und andere unbare Summen gegen das Konto des Zahlungsdienstleisters, nicht hier."));
                }
                let zeilen = t
                    .summen
                    .iter()
                    .map(|s| erfassung::ZeileErfassung {
                        kategorie: Some(
                            if s.steuersatz == Betrag::from(7) {
                                "erloes_inland_7"
                            } else {
                                "erloes_inland_19"
                            }
                            .into(),
                        ),
                        brutto: Some(s.brutto),
                        steuersatz: Some(s.steuersatz),
                        ..Default::default()
                    })
                    .collect();
                let e = Erfassung {
                    auf_berichtigung_warten: false,
                    berichtigung_zugang: None,
                    prepayment_for: None,
                    prepayments: None,
                    deducted_on_invoice: None,
                    e_rechnung_weg: None,
                    self_billing_tax: None,
                    input_tax_share: None,
                    not_paid_before: false,
                    beleg_id: Some(t.beleg_id),
                    eigenbeleg: None,
                    vorgang_id: None,
                    betrieb_id: Some(b),
                    belegdaten: erfassung::BelegdatenEingabe {
                        belegart: Some(crate::eingang::Belegart::Sonstiges),
                        aussteller: Some(format!("Tagesabschluss {}", t.nummer)),
                        belegdatum: Some(p.datum),
                        leistungsdatum: Some(p.datum),
                        rechnungsnummer: Some(t.nummer.clone()),
                        zeilen,
                        ..Default::default()
                    },
                    erstattung: false,
                    refunded_on: None,
                    bezahlt: Some(Bezahlt::Bar),
                    text: Some(format!("Tagesabschluss {}", t.nummer)),
                    geschaeftspartner_id: None,
                    bewirtung: None,
                    gift: None,
                    typical_work_clothing: None,
                    gesellschafter_id: None,
                    erstattet: None,
                    prepaid_period: None,
                    paid_in_advance: false,
                };
                let r = erfassung::erfassen(ctx, e, None, None, Some((k.konto.clone(), None)))
                    .await
                    .map_err(decuma_commands::Error::without_retry)?;
                let id = r.buchung_id.ok_or_else(|| validation("not booked", "Nicht gebucht."))?;
                (id, t.beleg_id)
            }
            Art::Privateinlage | Art::Privatentnahme => {
                if juristisch(ctx).await? {
                    return Err(validation(
                        "a Kapitalgesellschaft has no private sphere: no Privateinlage or Privatentnahme",
                        "Eine Kapitalgesellschaft hat keine Privatsphäre: keine Privateinlage und keine Privatentnahme.",
                    )
                    .next("That depends on your case. Decuma does not decide it. Book money between Gesellschafter and company by hand (buchung.post).")
                    .next_de("Das hängt von deinem Fall ab. Decuma entscheidet das nicht. Buche Geld zwischen Gesellschafter und Gesellschaft von Hand."));
                }
                let betrag = positiv()?;
                let eb = p.eigenbeleg.as_ref().ok_or_else(|| {
                    validation(
                        "a Privateinlage or Privatentnahme is evidenced by an Eigenbeleg",
                        "Eine Privateinlage oder Privatentnahme belegt ein Eigenbeleg.",
                    )
                    .next("Give eigenbeleg with rationale, empfaenger and zweck.")
                    .next_de("Gib eigenbeleg mit rationale, empfaenger und zweck an.")
                })?;
                let beleg = journal::eigenbeleg_anlegen(ctx, eb, p.datum, betrag, None).await?;
                let einlage = p.art == Art::Privateinlage;
                let privat = match crate::gesellschafter::privatkonto(ctx, p.gesellschafter_id, einlage).await? {
                    Some(x) => x,
                    None if einlage => zahlung::rollen_konto(ctx, p.datum, "privateinlage").await?,
                    None => zahlung::regel_konto(ctx, p.datum, "2101").await?,
                };
                let (soll, haben) = if einlage {
                    (k.konto.clone(), privat)
                } else {
                    (privat, k.konto.clone())
                };
                let zeilen = vec![linie(&soll, Seite::Soll, betrag), linie(&haben, Seite::Haben, betrag)];
                buchen(ctx, b, p.datum, text.clone(), zeilen, beleg).await?
            }
            Art::Geldtransit => {
                let betrag = positiv()?;
                let zur_bank = p.zur_bank.ok_or_else(|| {
                    validation(
                        "give zur_bank (true: deposit at the bank, false: cash from the bank)",
                        "Gib zur_bank an (true: Einzahlung auf die Bank, false: Abhebung).",
                    )
                })?;
                let beleg = match (&p.beleg_id, &p.eigenbeleg) {
                    (Some(x), _) => *x,
                    (None, Some(eb)) => journal::eigenbeleg_anlegen(ctx, eb, p.datum, betrag, None).await?,
                    (None, None) => return Err(journal::ohne_beleg()),
                };
                let transit = zahlung::regel_konto(ctx, p.datum, "1460").await?;
                let zeilen = if zur_bank {
                    vec![
                        linie(&transit, Seite::Soll, betrag),
                        linie(&k.konto, Seite::Haben, betrag),
                    ]
                } else {
                    vec![
                        linie(&k.konto, Seite::Soll, betrag),
                        linie(&transit, Seite::Haben, betrag),
                    ]
                };
                buchen(ctx, b, p.datum, text.clone(), zeilen, beleg).await?
            }
            Art::Kassendifferenz | Art::Storno => {
                return Err(validation(
                    "a Kassendifferenz comes from cash_count.record, a Storno from cash_book.storno",
                    "Eine Kassendifferenz kommt aus cash_count.record, ein Storno aus cash_book.storno.",
                ));
            }
        };
        let (bid, beleg) = buchung;
        let betrag = auf_konto(ctx, bid, &k.konto).await?;
        let text = if text.is_empty() {
            sqlx::query_scalar("select text from buchung where id = $1")
                .bind(bid)
                .fetch_one(ctx.db())
                .await?
        } else {
            text
        };
        let (eid, nummer) = eintragen(ctx, &k, p.datum, p.art, betrag, &text, Some(beleg), bid, None).await?;
        let bestand = kasse_von(ctx, k.kasse_id).await?.bestand;
        Ok(Eingetragen {
            eintrag_id: eid,
            nummer,
            buchung_id: bid,
            bestand,
        })
    }
}

async fn buchen(
    ctx: &mut Ctx,
    b: Uuid,
    datum: NaiveDate,
    text: String,
    zeilen: Vec<Line>,
    beleg: Uuid,
) -> Result<(Uuid, Uuid), Error> {
    let plan = journal::plan(ctx, b, datum, true).await?;
    let (id, _) = journal::buchen(
        ctx,
        &plan,
        Neu {
            betrieb: b,
            datum,
            text,
            zeilen,
            belege: vec![beleg],
            vorgang: None,
            storno_von: None,
            korrektur_von: None,
            erfassung: None,
        },
    )
    .await?;
    Ok((id, beleg))
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EintragId {
    pub eintrag_id: Uuid,
}

/// `cash_book.storno`: an entry is never changed; it is reversed by a Storno entry that names
/// it, and the correct entry is recorded anew.
pub struct Stornieren;

impl Command for Stornieren {
    const NAME: &'static str = "cash_book.storno";
    const DESCRIPTION: &'static str = "Reverse a Kassenbuch entry by a Storno entry that names it (and the Storno of its Buchung); record the correct entry anew.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = EintragId;
    type Output = Eingetragen;
    async fn handle(p: EintragId, ctx: &mut Ctx) -> Result<Eingetragen, Error> {
        betrieb(ctx, None).await?;
        let row: Option<(Uuid, i64, Uuid, Option<Uuid>, String)> =
            sqlx::query_as("select kasse_id, nummer, buchung_id, beleg_id, text from kassenbuch_eintrag where id = $1")
                .bind(p.eintrag_id)
                .fetch_optional(ctx.db())
                .await?;
        let (kasse, nummer, buchung, beleg, text) =
            row.ok_or_else(|| not_found("Kassenbuch-Eintrag", "Diesen Eintrag"))?;
        let schon: bool = sqlx::query_scalar("select exists(select 1 from kassenbuch_eintrag where storno_von = $1)")
            .bind(p.eintrag_id)
            .fetch_one(ctx.db())
            .await?;
        if schon {
            return Err(
                Error::new(Code::Conflict, format!("entry {nummer} is reversed already"))
                    .de(format!("Der Eintrag {nummer} ist schon storniert.")),
            );
        }
        let k = kasse_von(ctx, kasse).await?;
        let s = journal::stornieren(ctx, buchung).await?;
        let betrag = auf_konto(ctx, s.storno_id, &k.konto).await?;
        let heute = ctx.heute();
        let (eid, n) = eintragen(
            ctx,
            &k,
            heute,
            Art::Storno,
            betrag,
            &format!("Storno Nr. {nummer}: {text}"),
            beleg,
            s.storno_id,
            Some(p.eintrag_id),
        )
        .await?;
        let bestand = kasse_von(ctx, k.kasse_id).await?.bestand;
        Ok(Eingetragen {
            eintrag_id: eid,
            nummer: n,
            buchung_id: s.storno_id,
            bestand,
        })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Sturz {
    pub kasse_id: Uuid,
    #[serde(rename = "date")]
    pub datum: NaiveDate,
    /// The counted cash.
    pub gezaehlt: Betrag,
    /// Book the difference as an entry with Eigenbeleg (else only the proposal is returned).
    #[serde(default)]
    pub buchen: bool,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Kassensturz {
    pub sollbestand: Betrag,
    pub gezaehlt: Betrag,
    /// Counted minus Soll: below zero a Fehlbetrag, above zero an Überschuss.
    #[serde(rename = "difference")]
    pub differenz: Betrag,
    pub eintrag: Option<Eingetragen>,
}

/// `cash_count.record`: the counted balance against the book on a day; the difference is
/// proposed, and with `buchen` recorded as a Kassendifferenz with an Eigenbeleg (Fehlbetrag as
/// expense on 6300, Überschuss as income on 4830).
pub struct KassensturzErfassen;

impl Command for KassensturzErfassen {
    const NAME: &'static str = "cash_count.record";
    const DESCRIPTION: &'static str = "Compare the counted cash with the Soll balance of the Kassenbuch on a day; the difference is proposed, and with buchen recorded as a Kassendifferenz with an Eigenbeleg.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = Sturz;
    type Output = Kassensturz;
    async fn handle(p: Sturz, ctx: &mut Ctx) -> Result<Kassensturz, Error> {
        let b = betrieb(ctx, None).await?;
        let k = kasse_von(ctx, p.kasse_id).await?;
        let s: Betrag = sqlx::query_scalar(
            "select coalesce(sum(betrag), 0) from kassenbuch_eintrag where kasse_id = $1 and datum <= $2",
        )
        .bind(k.kasse_id)
        .bind(p.datum)
        .fetch_one(ctx.db())
        .await?;
        let soll = k.anfangsbestand + s;
        let differenz = p.gezaehlt - soll;
        let mut eintrag = None;
        if p.buchen && !differenz.is_zero() {
            let eb = EigenbelegEingabe {
                begruendung: format!(
                    "Kassensturz am {}: gezählt {}, Sollbestand {}",
                    DE.tag(p.datum),
                    DE.eur(p.gezaehlt),
                    DE.eur(soll)
                ),
                empfaenger: k.name.clone(),
                zweck: if differenz < Betrag::ZERO {
                    "Kassenfehlbetrag".into()
                } else {
                    "Kassenüberschuss".into()
                },
            };
            let betrag = differenz.abs();
            let beleg = journal::eigenbeleg_anlegen(ctx, &eb, p.datum, betrag, None).await?;
            let gegen =
                zahlung::regel_konto(ctx, p.datum, if differenz < Betrag::ZERO { "6300" } else { "4830" }).await?;
            let zeilen = if differenz < Betrag::ZERO {
                vec![
                    linie(&gegen, Seite::Soll, betrag),
                    linie(&k.konto, Seite::Haben, betrag),
                ]
            } else {
                vec![
                    linie(&k.konto, Seite::Soll, betrag),
                    linie(&gegen, Seite::Haben, betrag),
                ]
            };
            let text = format!("Kassendifferenz laut Kassensturz vom {}", DE.tag(p.datum));
            let (bid, beleg) = buchen(ctx, b, p.datum, text.clone(), zeilen, beleg).await?;
            let (eid, nummer) = eintragen(
                ctx,
                &k,
                p.datum,
                Art::Kassendifferenz,
                differenz,
                &text,
                Some(beleg),
                bid,
                None,
            )
            .await?;
            let bestand = kasse_von(ctx, k.kasse_id).await?.bestand;
            eintrag = Some(Eingetragen {
                eintrag_id: eid,
                nummer,
                buchung_id: bid,
                bestand,
            });
        }
        Ok(Kassensturz {
            sollbestand: soll,
            gezaehlt: p.gezaehlt,
            differenz,
            eintrag,
        })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BuchPayload {
    pub kasse_id: Uuid,
    #[serde(default)]
    pub von: Option<NaiveDate>,
    #[serde(default)]
    pub bis: Option<NaiveDate>,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "KasseEintrag")]
pub struct Eintrag {
    pub eintrag_id: Uuid,
    #[serde(rename = "number")]
    pub nummer: i64,
    #[serde(rename = "date")]
    pub datum: NaiveDate,
    #[serde(rename = "recorded_at")]
    pub erfasst_am: DateTime<Utc>,
    /// More than one business day between the event and its recording (shown, never prevented).
    pub spaet: bool,
    #[serde(rename = "kind")]
    pub art: String,
    #[serde(rename = "amount")]
    pub betrag: Betrag,
    pub bestand: Betrag,
    pub text: String,
    pub beleg_id: Option<Uuid>,
    pub buchung_id: Uuid,
    pub storno_von: Option<Uuid>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Kassenbuch {
    pub kasse: Kasse,
    pub anfangsbestand: Betrag,
    #[serde(rename = "entries", alias = "eintraege")]
    pub eintraege: Vec<Eintrag>,
    pub endbestand: Betrag,
}

type EintragRow = (
    Uuid,
    i64,
    NaiveDate,
    DateTime<Utc>,
    String,
    Betrag,
    String,
    Option<Uuid>,
    Uuid,
    Option<Uuid>,
);

/// `cash_book.get`: every entry in the order of days and numbers with the running balance.
pub struct Lesen;

impl Command for Lesen {
    const NAME: &'static str = "cash_book.get";
    const DESCRIPTION: &'static str = "The Kassenbuch of a Kasse: every entry in the order of days and numbers with the running balance, the day of the event and the time of recording.";
    const KIND: Kind = Kind::Query;
    type Payload = BuchPayload;
    type Output = Kassenbuch;
    async fn handle(p: BuchPayload, ctx: &mut Ctx) -> Result<Kassenbuch, Error> {
        betrieb(ctx, None).await?;
        let k = kasse_von(ctx, p.kasse_id).await?;
        let rows: Vec<EintragRow> = sqlx::query_as(
            "select id, nummer, datum, erfasst_am, art, betrag, text, beleg_id, buchung_id, storno_von from kassenbuch_eintrag
             where kasse_id = $1 order by datum, nummer",
        )
        .bind(k.kasse_id)
        .fetch_all(ctx.db())
        .await?;
        // Payroll without "Sieht Lohn": amount and day stay (the balance adds up), the text does not.
        let verborgen = decuma_mandant::richtlinie::lohn_verborgen(ctx).await?;
        let mut bestand = k.anfangsbestand;
        let mut anfang = k.anfangsbestand;
        let mut eintraege = vec![];
        for (id, nummer, datum, erfasst, art, betrag, text, beleg, buchung, storno) in rows {
            bestand += betrag;
            if p.von.is_some_and(|v| datum < v) {
                anfang = bestand;
                continue;
            }
            if p.bis.is_some_and(|b| datum > b) {
                break;
            }
            eintraege.push(Eintrag {
                eintrag_id: id,
                nummer,
                datum,
                spaet: geschaeftstage(datum, erfasst.date_naive()) > 1,
                erfasst_am: erfasst,
                art,
                betrag,
                bestand,
                text: if verborgen.contains_key(&buchung) {
                    "Lohnzahlung".into()
                } else {
                    text
                },
                beleg_id: beleg.filter(|_| !verborgen.contains_key(&buchung)),
                buchung_id: buchung,
                storno_von: storno,
            });
        }
        let endbestand = eintraege.last().map_or(anfang, |e| e.bestand);
        Ok(Kassenbuch {
            kasse: k,
            anfangsbestand: anfang,
            eintraege,
            endbestand,
        })
    }
}
