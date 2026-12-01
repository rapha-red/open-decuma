//! The Einnahmenüberschussrechnung of a year as a Meldung over the payments of the Journal (kb
//! jahresabschluss/euer-und-anlage-aveuer.md, "Die EÜR als Bericht über ein doppeltes Journal"):
//! a Buchung paid at once counts on its day; a Buchung that opened an Offener Posten counts with
//! each payment of Books 2 (`zahlung`) on its day, net amount and tax in proportion; a payment
//! Buchung itself counts nothing (its money counts through the Posten it settles); what settles a
//! Posten without a payment (a correction of its open rest, Skonto, a business waiver) counts
//! nothing, an Aufrechnung counts; an Anzahlung counts when it is paid, its set-off not again; a fee
//! the bank kept is an expense, an exchange difference only the euro that flowed; Buchungen without money (Abschreibung, Umbuchung) count nothing; the Abschreibung comes from the
//! Anlagenverzeichnis through the Anlage AVEÜR. A Konto of Ertrag or Aufwand without a line is a
//! Rückfrage the person answers once (Angabe `zeile.<Konto>`), the group of an asset in the Anlage
//! AVEÜR too (Angabe `gruppe.<Anlage>`).

use std::collections::{BTreeMap, BTreeSet};

use chrono::{Datelike, NaiveDate};
use decuma_abschluss::afa::Linear;
use decuma_buchhaltung::regeln;
use decuma_commands::{Code, Ctx, Error};
use decuma_core::{Betrag, Uuid};
use decuma_mandant::mandant::Gewinnermittlung;
use decuma_meldung::tx;
use serde_json::{Value, json};

use crate::euer::{self as eu, Anlagegut, Posten, Wiederkehrend};
use crate::jahr_meldung::{Berechnung, Frage, Zeile, zwei};

/// The labels of the lines of the Anlage EÜR 2026 the report fills (kb, "Anlage EÜR 2026"); another
/// year reads them through `Formular::zeile_2026` (the labels are the same, the numbers move).
fn zeilenname(z: u32) -> &'static str {
    match z {
        8 => "Einkunftsart",
        12 => "Betriebseinnahmen als Kleinunternehmer",
        13 => "Davon nicht steuerbare Umsätze sowie Umsätze nach § 19 Abs. 2 und § 19a UStG",
        15 => "Umsatzsteuerpflichtige Betriebseinnahmen",
        16 => "Steuerfreie und nicht steuerbare Betriebseinnahmen",
        17 => "Vereinnahmte Umsatzsteuer",
        18 => "Vom Finanzamt erstattete Umsatzsteuer",
        19 => "Veräußerung von Anlagevermögen",
        23 => "Summe der Betriebseinnahmen",
        34 => "AfA auf bewegliche Wirtschaftsgüter",
        37 => "Geringwertige Wirtschaftsgüter",
        39 => "Restbuchwerte ausgeschiedener Anlagegüter",
        40 => "Miete für Geschäftsräume",
        20 => "Private Kfz-Nutzung",
        44 => "Telekommunikation",
        46 => "Fortbildungskosten",
        52 => "Arbeitsmittel",
        58 => "Gezahlte abziehbare Vorsteuer",
        63 => "Geschenke",
        65 => "Verpflegungsmehraufwendungen",
        66 => "Aufwendungen für ein häusliches Arbeitszimmer",
        67 => "Tagespauschale für die Tätigkeit in der häuslichen Wohnung",
        68 => "Sonstige beschränkt abziehbare und nicht abziehbare Betriebsausgaben",
        72 => "Fahrtkosten für nicht zum Betriebsvermögen gehörende Fahrzeuge",
        73 => "Fahrtkosten für Wege zwischen Wohnung und erster Betriebsstätte (abzuziehen)",
        74 => "Mindestens abziehbare Fahrtkosten (Entfernungspauschale)",
        59 => "An das Finanzamt gezahlte Umsatzsteuer",
        76 => "Summe der Betriebsausgaben",
        98 => "Steuerpflichtiger Gewinn oder Verlust",
        _ => "Zeile der Anlage EÜR",
    }
}

struct Regeln {
    konten: BTreeMap<(String, Option<String>), u32>,
    steuer: u32,
    vorsteuer: u32,
    finanzamt: Option<(String, u32, u32)>,
    einkunftsart: (u32, u32, u32),
    anlage: (u32, u32),
    formular: eu::Formular,
    /// The line of Arbeitsmittel, where typical work clothing stands (euer_nachtrag_3).
    arbeitsmittel: Option<u32>,
}

fn regeln_aus(e: &[Value], kr: &str) -> Option<Regeln> {
    let n = |x: &Value, k: &str| x[k].as_u64().map(|v| v as u32);
    let typ = |t: &'static str| e.iter().filter(move |x| x["typ"] == t);
    let mut konten = BTreeMap::new();
    for x in typ("konto").filter(|x| x["kontenrahmen"] == kr) {
        konten.insert(
            (
                x["konto"].as_str()?.to_string(),
                x["steuerschluessel"].as_str().map(Into::into),
            ),
            n(x, "zeile")?,
        );
    }
    let st = typ("steuer").next()?;
    let ea = typ("einkunftsart").next()?;
    let an = typ("anlage").next()?;
    Some(Regeln {
        konten,
        steuer: n(st, "steuer")?,
        vorsteuer: n(st, "vorsteuer")?,
        finanzamt: typ("finanzamt")
            .find(|x| x["kontenrahmen"] == kr)
            .and_then(|x| Some((x["konto"].as_str()?.to_string(), n(x, "abfluss")?, n(x, "zufluss")?))),
        einkunftsart: (n(ea, "zeile")?, n(ea, "freiberuflich")?, n(ea, "gewerbebetrieb")?),
        anlage: (n(an, "linear")?, n(an, "gwg")?),
        formular: eu::Formular::aus(e)?,
        arbeitsmittel: typ("arbeitsmittel").next().and_then(|x| n(x, "zeile")),
    })
}

/// The window of the ten-day rule around the turn into `wende`: a Voranmeldung of the last period
/// of the old year is due on 10 January (§ 18 Abs. 1 UStG, no Dauerfristverlängerung).
fn ust_wiederkehrend(d: NaiveDate) -> Option<Wiederkehrend> {
    let wende = if d.month() == 12 { d.year() + 1 } else { d.year() };
    let faellig = NaiveDate::from_ymd_opt(wende, 1, 10)?;
    let ab = NaiveDate::from_ymd_opt(wende - 1, 12, 22)?;
    (d >= ab && d <= faellig).then_some(Wiederkehrend {
        faellig,
        jahr: wende - 1,
    })
}

type Zeilen = Vec<(
    Uuid,
    NaiveDate,
    Option<Value>,
    String,
    String,
    Betrag,
    Option<String>,
    Option<String>,
)>;

pub struct Ergebnis {
    pub e: eu::Ergebnis,
    pub aveuer: eu::Aveuer,
    pub rueckfragen: Vec<Frage>,
    /// The limits of § 141 AO the Betrieb exceeds (warning only).
    pub grenze: Vec<eu::Ueberschritten>,
    /// Home office, car and gifts (Zeilen 20, 63 to 74 of 2026).
    pub abzug: serde_json::Map<String, Value>,
    pub abzug_warnungen: Vec<(&'static str, String, String)>,
    /// The depreciation and GWG of the year from the Anlagenverzeichnis (not by payment day).
    pub abschreibung: Betrag,
    /// The lines of the year's form (the profit is in `e.zeilen[formular.gewinn]`).
    pub formular: eu::Formular,
    /// A case the report does not compute: the refusal of its Freigabe.
    pub unsupported: Option<Error>,
}

/// A row of `zahlung`: what settled a Posten.
struct Ausgleich {
    buchung: Uuid,
    posten: Uuid,
    betrag: Betrag,
    datum: NaiveDate,
    weg: String,
    konto: String,
    /// forderung, verbindlichkeit or anzahlung.
    art: String,
    /// The correction of the open rest of the same invoice, or an objection to a credit note.
    minderung: bool,
    /// A waiver: the answer given with it.
    business_reason: Option<bool>,
    /// The Buchung was reversed: it settles nothing (as in `open_item.list`).
    storniert: bool,
    /// Taken over from another bookkeeping: the counter Konto says what it is.
    uebernommen: bool,
}

type AusgleichRow = (
    Uuid,
    Uuid,
    Betrag,
    NaiveDate,
    String,
    String,
    String,
    bool,
    Option<bool>,
    bool,
    bool,
);

/// Not by the way `verrechnung`: an Aufrechnung and the Verrechnung of Anzahlungen carry it too.
async fn ausgleiche(ctx: &mut Ctx) -> Result<Vec<Ausgleich>, Error> {
    let rows: Vec<AusgleichRow> = sqlx::query_as(
        "select z.buchung_id, z.posten_id, z.betrag, z.datum, z.weg, z.konto, z.art,
           coalesce(b.erfassung ? 'objection_of', false)
             or (z.weg = 'verrechnung' and coalesce(b.erfassung->>'refund', b.erfassung->>'erstattung', '') = 'true'),
           case when z.weg = 'erlass' then (b.erfassung->>'business_reason')::boolean end,
           exists(select 1 from buchung s where s.storno_von = b.id), coalesce(b.erfassung ? 'umstieg', false)
         from zahlung z join buchung b on b.id = z.buchung_id order by z.datum, z.betrag >= 0, b.nummer, z.id",
    )
    .fetch_all(ctx.db())
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| Ausgleich {
            buchung: r.0,
            posten: r.1,
            betrag: r.2,
            datum: r.3,
            weg: r.4,
            konto: r.5,
            art: r.6,
            minderung: r.7,
            business_reason: r.8,
            storniert: r.9,
            uebernommen: r.10,
        })
        .collect())
}

/// The lines of a Buchung as the report reads them: Konto, side, amount, key, role.
type Buchungszeilen = Vec<(String, String, Betrag, Option<String>, Option<String>)>;

/// Haben less Soll of the lines `nur` keeps.
fn haben(l: &Buchungszeilen, nur: impl Fn(&str, Option<&str>) -> bool) -> Betrag {
    l.iter()
        .filter(|x| nur(&x.0, x.4.as_deref()))
        .map(|x| if x.1 == "haben" { x.2 } else { -x.2 })
        .sum()
}

/// The SKR04 Konten a Skonto is booked on (skonto::zeilen); on an asset, its own Konto.
const SKONTO: [&str; 4] = ["5731", "5736", "4731", "4736"];

/// The lines of an invoice that share a Steuerschlüssel, as one line of `eu::settle`: the groups and
/// their gross. One group where the lines do not add up to what is owed.
fn gruppen(
    l: &Buchungszeilen,
    owed: Betrag,
    schuld: bool,
    konto: impl Fn(&str) -> bool,
) -> (Vec<Option<String>>, Vec<Betrag>) {
    let mut g: BTreeMap<Option<String>, Betrag> = BTreeMap::new();
    for x in l.iter().filter(|x| !konto(&x.0)) {
        let soll = if x.1 == "soll" { x.2 } else { -x.2 };
        *g.entry(x.3.clone()).or_default() += if schuld { soll } else { -soll };
    }
    g.retain(|_, b| !b.is_zero());
    if g.values().any(|b| *b < Betrag::ZERO) || g.values().copied().sum::<Betrag>() != owed {
        return (vec![], vec![owed]);
    }
    g.into_iter().unzip()
}

/// The lines of a supplier's Endrechnung without what its Anzahlungen paid (kb, "Anzahlungen": they
/// counted at their payment). The Endrechnung takes their net amount from their Konto.
fn ohne_anzahlungen(mut l: Buchungszeilen, anzahlungen: &[&Buchungszeilen]) -> Buchungszeilen {
    for a in anzahlungen {
        for x in a.iter().filter(|x| x.4.as_deref() == Some("basis") && x.1 == "soll") {
            let Some(aus) = l
                .iter_mut()
                .find(|y| y.0 == x.0 && y.1 == "haben" && y.3.is_none() && y.2 >= x.2)
            else {
                continue;
            };
            aus.2 -= x.2;
            let mut rest = x.2;
            for gleich in [true, false] {
                for y in l
                    .iter_mut()
                    .filter(|y| y.4.as_deref() == Some("basis") && y.1 == "soll" && (y.3 == x.3) == gleich)
                {
                    let t = rest.min(y.2);
                    y.2 -= t;
                    rest -= t;
                }
            }
        }
    }
    l.retain(|x| !x.2.is_zero());
    l
}

/// The Angabe that says what a taken-over settlement was: `payment` or `reduction`.
pub const SETTLEMENT: &str = "settlement.";

/// The counter Konto of a taken-over settlement by its function (kb
/// accounting/konten-je-funktion-skr03-skr04.md; `skr04` is the SKR04 number of the function).
fn counter(
    k: &decuma_buchhaltung::journal::Konto,
    own_account: bool,
    input_tax: bool,
    output_tax: bool,
) -> eu::Counter {
    use eu::Counter as C;
    let nr = k.skr04.as_deref().unwrap_or(&k.nummer);
    let position = k.position.as_deref().unwrap_or_default();
    match k.rolle.as_deref() {
        Some("bank" | "kasse" | "privateinlage") => return C::Money,
        Some("forderungen" | "verbindlichkeiten") => return C::OtherParty,
        _ => {}
    }
    if own_account || nr == "1460" || k.art == "eigenkapital" {
        C::Money
    } else if input_tax {
        C::InputTax
    } else if output_tax {
        C::OutputTax
    } else if position.starts_with("aktiva.A") {
        C::FixedAsset
    } else if matches!(nr, "4710" | "4711" | "4720" | "4721" | "4730" | "4731" | "4736") {
        C::RevenueReduction
    } else if matches!(nr, "6930" | "6931" | "6936") {
        C::BadDebt
    } else if k.art == "aufwand" {
        C::Expense
    } else if position == "guv.1" {
        C::Revenue
    } else {
        C::Other
    }
}

/// The Angabe that answers whether a waiver had a business reason: `business` or `private`.
pub const WAIVER: &str = "waiver.";

/// The Angabe `zeile.advance.<Buchung>`: the line of a received Anzahlung, as a person says it.
const ADVANCE: &str = "advance.";
/// The Angabe which lines money back on an invoice is of: `return.<Buchung of the money>`.
pub(crate) const RETURN: &str = "return.";

/// The treatment of a received Anzahlung by its key (the keys of anzahlung::pruefen and § 13b).
fn treatment(plan: &decuma_buchhaltung::journal::Plan, key: &str) -> eu::Advance {
    use eu::Advance as A;
    if key == decuma_buchhaltung::journal::KLEINUNTERNEHMER {
        return A::SmallBusiness;
    }
    let Ok(r) = plan.regel(key) else { return A::Open };
    if r.richtung != "ausgang" || r.meldezeitraum == "keine" {
        return A::Open;
    }
    match (r.steuer_schuldet.as_deref(), r.satz) {
        (Some("empfaenger"), _) => A::Untaxed,
        (Some(_), Some(s)) if r.anzahlung_bei_zahlung && s.is_zero() => A::Untaxed,
        (Some(_), Some(_)) if r.anzahlung_bei_zahlung => A::Taxed,
        (None, None) if key.starts_with("NSTB_") => A::NotTaxable,
        (None, None) => A::Untaxed,
        _ => A::Open,
    }
}

/// The EÜR of one Betrieb (None: the main Betrieb) from its own Journal.
pub async fn rechnen(ctx: &mut Ctx, jahr: i32, betrieb: Option<Uuid>) -> Result<Ergebnis, Error> {
    rechnen_bis(ctx, jahr, betrieb, None).await
}

/// As `rechnen`, counting only the payments up to `bis` (the tax estimate of the running year,
/// #207); the Anlagenverzeichnis still gives the depreciation of the whole year.
pub async fn rechnen_bis(
    ctx: &mut Ctx,
    jahr: i32,
    betrieb: Option<Uuid>,
    bis_zahlung: Option<NaiveDate>,
) -> Result<Ergebnis, Error> {
    let sp = ctx.sprache;
    let bis = NaiveDate::from_ymd_opt(jahr, 12, 31)
        .ok_or_else(|| Error::new(Code::Validation, "no such year").de("Dieses Jahr gibt es nicht."))?;
    match decuma_mandant::mandant::gewinnermittlung(ctx, bis).await? {
        Some(Gewinnermittlung::Einnahmenueberschuss) => {}
        None => return Err(decuma_mandant::mandant::gewinnermittlung_fehlt(ctx).await?),
        Some(Gewinnermittlung::Bilanz) => return Err(Error::new(
            Code::NotAllowed,
            "this Betrieb keeps a balance sheet; the Einnahmenüberschussrechnung is for a Betrieb that determines its profit by it",
        )
        .de("Dieser Betrieb bilanziert; die Einnahmenüberschussrechnung gibt es nur für einen Betrieb, der seinen Gewinn so ermittelt.")
        .next("Use the Jahresabschluss and the E-Bilanz of the year.")
        .next_de("Jahresabschluss und E-Bilanz des Jahres nutzen")),
    }
    let betrieb = decuma_buchhaltung::betrieb(ctx, betrieb).await?;
    let (art, mitteilung): (Option<String>, Option<NaiveDate>) =
        sqlx::query_as("select taetigkeitsart, buchfuehrungspflicht_mitteilung_am from betrieb where id = $1")
            .bind(betrieb)
            .fetch_one(ctx.db())
            .await?;
    let freiberuflich = art.as_deref() == Some("freiberuflich");
    // § 141 Abs. 2 Satz 1 AO: books from the Wirtschaftsjahr after the notice of the Finanzamt.
    if let Some(m) = mitteilung
        && !eu::zulaessig(false, freiberuflich, Some(m), jahr)
    {
        return Err(Error::new(
            Code::NotAllowed,
            format!("the Finanzamt's notice of {m} requires books from the Wirtschaftsjahr after it; no Einnahmenüberschussrechnung for {jahr}"),
        )
        .de(format!(
            "Nach der Mitteilung des Finanzamts vom {} führst du ab dem folgenden Wirtschaftsjahr Bücher; für {jahr} gibt es keine Einnahmenüberschussrechnung.",
            decuma_commands::Sprache::De.tag(m)
        ))
        .next("Prepare the Jahresabschluss of the year, or correct the date of the notice.")
        .next_de("Jahresabschluss des Jahres aufstellen, oder das Datum der Mitteilung berichtigen"));
    }
    let r = regeln::version(ctx, "abschluss", "euer", bis)
        .await
        .map_err(|_| decuma_abschluss::regeln::ohne_regeln(jahr, "euer"))?;
    let plan = decuma_buchhaltung::journal::plan(ctx, betrieb, bis, false).await?;
    let rg = regeln_aus(&r.inhalt, &plan.version.kennung)
        .ok_or_else(|| Error::new(Code::Internal, "rule data abschluss euer"))?;
    let angaben = crate::jahr_meldung::angaben_lesen(ctx, crate::jahr_meldung::EUER, jahr).await?;
    // ponytail: every Buchung of the Betrieb is read; a window around the year when books grow.
    let zeilen: Zeilen = sqlx::query_as(
        "select b.id, b.datum, b.erfassung, l.konto, l.seite, l.betrag, l.steuerschluessel, l.rolle from buchungszeile l
           join buchung b on b.id = l.buchung_id where b.betrieb_id = $1 order by b.nummer, l.pos",
    )
    .bind(betrieb)
    .fetch_all(ctx.db())
    .await?;
    let ausgleiche = ausgleiche(ctx).await?;
    let zahlbuchungen: BTreeSet<Uuid> = ausgleiche
        .iter()
        .filter(|z| z.buchung != z.posten)
        .map(|z| z.buchung)
        .collect();
    // The private use of a car (car.post_private_use) and its Storno move no money: they count on their day.
    let kfz: BTreeSet<Uuid> = sqlx::query_scalar(
        "select b.id from buchung b where b.betrieb_id = $1 and (b.erfassung ? $2
            or exists(select 1 from buchung o where o.id = b.storno_von and o.erfassung ? $2))",
    )
    .bind(betrieb)
    .bind(crate::car_private_use::MARKER)
    .fetch_all(ctx.db())
    .await?
    .into_iter()
    .collect();
    let mut je: BTreeMap<Uuid, (NaiveDate, Option<Value>, Buchungszeilen)> = BTreeMap::new();
    for (id, d, erf, k, s, b, st, rolle) in zeilen {
        je.entry(id).or_insert((d, erf, vec![])).2.push((k, s, b, st, rolle));
    }
    let rolle = |k: &str| plan.konten.get(k).and_then(|x| x.rolle.clone());
    let kontoart = |k: &str| plan.konten.get(k).map(|x| x.art.clone()).unwrap_or_default();
    let mut rueckfragen = vec![];
    let mut unsupported = None;
    // The answers on money back, of any year: the invoice of an earlier year stays settled as answered.
    let returns: BTreeMap<String, Value> = sqlx::query_as(
        "select zeile, wert from meldung_angabe where meldungsart = $1 and zeile like 'return.%' order by erfasst_am",
    )
    .bind(crate::jahr_meldung::EUER)
    .fetch_all(ctx.db())
    .await?
    .into_iter()
    .collect();
    // What was paid on each Posten: (Posten, day, amount); a Buchung that reduces it without money.
    let skonto: Vec<String> = SKONTO.iter().filter_map(|k| plan.konto_der_regel(k).ok()).collect();
    let mut ereignisse: BTreeMap<Uuid, Vec<(Uuid, NaiveDate, eu::Event)>> = BTreeMap::new();
    // (Posten, Buchung) of what reduced a price.
    let mut minderungen: Vec<(Uuid, Uuid)> = vec![];
    let personenkonto = |k: &str| matches!(rolle(k).as_deref(), Some("forderungen" | "verbindlichkeiten"));
    let owed = |l: &Buchungszeilen| -> Betrag { l.iter().filter(|x| personenkonto(&x.0)).map(|x| x.2).sum() };
    // A supplier's Endrechnung without its Anzahlungen.
    let bereinigt: BTreeMap<Uuid, Buchungszeilen> = je
        .iter()
        .filter_map(|(id, (_, erf, l))| {
            let a: Vec<&Buchungszeilen> = erf.as_ref()?["prepayments"]
                .as_array()?
                .iter()
                .filter_map(|a| je.get(&a.as_str()?.parse::<Uuid>().ok()?).map(|b| &b.2))
                .collect();
            Some((*id, ohne_anzahlungen(l.clone(), &a)))
        })
        .collect();
    for (id, l) in bereinigt {
        if let Some(b) = je.get_mut(&id) {
            b.2 = l;
        }
    }
    let erhaltene = plan.konto_der_regel("3250").ok();
    let eigene: BTreeSet<String> = sqlx::query_scalar("select konto from bankkonto")
        .fetch_all(ctx.db())
        .await?
        .into_iter()
        .collect();
    for z in ausgleiche.iter().filter(|z| !z.storniert && je.contains_key(&z.posten)) {
        let l = je.get(&z.buchung).map(|b| &b.2);
        let schuld = z.art == "verbindlichkeit";
        let abzug = |l: &Buchungszeilen| {
            let h = haben(l, |k, r| {
                r == Some("basis") && (skonto.iter().any(|s| s == k) || (schuld && k.starts_with('0')))
            });
            if schuld { h } else { -h }
        };
        // The set-off of received Anzahlungen: they counted when received.
        let verrechnet = !schuld
            && z.weg == "verrechnung"
            && l.is_some_and(|l| l.iter().any(|x| Some(&x.0) == erhaltene.as_ref() && x.1 == "soll"));
        let gegenkonto = plan.konten.get(&z.konto).filter(|_| z.uebernommen);
        let how = if z.minderung || verrechnet {
            eu::Settlement::Reduction
        } else if let Some(k) = gegenkonto {
            let st = |f: fn(&regeln::SchluesselRegel) -> Option<&String>| {
                plan.schluessel
                    .iter()
                    .filter_map(f)
                    .any(|x| plan.konto_der_regel(x).is_ok_and(|x| x == k.nummer))
            };
            let c = counter(
                k,
                eigene.contains(&k.nummer),
                st(|r| r.konto_vorsteuer.as_ref()),
                st(|r| r.konto_steuer.as_ref()),
            );
            let schluessel = format!("{SETTLEMENT}{}", z.buchung);
            match eu::imported_settlement(schuld, c) {
                eu::Imported::Payment | eu::Imported::SetOff => eu::Settlement::Paid,
                eu::Imported::Reduction | eu::Imported::CostReduction => eu::Settlement::Reduction,
                eu::Imported::Ask => match angaben.get(&schluessel).and_then(Value::as_str) {
                    Some("payment") => eu::Settlement::Paid,
                    Some("reduction") => eu::Settlement::Reduction,
                    _ => {
                        if z.datum.year() == jahr {
                            rueckfragen.push(Frage {
                                schluessel,
                                frage: tx(
                                    sp,
                                    format!("On {} an imported row settles {} against Konto {} {}: was it a payment (payment) or was the price lowered (reduction)?", z.datum, z.betrag, k.nummer, k.bezeichnung),
                                    format!(
                                        "Am {} gleicht eine übernommene Zeile {} gegen das Konto {} {} aus: War das eine Zahlung (payment), oder wurde der Preis gemindert (reduction)?",
                                        decuma_commands::Sprache::De.tag(z.datum),
                                        decuma_commands::Sprache::De.eur(z.betrag),
                                        k.nummer,
                                        k.bezeichnung
                                    ),
                                ),
                                norm: "§ 11 Abs. 1 Satz 1, Abs. 2 Satz 1 EStG".into(),
                            });
                        }
                        // Open: the own Forderung counts as received, the debt not as paid.
                        if schuld {
                            eu::Settlement::Reduction
                        } else {
                            eu::Settlement::Paid
                        }
                    }
                },
            }
        } else if z.weg == "erlass" {
            let klein = decuma_buchhaltung::ausfall::kleindifferenz_grenze(ctx, z.datum).await;
            let antwort = angaben.get(&format!("{WAIVER}{}", z.buchung)).and_then(Value::as_str);
            let business = z.business_reason == Some(true)
                || klein.is_ok_and(|g| decuma_buchhaltung::ausgaben::rest_erlassen_anbieten(z.betrag, g))
                || antwort == Some("business");
            let gefragt = !business && z.datum.year() == jahr;
            if gefragt && antwort == Some("private") {
                unsupported = Some(not_computed(
                    "a rest was waived for private reasons; how it counts depends on your case",
                    "Auf einen Rest wurde aus privaten Gründen verzichtet; wie er zählt, hängt von deinem Fall ab.",
                ));
            } else if gefragt {
                rueckfragen.push(Frage {
                    schluessel: format!("{WAIVER}{}", z.buchung),
                    frage: tx(
                        sp,
                        format!("On {} a rest of {} was waived: for a business reason (business) or for private reasons (private)?", z.datum, z.betrag),
                        format!(
                            "Am {} wurde auf einen Rest von {} verzichtet: aus betrieblichem (business) oder aus privatem Grund (private)?",
                            decuma_commands::Sprache::De.tag(z.datum),
                            decuma_commands::Sprache::De.eur(z.betrag)
                        ),
                    ),
                    norm: "§ 4 Abs. 1 Satz 2, § 11 Abs. 1 Satz 1 EStG".into(),
                });
            }
            // Open: the own Forderung counts as received, the debt not as paid (never less profit).
            if business || schuld {
                eu::Settlement::Reduction
            } else {
                eu::Settlement::Paid
            }
        } else {
            match l.filter(|l| abzug(l) > Betrag::ZERO) {
                Some(l) => eu::Settlement::Discount {
                    money: haben(l, |k, _| k == z.konto).abs(),
                },
                None => eu::Settlement::Paid,
            }
        };
        if how != eu::Settlement::Paid && !verrechnet {
            minderungen.push((z.posten, z.buchung));
        }
        let e = ereignisse.entry(z.posten).or_default();
        let gezahlt = eu::paid(z.betrag, how);
        if !gezahlt.is_zero() {
            e.push((z.buchung, z.datum, eu::Event::Paid(gezahlt)));
        }
        let offen = z.betrag - gezahlt;
        if offen > Betrag::ZERO {
            // Per line where the Buchung says which, else in proportion.
            let p = &je[&z.posten].2;
            let (g, _) = gruppen(p, owed(p), schuld, personenkonto);
            let je_gruppe: Option<Vec<Betrag>> = l.filter(|_| z.minderung || verrechnet).and_then(|l| {
                let (k, b) = gruppen(l, owed(l), !schuld, personenkonto);
                let b = eu::proportional(offen, &b);
                (!g.is_empty() && !k.is_empty() && k.iter().all(|k| g.contains(k))).then(|| {
                    g.iter()
                        .map(|x| k.iter().position(|y| y == x).map_or(Betrag::ZERO, |i| b[i]))
                        .collect()
                })
            });
            e.push((
                z.buchung,
                z.datum,
                je_gruppe.map_or(eu::Event::ReducedAll(offen), eu::Event::Reduced),
            ));
        }
    }
    // The assets of the Anlagenverzeichnis. Their cost does not follow the payment: what reduces
    // the price (a correction, Skonto, a waiver) lowers it, only the Vorsteuer follows the payment
    // (§ 4 Abs. 3 Satz 3 EStG; kb, "Ausgleich ohne Leistung").
    #[allow(clippy::type_complexity)]
    let mut anlagen: Vec<(Uuid, String, String, Betrag, NaiveDate, Option<i32>, bool, Uuid, String)> = sqlx::query_as(
        "select id, bezeichnung, behandlung, anschaffungskosten, lieferung, jahre, voll_im_ersten_jahr, buchung_id, konto
           from anlage where betrieb_id = $1 order by lieferung, angelegt_am",
    )
    .bind(betrieb)
    .fetch_all(ctx.db())
    .await?;
    let mut anlage_gemindert: BTreeSet<Uuid> = BTreeSet::new();
    let mut gemindert: BTreeMap<Uuid, Vec<(i32, Betrag)>> = BTreeMap::new();
    let mut gwg_gemindert = Betrag::ZERO;
    let mut verschieden: BTreeSet<Uuid> = BTreeSet::new();
    for (aid, _, beh, ak, lief, _, _, kauf, konto) in &mut anlagen {
        let mut m: BTreeSet<Uuid> = decuma_buchhaltung::gutschrift::corrections_of(ctx, *kauf)
            .await?
            .into_iter()
            .collect();
        m.extend(minderungen.iter().filter(|x| x.0 == *kauf).map(|x| x.1));
        let basis = |r: Option<&str>| matches!(r, Some("basis" | "nicht_abziehbar"));
        // The invoice is the asset alone: a reduction booked on another Konto is its too.
        let allein = je
            .get(kauf)
            .is_some_and(|b| b.2.iter().all(|x| x.0 == *konto || !basis(x.4.as_deref())));
        for id in m {
            let Some((datum, _, l)) = je.get(&id) else { continue };
            let mut x = haben(l, |k, _| k == konto.as_str());
            if x.is_zero() && allein {
                x = haben(l, |_, r| basis(r));
                anlage_gemindert.insert(id);
            }
            if x <= Betrag::ZERO {
                continue;
            }
            // It arises with the correction document, the money may come back later.
            let beleg: Option<NaiveDate> = sqlx::query_scalar(
                "select (d.felder->'belegdatum'->>'wert')::date from buchung_beleg bb join lateral
                   (select felder from belegdaten x where x.beleg_id = bb.beleg_id order by erfasst_am desc, nr desc limit 1) d on true
                 where bb.buchung_id = $1 and d.felder->'belegart'->>'wert' = 'credit_note' limit 1",
            )
            .bind(id)
            .fetch_optional(ctx.db())
            .await?
            .flatten();
            let (j, geld) = (beleg.unwrap_or(*datum).year(), datum.year());
            let beruehrt = j == jahr || geld == jahr;
            if beh.as_str() == "sammelposten" {
                if beruehrt {
                    unsupported = Some(reduced_not_computed());
                }
            } else if j <= lief.year() {
                *ak -= x;
            } else if beh.as_str() == "gwg" {
                if j == jahr {
                    gwg_gemindert += x;
                }
                if beruehrt && j != geld {
                    unsupported = Some(reduced_not_computed());
                }
            } else if j <= jahr {
                gemindert.entry(*aid).or_default().push((j, x));
            }
            if beh.as_str() == "gwg" && j <= lief.year() && beruehrt && j != geld {
                unsupported = Some(reduced_not_computed());
            }
            if j != geld {
                verschieden.insert(*aid);
            }
        }
    }
    // A received Anzahlung counts when received: the Entgelt by its treatment, the tax collected.
    let mut posten = vec![];
    // (Buchung, day, key, amount) of what was received on Erhaltene Anzahlungen, or set off against it by hand.
    let mut advances: Vec<(Uuid, NaiveDate, Option<String>, Betrag)> = vec![];
    let voll = |t: &NaiveDate| bis_zahlung.is_none_or(|b| *t <= b);
    let einzeln = |zeile: u32, betrag: Betrag, tag: NaiveDate| Posten {
        zeile,
        betrag,
        steuer: Betrag::ZERO,
        steuerzeile: None,
        gezahlt: tag,
        wiederkehrend: None,
    };
    for z in ausgleiche
        .iter()
        .filter(|z| !z.storniert && z.art == "anzahlung" && voll(&z.datum))
    {
        let Some((_, _, l)) = je.get(&z.buchung) else { continue };
        for x in l.iter() {
            let v = if x.1 == "haben" { x.2 } else { -x.2 };
            match x.4.as_deref() {
                Some("steuer") => posten.push(einzeln(rg.steuer, v, z.datum)),
                // A fee the bank kept is a line of its own (below).
                Some("basis") if Some(&x.0) == erhaltene.as_ref() => {
                    advances.push((z.buchung, z.datum, x.3.clone(), v))
                }
                _ => {}
            }
        }
    }
    let mut offen: BTreeMap<String, String> = BTreeMap::new();
    let mut sonder = vec![];
    let zeile_von = |k: &str, st: &Option<String>| {
        rg.konten
            .get(&(k.to_string(), st.clone()))
            .or(rg.konten.get(&(k.to_string(), None)))
            .copied()
            .or_else(|| {
                angaben
                    .get(&format!("zeile.{k}"))
                    .and_then(|v| v.as_str()?.parse().ok())
            })
    };
    // What a payment Buchung books beside the items it settles: a fee the bank kept is an expense of
    // its own (Zeile 61); an exchange difference only changes the money of the item, but the cost of
    // an asset stays, so there it counts on its own.
    let entgelt = plan.konto_der_regel("6855").ok();
    // An expense booked gross before its invoice: the gross counted on the day of the payment; the
    // invoice of the same year splits it, a later one changes nothing (kb buchfuehrung/belegfunktion-
    // und-aufbewahrung.md, "Ausgabe bezahlt, Rechnung folgt", 5).
    let gefolgt: BTreeMap<Uuid, NaiveDate> = sqlx::query_as::<_, (Uuid, NaiveDate)>(
        "select i.id, g.datum from buchung i join buchung g on g.vorgang_id = i.vorgang_id and g.id <> i.id
         where g.erfassung ? 'invoice_follows' and g.betrieb_id = $1
           and not exists (select 1 from buchung s where s.storno_von = g.id)",
    )
    .bind(betrieb)
    .fetch_all(ctx.db())
    .await?
    .into_iter()
    .collect();
    // An own Anzahlung on goods or a service paid before its Anzahlungsrechnung (kb, "Geleistete Anzahlung, bevor
    // eine Anzahlungsrechnung vorliegt"; § 11 Abs. 2 Satz 1 EStG; ja-euer-033): an expense of the year of the
    // payment. With the invoice of the same year split as that invoice; else gross in the line of the later
    // expense, and the invoice changes nothing. On an asset nothing before the invoice.
    let vorab: Vec<(Uuid, NaiveDate, String, Betrag, Option<Uuid>)> = sqlx::query_as(
        "select g.id, g.datum, l.konto, l.betrag,
           (select i.id from buchung i where i.vorgang_id = g.vorgang_id and i.id <> g.id and i.erfassung ? 'prepayment_for'
              and i.erfassung->>'prepayment_for' is not null and i.storno_von is null
              and not exists (select 1 from buchung s where s.storno_von = i.id) order by i.nummer limit 1)
         from buchung g join buchungszeile l on l.buchung_id = g.id and l.seite = 'soll'
         where g.erfassung->>'prepayment_gross' in ('goods', 'service') and g.betrieb_id = $1 and g.storno_von is null
           and not exists (select 1 from buchung s where s.storno_von = g.id)",
    )
    .bind(betrieb)
    .fetch_all(ctx.db())
    .await?;
    for (id, tag, konto, betrag, rechnung) in vorab.into_iter().filter(|v| voll(&v.1)) {
        let verrechnet = rechnung.and_then(|i| {
            ausgleiche
                .iter()
                .find(|z| !z.storniert && z.posten == i && z.konto == konto)
                .map(|z| (i, z.buchung, z.datum))
        });
        if verrechnet.is_some_and(|v| v.2.year() == tag.year()) {
            continue;
        }
        // Only the set-off itself: another payment of that day counts.
        if let Some((i, buchung, _)) = verrechnet
            && let Some(e) = ereignisse.get_mut(&i)
        {
            e.retain(|e| e.0 != buchung);
        }
        let schluessel = format!("prepayment.{id}");
        match zeile_von(&schluessel, &None) {
            Some(n) => posten.push(einzeln(n, betrag, tag)),
            None if tag.year() == jahr => rueckfragen.push(Frage {
                schluessel: format!("zeile.{schluessel}"),
                frage: tx(
                    sp,
                    format!("On {tag} you paid {betrag} in advance without an invoice: to which line of the Anlage EÜR does the later expense belong?"),
                    format!(
                        "Am {} hast du {} im Voraus ohne Rechnung bezahlt: Zu welcher Zeile der Anlage EÜR gehört die spätere Ausgabe?",
                        decuma_commands::Sprache::De.tag(tag),
                        decuma_commands::Sprache::De.eur(betrag)
                    ),
                ),
                norm: "§ 11 Abs. 2 Satz 1 EStG".into(),
            }),
            None => {}
        }
    }
    let kurs: Vec<String> = ["6881", "4847"]
        .iter()
        .filter_map(|k| plan.konto_der_regel(k).ok())
        .collect();
    let mut gesehen = BTreeSet::new();
    for z in ausgleiche
        .iter()
        .filter(|z| !z.storniert && z.buchung != z.posten && voll(&z.datum) && !z.uebernommen)
    {
        let Some((tag, _, l)) = je.get(&z.buchung).filter(|_| gesehen.insert(z.buchung)) else {
            continue;
        };
        for x in l.iter().filter(|x| Some(&x.0) == entgelt.as_ref()) {
            let v = if x.1 == "soll" { x.2 } else { -x.2 };
            posten.push(einzeln(
                zeile_von(&x.0, &x.3).unwrap_or_else(|| rg.formular.zeile(61)),
                v,
                *tag,
            ));
        }
        if let Some(g) = gefolgt.get(&z.posten)
            && kontoart(&z.konto) == "aufwand"
        {
            if g.year() == tag.year() {
                for x in l.iter().filter(|x| x.0 == z.konto) {
                    let v = if x.1 == "soll" { x.2 } else { -x.2 };
                    match zeile_von(&x.0, &Some("VST_KEINE".into())) {
                        Some(n) => posten.push(einzeln(n, v, *tag)),
                        None => {
                            let name = plan.konten.get(&x.0).map(|k| k.bezeichnung.clone()).unwrap_or_default();
                            offen.insert(x.0.clone(), name);
                        }
                    }
                }
            } else {
                if let Some(e) = ereignisse.get_mut(&z.posten) {
                    e.retain(|e| e.0 != z.buchung);
                }
            }
        }
        // The declared tax of the month of receipt stays in its line (the exchange lines hold the rest).
        if l.iter().any(|x| kurs.contains(&x.0)) && z.art == "forderung" {
            let t = haben(l, |k, _| kontoart(k) == "steuer");
            posten.push(einzeln(rg.steuer, t, *tag));
        }
        for x in l.iter().filter(|x| kurs.contains(&x.0)) {
            let gewinn = if x.1 == "haben" { x.2 } else { -x.2 };
            let schuld = z.art == "verbindlichkeit";
            let zeile = je.get(&z.posten).and_then(|p| {
                let y = p.2.iter().find(|y| {
                    matches!(kontoart(&y.0).as_str(), "ertrag" | "aufwand") && y.4.as_deref() != Some("steuer")
                })?;
                zeile_von(&y.0, &y.3)
            });
            match zeile {
                Some(n) => posten.push(einzeln(n, if schuld { -gewinn } else { gewinn }, *tag)),
                None => match zeile_von(&x.0, &x.3) {
                    Some(n) => posten.push(einzeln(n, x.2, *tag)),
                    None => {
                        let name = plan.konten.get(&x.0).map(|k| k.bezeichnung.clone()).unwrap_or_default();
                        offen.insert(x.0.clone(), name);
                    }
                },
            }
        }
    }
    // A payment the bank sent back (Rücklastschrift, failed transfer).
    let returned: BTreeSet<Uuid> = sqlx::query_scalar::<_, Uuid>(
        "select z.buchung_id from zuordnung z join bankumsatz u on u.id = z.umsatz_id where u.return_reason is not null",
    )
    .fetch_all(ctx.db())
    .await?
    .into_iter()
    .collect();
    // The Storno of a payment: the payment counts nothing, so neither does its reversal.
    let storno_of: BTreeMap<Uuid, Uuid> =
        sqlx::query_as("select id, storno_von from buchung where storno_von is not null")
            .fetch_all(ctx.db())
            .await?
            .into_iter()
            .collect();
    let reversed: BTreeSet<Uuid> = sqlx::query_scalar::<_, Uuid>(
        "select b.id from buchung b join zahlung z on z.buchung_id = b.storno_von and z.posten_id <> z.buchung_id",
    )
    .fetch_all(ctx.db())
    .await?
    .into_iter()
    .collect();
    for (id, (datum, erfassung, l)) in &je {
        if zahlbuchungen.contains(id) || reversed.contains(id) {
            continue;
        }
        let op: Option<Betrag> = l
            .iter()
            .filter(|x| matches!(rolle(&x.0).as_deref(), Some("forderungen" | "verbindlichkeiten")))
            .map(|x| x.2)
            .reduce(|a, b| a + b);
        let geld = l
            .iter()
            .any(|x| matches!(rolle(&x.0).as_deref(), Some("bank" | "kasse" | "privateinlage")))
            || kfz.contains(id);
        // (day, share of each group of lines paid that day); no group: the whole Buchung.
        let mut keys: Vec<Option<String>> = vec![];
        let anteile: Vec<(NaiveDate, Vec<Betrag>)> = match op {
            Some(brutto) if !brutto.is_zero() => {
                let ev = ereignisse.remove(id).unwrap_or_default();
                let schuld = l
                    .iter()
                    .any(|x| rolle(&x.0).as_deref() == Some("verbindlichkeiten") && x.1 == "haben")
                    || l.iter()
                        .any(|x| rolle(&x.0).as_deref() == Some("forderungen") && x.1 == "haben");
                let (g, gross) = gruppen(l, brutto, schuld, personenkonto);
                keys = g;
                let mut ev = ev;
                // Money back of an invoice of several lines that no correction shares out (kb, "Rückzahlung des
                // Lieferanten", 3): the person says which line; not counted until then.
                let pool: Vec<usize> = (0..ev.len())
                    .filter(|i| schuld && !returned.contains(&ev[*i].0))
                    .collect();
                let several = l
                    .iter()
                    .filter(|x| x.1 == "soll" && x.4.as_deref() != Some("vorsteuer"))
                    .count()
                    > 1;
                let back: Vec<eu::Event> = pool.iter().map(|i| ev[*i].2.clone()).collect();
                for (n, open) in eu::return_open(&back).into_iter().filter(|_| several).rev() {
                    let (id, tag, e) = &mut ev[pool[n]];
                    let (id, tag) = (*id, *tag);
                    let schluessel = format!("{RETURN}{id}");
                    let line = match returns.get(&schluessel).and_then(Value::as_str) {
                        Some("payment") => Some(None),
                        Some("other") if tag.year() == jahr => {
                            unsupported = Some(not_computed(
                                "money came back for a part of the lines of an invoice that share a Steuerschlüssel",
                                "Es kam Geld für einen Teil der Zeilen einer Rechnung zurück, die denselben Steuerschlüssel haben.",
                            ));
                            None
                        }
                        Some(key) => keys
                            .iter()
                            .position(|k| k.as_deref().unwrap_or("none") == key)
                            .map(Some),
                        None => None,
                    };
                    if line.is_none() && unsupported.is_none() && tag.year() == jahr {
                        let list: Vec<&str> = keys.iter().map(|k| k.as_deref().unwrap_or("none")).collect();
                        let list = list.join(", ");
                        rueckfragen.push(Frage {
                            schluessel,
                            frage: tx(
                                sp,
                                format!("On {tag} {open} came back on a paid invoice and no correction says which lines it is of: did the payment itself come back, failed or paid twice (payment), the lines of one Steuerschlüssel ({list}), or only a part of them (other)? If a correction is still to be captured, capture it first."),
                                format!(
                                    "Am {} kamen {} zu einer bezahlten Rechnung zurück, und keine Rechnungskorrektur nennt die Zeilen: Kam die Zahlung selbst zurück, weil sie fehlschlug oder doppelt war (payment), betrifft es die Zeilen eines Steuerschlüssels ({list}), oder nur einen Teil davon (other)? Fehlt noch eine Rechnungskorrektur, erfasse sie zuerst.",
                                    decuma_commands::Sprache::De.tag(tag),
                                    decuma_commands::Sprache::De.eur(open)
                                ),
                            ),
                            norm: "§ 11 Abs. 1 Satz 1, Abs. 2 Satz 1 EStG, § 17 Abs. 1 UStG".into(),
                        });
                    }
                    let eu::Event::Paid(b) = e else { continue };
                    *b += open;
                    if let Some(line) = line {
                        ev.insert(pool[n] + 1, (id, tag, eu::Event::Back(open, line)));
                    }
                }
                let (tage, ev): (Vec<_>, Vec<_>) = ev.into_iter().map(|(_, t, e)| (t, e)).unzip();
                eu::settle(&gross, &ev)
                    .into_iter()
                    .zip(tage)
                    .map(|(p, t)| (t, p.iter().zip(&gross).map(|(p, g)| p / g).collect()))
                    .collect()
            }
            _ if geld => vec![(*datum, vec![Betrag::ONE])],
            _ => vec![],
        };
        // An own Anzahlung on goods or a service counts in the line of the later expense.
        let ausgabe = match erfassung.as_ref().map(|e| &e["prepayment_for"]).and_then(Value::as_str) {
            Some("goods" | "service") => {
                let rows = erfassung
                    .as_ref()
                    .and_then(|e| e["belegdaten"]["rows"].as_array().cloned());
                let kat: BTreeSet<String> = rows
                    .unwrap_or_default()
                    .iter()
                    .filter_map(|r| r["category"].as_str().map(str::to_string))
                    .collect();
                let (_, regeln) = regeln::kategorien(ctx, *datum).await?;
                Some(match kat.len() {
                    1 => regeln
                        .iter()
                        .find(|k| kat.contains(&k.schluessel))
                        .and_then(|k| plan.konto_der_regel(&k.konto).ok()),
                    _ => None,
                })
            }
            _ => None,
        };
        for (tag, anteil) in anteile.into_iter().filter(|(t, _)| voll(t)) {
            for (k, seite, b, st, r) in l {
                let anteil = match keys.iter().position(|x| x == st) {
                    Some(i) => anteil[i],
                    None if keys.is_empty() => anteil[0],
                    None => continue,
                };
                let soll = seite == "soll";
                let v = (*b * anteil).round_dp(2);
                let fa = rg.finanzamt.as_ref().filter(|f| f.0 == *k);
                let p = |zeile: u32, betrag: Betrag, w: Option<Wiederkehrend>| Posten {
                    zeile,
                    betrag,
                    steuer: Betrag::ZERO,
                    steuerzeile: None,
                    gezahlt: tag,
                    wiederkehrend: w,
                };
                if let Some((_, abfluss, zufluss)) = fa {
                    posten.push(if soll {
                        p(*abfluss, v, ust_wiederkehrend(tag))
                    } else {
                        p(*zufluss, v, ust_wiederkehrend(tag))
                    });
                    continue;
                }
                match r.as_deref() {
                    Some("steuer") => {
                        posten.push(p(rg.steuer, if soll { -v } else { v }, None));
                        continue;
                    }
                    Some("vorsteuer") => {
                        posten.push(p(rg.vorsteuer, if soll { v } else { -v }, None));
                        continue;
                    }
                    _ => {}
                }
                // An Anzahlung booked by hand, or its set-off in the Schlussrechnung.
                if Some(k) == erhaltene.as_ref() {
                    // Balances carried forward or taken over were received before; a Storno is of its Buchung.
                    let opening = erfassung
                        .as_ref()
                        .is_some_and(|e| !e["saldenvortrag"].is_null() || !e["umstieg"]["eroeffnung"].is_null());
                    if !opening {
                        let id = storno_of.get(id).unwrap_or(id);
                        advances.push((*id, tag, st.clone(), if soll { -v } else { v }));
                    }
                    continue;
                }
                // Not taxable revenue of a Kleinunternehmer stands in line 12 and, as a part of it, in 13.
                if st
                    .as_ref()
                    .is_some_and(|k| treatment(&plan, k) == eu::Advance::NotTaxable)
                    && kontoart(k) == "ertrag"
                    && regeln::status(ctx, tag).await?.kleinunternehmer
                {
                    posten.push(p(rg.formular.zeile(13), if soll { -v } else { v }, None));
                    continue;
                }
                let (k, art) = match &ausgabe {
                    Some(x) if r.as_deref() == Some("basis") => (x.as_ref().unwrap_or(k), "aufwand".to_string()),
                    _ => (k, kontoart(k)),
                };
                // The refund of a price that is an asset's cost lowers that cost, no expense.
                if (art != "ertrag" && art != "aufwand") || anlage_gemindert.contains(id) {
                    continue;
                }
                // Typical work clothing (the person's answer at capture) is an Arbeitsmittel; only a
                // capture whose rows are all clothing, so no other expense moves with it.
                let kleidung = (art == "aufwand"
                    && erfassung.as_ref().is_some_and(|e| {
                        e["typical_work_clothing"] == Value::Bool(true)
                            && e["belegdaten"]["rows"]
                                .as_array()
                                .is_some_and(|r| r.iter().all(|x| x["category"] == "kleidung"))
                    }))
                .then_some(rg.arbeitsmittel)
                .flatten();
                let zeile = kleidung.or_else(|| zeile_von(k, st));
                let Some(zeile) = zeile else {
                    let name = plan.konten.get(k).map(|x| x.bezeichnung.clone()).unwrap_or_default();
                    offen.insert(k.clone(), name);
                    continue;
                };
                // Ertrag counts on the Haben side, Aufwand on the Soll side.
                let betrag = if (art == "ertrag") != soll { v } else { -v };
                // Gifts, room costs and not deductible expenses are split by their rules.
                // Sonder lines are kept in the numbering of 2026 (euer_abzug works in it).
                let z26 = rg.formular.zeile_2026(zeile);
                if matches!(z26, 63 | 66 | 68) {
                    if eu::jahr(tag, None).0 == jahr {
                        sonder.push(crate::euer_abzug::Sonder {
                            zeile: z26,
                            betrag,
                            erfassung: erfassung.clone(),
                        });
                    }
                    continue;
                }
                posten.push(p(zeile, betrag, None));
            }
        }
    }
    // A Buchung and its Storno of one year are nothing to ask.
    let mut net: BTreeMap<(Uuid, i32, Option<String>), Betrag> = BTreeMap::new();
    for (id, tag, key, v) in &advances {
        *net.entry((*id, tag.year(), key.clone())).or_default() += *v;
    }
    for (id, tag, key, v) in advances {
        if net.get(&(id, tag.year(), key.clone())).is_some_and(Betrag::is_zero) {
            continue;
        }
        let schluessel = format!("{ADVANCE}{id}");
        // The answer comes first: the sale of an asset (line 19) is not told by the key.
        let line = match zeile_von(&schluessel, &None) {
            Some(n) => Some(n),
            None => {
                let small = regeln::status(ctx, tag).await?.kleinunternehmer;
                let t = key.map_or(eu::Advance::Open, |k| treatment(&plan, &k));
                eu::advance_line(t, small).map(|z| rg.formular.zeile(z))
            }
        };
        match line {
            Some(n) => posten.push(einzeln(n, v, tag)),
            None if tag.year() == jahr => rueckfragen.push(Frage {
                schluessel: format!("zeile.{schluessel}"),
                frage: tx(
                    sp,
                    format!("On {tag} an Anzahlung of {v} was received; how its supply is taxed is not recorded. If German tax arises, reverse it and book it with its Steuerschlüssel. Else which line: 16 (exempt, not taxable, the recipient owes the tax), 19 (sale of an asset), as a Kleinunternehmer 12, or 13 (not taxable; counts in 12 too)?"),
                    format!(
                        "Am {} ist eine Anzahlung von {} eingegangen; wie die Leistung zu versteuern ist, ist nicht erfasst. Entsteht deutsche Steuer, storniere sie und buche sie mit ihrem Steuerschlüssel. Sonst welche Zeile: 16 (steuerfrei, nicht steuerbar, der Kunde schuldet die Steuer), 19 (Verkauf von Anlagevermögen), als Kleinunternehmer 12, oder 13 (nicht steuerbar, zählt auch in 12)?",
                        decuma_commands::Sprache::De.tag(tag),
                        decuma_commands::Sprache::De.eur(v)
                    ),
                ),
                norm: "§ 11 Abs. 1 Satz 1 EStG".into(),
            }),
            None => {}
        }
    }
    let mut weitere = vec![];
    let mut gueter = vec![];
    for (aid, bez, beh, ak, lief, jahre, voll, ..) in anlagen {
        match (beh.as_str(), jahre) {
            ("gwg", _) if lief.year() == jahr => weitere.push((rg.anlage.1, ak)),
            ("anlage", Some(j)) => {
                let gruppe = angaben
                    .get(&format!("gruppe.{aid}"))
                    .and_then(|v| v.as_str().map(str::to_owned));
                if gruppe.is_none() {
                    rueckfragen.push(Frage {
                        schluessel: format!("gruppe.{aid}"),
                        frage: tx(
                            sp,
                            format!("Which group of the Anlage AVEÜR does {bez} belong to (kfz, bueroausstattung, andere, immateriell)?"),
                            format!("Zu welcher Gruppe der Anlage AVEÜR gehört {bez} (kfz, bueroausstattung, andere, immateriell)?"),
                        ),
                        norm: format!("Anleitung zur Anlage AVEÜR {jahr}"),
                    });
                }
                gueter.push(Anlagegut {
                    linear: Linear {
                        anschaffungskosten: ak,
                        lieferung: lief,
                        jahre: j as u32,
                        voll_im_ersten_jahr: voll,
                    },
                    beweglich: gruppe.as_deref() != Some("immateriell"),
                    reductions: gemindert.get(&aid).cloned().unwrap_or_default(),
                    gruppe,
                });
            }
            _ => {}
        }
    }
    let av = eu::aveuer(jahr, &gueter, decuma_buchhaltung::anlage::Rundung::Kaufmaennisch);
    weitere.push((rg.anlage.0, av.zeile_63));
    // Above the book value, or on a small asset deducted before: lowers the line of the small assets.
    let ueber = av.excess + gwg_gemindert;
    weitere.push((rg.anlage.1, -ueber));
    let zeile_gwg: Betrag = weitere.iter().filter(|w| w.0 == rg.anlage.1).map(|w| w.1).sum();
    if zeile_gwg < Betrag::ZERO || (!av.excess.is_zero() && !verschieden.is_empty()) {
        unsupported = Some(reduced_not_computed());
    }
    let abschreibung: Betrag = weitere.iter().map(|w| w.1).sum();
    let ea = match art.as_deref() {
        Some("freiberuflich") => rg.einkunftsart.1,
        _ => rg.einkunftsart.2,
    };
    let f = &rg.formular;
    let basis = eu::berechnen(jahr, f, &posten, &weitere);
    let abzug = crate::euer_abzug::rechnen(ctx, jahr, betrieb, &angaben, &sonder, &basis, &av, f).await?;
    weitere.extend(abzug.weitere);
    let mut e = eu::berechnen(jahr, f, &posten, &weitere);
    e.nicht_abziehbar = abzug.nicht_abziehbar;
    rueckfragen.extend(abzug.fragen);
    e.zeilen.insert(rg.einkunftsart.0, Betrag::from(ea));
    for (k, name) in offen {
        rueckfragen.push(Frage {
            schluessel: format!("zeile.{k}"),
            frage: tx(
                sp,
                format!("Which line of the Anlage EÜR does Konto {k} {name} belong to?"),
                format!("Zu welcher Zeile der Anlage EÜR gehört das Konto {k} {name}?"),
            ),
            norm: format!("Anleitung zur Anlage EÜR {jahr}"),
        });
    }
    // ponytail: the EÜR books no erhöhte Absetzungen or Sonderabschreibungen yet, so none is added.
    let grenze = match regeln::version(ctx, "grenze", "buchfuehrungspflicht", bis).await {
        Ok(v) => {
            let g = eu::Grenzen141::aus(&v.inhalt)
                .ok_or_else(|| Error::new(Code::Internal, "rule data grenze buchfuehrungspflicht"))?;
            let umsatz = decuma_buchhaltung::kleinunternehmer::gesamtumsatz_des_betriebs(ctx, jahr, betrieb).await?;
            let gewinn = e.zeilen.get(&rg.formular.gewinn).copied().unwrap_or_default();
            eu::buchfuehrungsgrenze(freiberuflich, umsatz, gewinn, Betrag::ZERO, g)
        }
        Err(_) => vec![],
    };
    Ok(Ergebnis {
        e,
        aveuer: av,
        rueckfragen,
        grenze,
        abzug: abzug.bericht,
        abzug_warnungen: abzug.warnungen,
        abschreibung,
        formular: rg.formular,
        unsupported,
    })
}

fn reduced_not_computed() -> Error {
    not_computed(
        "the price of an asset was reduced after the year of its delivery in a way this product does not compute (a Sammelposten, money back in another year than the correction, or more than the small assets of the year)",
        "Der Preis eines Anlageguts wurde nach dem Jahr seiner Lieferung so gemindert, dass dieses Produkt den Fall nicht rechnet (Sammelposten, Rückzahlung in einem anderen Jahr als die Korrektur, oder mehr als die geringwertigen Wirtschaftsgüter des Jahres).",
    )
}

/// The refusal of the Freigabe for a case the report does not compute.
fn not_computed(en: &str, de: &str) -> Error {
    Error::new(Code::NeedsHuman, en)
        .de(de)
        .next("Determine it with a tax adviser, transmit the Einnahmenüberschussrechnung in the official portal and record it as filed elsewhere (euer.record_external).")
        .next_de("Kläre es steuerlich, übermittle die Einnahmenüberschussrechnung im amtlichen Portal und erfasse sie hier als extern abgegeben.")
}

pub async fn als_meldung(ctx: &mut Ctx, jahr: i32, betrieb: Option<Uuid>) -> Result<Berechnung, Error> {
    let sp = ctx.sprache;
    let x = rechnen(ctx, jahr, betrieb).await?;
    let f = &x.formular;
    let mut b = Berechnung::leer(Error::new(Code::Conflict, "").de("")); // placeholder, cleared below
    b.wartet = None;
    b.zeilen =
        x.e.zeilen
            .iter()
            .map(|(z, v)| Zeile {
                schluessel: format!("zeile_{z}"),
                nr: Some(*z),
                formularzeile: None,
                formular: vec![],
                bezeichnung: zeilenname(f.zeile_2026(*z)).into(),
                herkunft: if [f.summe_einnahmen, f.summe_ausgaben, f.gewinn].contains(z) {
                    "rechenschritt"
                } else {
                    "berechnet"
                }
                .into(),
                wert: Some(if *z == 8 { *v } else { zwei(*v) }),
            })
            .collect();
    // The column "nicht abziehbar" of Zeilen 63 to 68 (Anleitung zur Anlage EÜR 2026: filled even
    // when the whole amount is deductible or not deductible).
    for (z, v) in &x.e.nicht_abziehbar {
        let pos = b
            .zeilen
            .iter()
            .position(|r| r.nr.is_some_and(|n| n > *z))
            .unwrap_or(b.zeilen.len());
        b.zeilen.insert(
            pos,
            Zeile {
                schluessel: format!("zeile_{z}_nicht_abziehbar"),
                nr: Some(*z),
                formularzeile: None,
                formular: vec![],
                bezeichnung: format!("{}, nicht abziehbar", zeilenname(f.zeile_2026(*z))),
                herkunft: "berechnet".into(),
                wert: Some(zwei(*v)),
            },
        );
    }
    b.rueckfragen = x.rueckfragen;
    b.nicht_unterstuetzt = x.unsupported;
    b.warnungen.extend(x.abzug_warnungen.iter().cloned());
    for (d, betrag, j) in &x.e.zehn_tage {
        b.warnungen.push((
            "zehn_tage_regel",
            format!(
                "The payment of {} on {d} counts in {j} (ten-day rule, H 11 EStH).",
                sp.eur(*betrag)
            ),
            format!(
                "Die Zahlung über {} vom {} zählt im Jahr {j} (Zehn-Tage-Regel, H 11 EStH).",
                decuma_commands::Sprache::De.eur(*betrag),
                decuma_commands::Sprache::De.tag(*d)
            ),
        ));
    }
    if let Some((en, de)) = eu::buchfuehrungsgrenze_text(jahr, &x.grenze) {
        b.warnungen.push(("buchfuehrungsgrenze_ueberschritten", en, de));
    }
    b.bericht = json!({
        "aveuer": x.aveuer,
        "umsatzsteuer_effekt": x.e.umsatzsteuer_effekt,
        "zehn_tage": x.e.zehn_tage,
        "einnahmen": x.e.zeilen.get(&f.summe_einnahmen),
        "ausgaben": x.e.zeilen.get(&f.summe_ausgaben),
        "gewinn": x.e.zeilen.get(&f.gewinn),
        "limited_expenses": x.abzug,
    });
    b.zusatz = json!({ "aveuer": x.aveuer });
    Ok(b)
}

/// A Kleinunternehmer's revenue feeds Zeile 12 with the amount received, without asking (Anleitung
/// zur Anlage EÜR 2026, Zeile 12; kb jahresabschluss/euer-und-anlage-aveuer.md); found by the scenario runs.
#[test]
fn kleinunternehmer_revenue_feeds_zeile_12() {
    let (.., inhalt) = decuma_regelwerk::inhalte(&decuma_regelwerk::eingebaut())
        .into_iter()
        .find(|v| v.1 == "euer")
        .unwrap();
    let r = regeln_aus(inhalt.as_array().unwrap(), "skr04").unwrap();
    assert_eq!(r.konten.get(&("4184".to_string(), None)), Some(&12));
}
