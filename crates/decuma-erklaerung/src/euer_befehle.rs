//! The Einnahmenüberschussrechnung of a year as a Meldung over the payments of the Journal (kb
//! jahresabschluss/euer-und-anlage-aveuer.md, "Die EÜR als Bericht über ein doppeltes Journal"):
//! a Buchung paid at once counts on its day; a Buchung that opened an Offener Posten counts with
//! each payment of Books 2 (`zahlung`) on its day, net amount and tax in proportion; a payment
//! Buchung itself counts nothing (its money counts through the Posten it settles); what settles a
//! Posten without a payment (a correction of its open rest, Skonto, a business waiver) counts
//! nothing, an Aufrechnung counts; Buchungen without money (Abschreibung, Umbuchung) count nothing; the Abschreibung comes from the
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
);

/// Not by the way `verrechnung`: an Aufrechnung and the Verrechnung of Anzahlungen carry it too.
async fn ausgleiche(ctx: &mut Ctx) -> Result<Vec<Ausgleich>, Error> {
    let rows: Vec<AusgleichRow> = sqlx::query_as(
        "select z.buchung_id, z.posten_id, z.betrag, z.datum, z.weg, z.konto, z.art,
           coalesce(b.erfassung ? 'objection_of', false)
             or (z.weg = 'verrechnung' and coalesce(b.erfassung->>'refund', b.erfassung->>'erstattung', '') = 'true'),
           case when z.weg = 'erlass' then (b.erfassung->>'business_reason')::boolean end,
           exists(select 1 from buchung s where s.storno_von = b.id)
         from zahlung z join buchung b on b.id = z.buchung_id",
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

/// The Angabe that answers whether a waiver had a business reason: `business` or `private`.
pub const WAIVER: &str = "waiver.";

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
    // What was paid on each Posten: (Posten, day, amount); a Buchung that reduces it without money.
    let skonto: Vec<String> = SKONTO.iter().filter_map(|k| plan.konto_der_regel(k).ok()).collect();
    let mut zahlungen: Vec<(Uuid, NaiveDate, Betrag)> = vec![];
    let mut minderungen: Vec<(Uuid, Uuid)> = vec![];
    for z in ausgleiche.iter().filter(|z| !z.storniert && je.contains_key(&z.posten)) {
        let l = je.get(&z.buchung).map(|b| &b.2);
        let schuld = z.art == "verbindlichkeit";
        let abzug = |l: &Buchungszeilen| {
            let h = haben(l, |k, r| {
                r == Some("basis") && (skonto.iter().any(|s| s == k) || (schuld && k.starts_with('0')))
            });
            if schuld { h } else { -h }
        };
        let how = if z.minderung {
            eu::Settlement::Reduction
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
        if how != eu::Settlement::Paid {
            minderungen.push((z.posten, z.buchung));
        }
        let gezahlt = eu::paid(z.betrag, how);
        if !gezahlt.is_zero() {
            zahlungen.push((z.posten, z.datum, gezahlt));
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
    for (_, _, beh, ak, lief, _, _, kauf, konto) in &mut anlagen {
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
            if datum.year() <= lief.year() {
                *ak -= x;
            } else if datum.year() == jahr || (beh.as_str() == "anlage" && datum.year() < jahr) {
                unsupported = Some(not_computed(
                    "the price of an asset was reduced after the year of its delivery; how it changes the Abschreibung is not computed by this product",
                    "Der Preis eines Anlageguts wurde nach dem Jahr seiner Lieferung gemindert; wie sich die Abschreibung dadurch ändert, rechnet dieses Produkt nicht.",
                ));
            }
        }
    }
    let mut posten = vec![];
    let mut offen: BTreeMap<String, String> = BTreeMap::new();
    let mut sonder = vec![];
    for (id, (datum, erfassung, l)) in &je {
        if zahlbuchungen.contains(id) {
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
        // (day, share of the Buchung paid that day).
        let anteile: Vec<(NaiveDate, Betrag)> = match op {
            Some(brutto) if !brutto.is_zero() => zahlungen
                .iter()
                .filter(|z| z.0 == *id)
                .map(|z| (z.1, z.2 / brutto))
                .collect(),
            _ if geld => vec![(*datum, Betrag::ONE)],
            _ => vec![],
        };
        for (tag, anteil) in anteile.into_iter().filter(|(t, _)| bis_zahlung.is_none_or(|b| *t <= b)) {
            for (k, seite, b, st, r) in l {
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
                let art = kontoart(k);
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
                let zeile = kleidung
                    .or_else(|| rg.konten.get(&(k.clone(), st.clone())).copied())
                    .or(rg.konten.get(&(k.clone(), None)).copied())
                    .or_else(|| {
                        angaben
                            .get(&format!("zeile.{k}"))
                            .and_then(|v| v.as_str()?.parse().ok())
                    });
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
                    gruppe,
                });
            }
            _ => {}
        }
    }
    let av = eu::aveuer(jahr, &gueter, decuma_buchhaltung::anlage::Rundung::Kaufmaennisch);
    weitere.push((rg.anlage.0, av.zeile_63));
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
