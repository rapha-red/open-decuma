//! Betriebsausgaben with limits in the Einnahmenüberschussrechnung of a Betrieb (issues #211,
//! #212, #213): home office (Zeilen 66, 67), the car (Zeilen 20, 72 to 74), gifts (Zeile 63) and the
//! not deductible expenses of Zeile 68. The computation is the pure engine
//! `decuma_einkommensteuer::betriebsausgaben`; this module reads the person's Angaben of the EÜR
//! (`home_office.*`, `car.*`; for a Betrieb other than the main one suffixed `.<betrieb id>`) and
//! the Buchungen on the Konten of Zeilen 63, 66 and 68, and turns every missing statement into a
//! Rückfrage. Nothing is decided for the person: room, Mittelpunkt, business use, assignment and
//! method are always her Angaben.

use std::collections::BTreeMap;

use chrono::Datelike;
use decuma_commands::{Code, Ctx, Error, Sprache};
use decuma_core::{Betrag, Uuid};
use decuma_einkommensteuer::betriebsausgaben as ba;
use decuma_einkommensteuer::{Offen, Parameter};
use decuma_meldung::tx;
use serde_json::{Value, json};

use crate::euer as eu;
use crate::jahr_meldung::Frage;

/// A payment of the year on a Konto of Zeile 63, 66 or 68, with the capture data of its Buchung.
pub struct Sonder {
    pub zeile: u32,
    pub betrag: Betrag,
    pub erfassung: Option<Value>,
}

#[derive(Default)]
pub struct Abzug {
    pub weitere: Vec<(u32, Betrag)>,
    pub nicht_abziehbar: BTreeMap<u32, Betrag>,
    pub fragen: Vec<Frage>,
    pub bericht: serde_json::Map<String, Value>,
    pub warnungen: Vec<(&'static str, String, String)>,
}

/// The Angaben keys of the EÜR this module reads, with the kind of value (for filing.set_input).
pub const ANGABEN: &[(&str, &str)] = &[
    ("home_office.room", "none|arbeitsecke|arbeitszimmer|betriebsraum"),
    ("home_office.center", "yes|no|<date from which>"),
    ("home_office.choice", "actual_costs|jahrespauschale"),
    ("home_office.days", "days"),
    ("home_office.costs_center_period", "amount"),
    ("home_office.share", "amount"),
    ("home_office.shared_days", "days"),
    ("home_office.shared_days_assigned", "days"),
    ("car.business_use_percent", "amount"),
    ("car.assignment", "gewillkuert|privatvermoegen"),
    ("car.method", "one_percent|fahrtenbuch"),
    ("car.drive", "combustion|electric|hybrid"),
    ("car.acquired", "date"),
    ("car.disposed", "date"),
    ("car.list_price", "amount"),
    ("car.special_equipment", "amount"),
    ("car.list_price_used", "amount"),
    ("car.co2_g_per_km", "amount"),
    ("car.electric_range_km", "amount"),
    ("car.months", "days"),
    ("car.distance_km", "days"),
    ("car.commute_days", "days"),
    ("car.total_costs", "amount"),
    ("car.logbook_total_km", "days"),
    ("car.logbook_private_km", "days"),
    ("car.logbook_commute_km", "days"),
    ("car.business_km", "days"),
    ("car.acquired_with_vorsteuer", "true|false"),
];

/// Refuses a value that does not fit its key (filing.set_input). Ok(false): not a key of this module.
pub fn pruefen(zeile: &str, wert: &Value) -> Result<bool, Error> {
    let basis = match zeile.rsplit_once('.') {
        Some((b, s)) if s.parse::<Uuid>().is_ok() => b,
        _ => zeile,
    };
    let Some((_, art)) = ANGABEN.iter().find(|(k, _)| *k == basis) else {
        return Ok(false);
    };
    let text = wert.as_str().map(str::trim).unwrap_or_default();
    let ok = match *art {
        "amount" => text.parse::<Betrag>().is_ok_and(|b| b >= Betrag::ZERO) || wert.as_f64().is_some_and(|x| x >= 0.0),
        "days" => wert.as_i64().is_some_and(|x| x >= 0) || text.parse::<i64>().is_ok_and(|x| x >= 0),
        "date" => text.parse::<chrono::NaiveDate>().is_ok(),
        "true|false" => wert.is_boolean(),
        "yes|no|<date from which>" => matches!(text, "yes" | "no") || text.parse::<chrono::NaiveDate>().is_ok(),
        werte => werte.split('|').any(|w| w == text),
    };
    if ok {
        Ok(true)
    } else {
        Err(Error::new(Code::Validation, format!("{basis} takes {art}"))
            .de(format!(
                "Für diese Angabe ist nur zulässig: {}.",
                art.replace('|', ", ")
            ))
            .next(format!("Send {basis} as {art}."))
            .next_de(format!("Den Wert als {} angeben", art.replace('|', ", "))))
    }
}

fn param(e: Vec<Value>, jahr: i32) -> Parameter {
    Parameter::aus_inhalt(jahr, &Value::Array(e))
}

fn zahl(v: Option<&Value>) -> Option<Betrag> {
    let v = v?;
    v.as_str()
        .and_then(|s| s.trim().parse().ok())
        .or_else(|| v.as_f64().and_then(|x| Betrag::try_from(x).ok()))
}

fn ganz(v: Option<&Value>) -> Option<i64> {
    let v = v?;
    v.as_i64().or_else(|| v.as_str()?.trim().parse().ok())
}

fn text(v: Option<&Value>) -> Option<&str> {
    v?.as_str().map(str::trim)
}

/// The Rückfrage of an open point of the engine, keyed by the Angabe that answers it.
fn frage(sp: Sprache, o: &Offen, schluessel: String, norm: &str) -> Frage {
    Frage {
        schluessel,
        frage: tx(sp, o.text_en, o.text),
        norm: norm.into(),
    }
}

fn fehlt(e: decuma_einkommensteuer::Fehlt) -> Error {
    Error::new(Code::Internal, e.to_string())
}

/// The lines of Zeilen 63, 66, 67, 68, 20 and 72 to 74 of one Betrieb and year. The module works in
/// the numbering of the Anlage EÜR 2026 (`Sonder::zeile` too); the result is in the lines of `f`.
#[allow(clippy::too_many_arguments)]
pub async fn rechnen(
    ctx: &mut Ctx,
    jahr: i32,
    betrieb: Uuid,
    angaben: &BTreeMap<String, Value>,
    sonder: &[Sonder],
    basis: &eu::Ergebnis,
    aveuer: &eu::Aveuer,
    f: &eu::Formular,
) -> Result<Abzug, Error> {
    let mut out = rechnen_2026(ctx, jahr, betrieb, angaben, sonder, basis, aveuer, f).await?;
    out.weitere.iter_mut().for_each(|(z, _)| *z = f.zeile(*z));
    out.nicht_abziehbar = out.nicht_abziehbar.into_iter().map(|(z, b)| (f.zeile(z), b)).collect();
    Ok(out)
}

#[allow(clippy::too_many_arguments)]
async fn rechnen_2026(
    ctx: &mut Ctx,
    jahr: i32,
    betrieb: Uuid,
    angaben: &BTreeMap<String, Value>,
    sonder: &[Sonder],
    basis: &eu::Ergebnis,
    aveuer: &eu::Aveuer,
    f: &eu::Formular,
) -> Result<Abzug, Error> {
    let sp = ctx.sprache;
    let mut out = Abzug::default();
    let (haupt, person): (bool, Option<Uuid>) = sqlx::query_as("select haupt, person_id from betrieb where id = $1")
        .bind(betrieb)
        .fetch_one(ctx.db())
        .await?;
    // The Angabe of this Betrieb: suffixed by its id, the main Betrieb also without.
    let a = |k: &str| -> Option<&Value> {
        angaben
            .get(&format!("{k}.{betrieb}"))
            .or_else(|| if haupt { angaben.get(k) } else { None })
    };
    let schl = |k: &str| if haupt { k.to_string() } else { format!("{k}.{betrieb}") };
    let summe = |z: u32| sonder.iter().filter(|s| s.zeile == z).map(|s| s.betrag).sum::<Betrag>();
    let mit = |p: &str| ANGABEN.iter().any(|(k, _)| k.starts_with(p) && a(k).is_some());

    // Zeile 68: not deductible in full (Gewerbesteuer, Geldbußen, Jagd und Jachten).
    let n68 = summe(68);
    if !n68.is_zero() {
        out.nicht_abziehbar.insert(68, n68);
    }

    // The home-office days of the Person (home_office.set_days) when this is her only Betrieb.
    let tage_eingabe: Option<Value> = match person {
        Some(pid) => {
            sqlx::query_scalar(
                "select werte from home_office_days where person_id = $1 and jahr = $2
                and (select count(*) from betrieb where person_id = $1) = 1 order by nr desc limit 1",
            )
            .bind(pid)
            .bind(jahr)
            .fetch_optional(ctx.db())
            .await?
        }
        None => None,
    };
    let home = !summe(66).is_zero() || mit("home_office.") || tage_eingabe.is_some();
    let auto =
        mit("car.") || (69..=71).any(|z| basis.zeilen.contains_key(&f.zeile(z))) || aveuer.gruppen.contains_key("kfz");
    let gifts = sonder.iter().any(|s| s.zeile == 63);
    if !(home || auto || gifts) {
        return Ok(out);
    }
    let bis = chrono::NaiveDate::from_ymd_opt(jahr, 12, 31)
        .ok_or_else(|| Error::new(Code::Validation, "no such year").de("Dieses Jahr gibt es nicht."))?;
    let mut inhalt = vec![];
    for k in ["veranlagung", "betriebsausgaben"] {
        let v = decuma_buchhaltung::regeln::version(ctx, "einkommensteuer", k, bis)
            .await
            .map_err(|_| decuma_abschluss::regeln::ohne_regeln(jahr, "euer"))?;
        inhalt.extend(v.inhalt);
    }
    let p = param(inhalt, jahr);

    if gifts {
        let g: Vec<ba::Gift> = sonder
            .iter()
            .filter(|s| s.zeile == 63)
            .map(|s| {
                let e = s.erfassung.as_ref().map(|e| &e["gift"]);
                ba::Gift {
                    recipient: e.and_then(|g| g["recipient"].as_str()).unwrap_or_default().into(),
                    amount: s.betrag,
                    separately_booked: true,
                    scatter_items: e.and_then(|g| g["scatter_items"].as_bool()) == Some(true),
                }
            })
            .collect();
        let r = ba::gifts(&p, &g).map_err(fehlt)?;
        out.weitere.push((63, r.deductible));
        out.nicht_abziehbar.insert(63, r.not_deductible);
        if g.iter().any(|x| x.recipient.is_empty() && !x.scatter_items) {
            out.warnungen.push((
                "gift_recipient_missing",
                "A gift without its recipient is not deductible; record the recipient with the Buchung or mark low-value give-aways booked together.".into(),
                "Ein Geschenk ohne Empfänger ist nicht abziehbar; erfasse den Empfänger zur Buchung oder kennzeichne geringwertige Streuartikel als Sammelbuchung.".into(),
            ));
        }
        out.bericht.insert("gifts".into(), json!(r));
    }

    if home {
        let rate = p.d("arbeitnehmer", "tagespauschale").map_err(fehlt)?;
        let cap = p.d("arbeitnehmer", "tagespauschale_hoechstens").map_err(fehlt)?;
        let room = match text(a("home_office.room")) {
            Some("arbeitsecke") => Some(ba::Room::Arbeitsecke),
            Some("arbeitszimmer") => Some(ba::Room::Arbeitszimmer),
            Some("betriebsraum") => Some(ba::Room::Betriebsraum),
            Some("none") => Some(ba::Room::None),
            _ => None,
        };
        let norm = "§ 4 Abs. 5 Satz 1 Nr. 6b und 6c EStG; Anleitung zur Anlage EÜR 2026, Zeilen 66 und 67";
        let days = ganz(a("home_office.days")).unwrap_or(0);
        match room {
            None => {
                out.fragen.push(Frage {
                    schluessel: schl("home_office.room"),
                    frage: tx(
                        sp,
                        "Where do you work at home: a separate room used for the business (arbeitszimmer), a corner of a room also used privately (arbeitsecke), a room that is no office such as a store (betriebsraum), or no place of its own (none)?",
                        "Wo arbeitest du zu Hause: in einem abgetrennten, betrieblich genutzten Raum (arbeitszimmer), in einer Ecke eines auch privat genutzten Raums (arbeitsecke), in einem Raum, der kein Büro ist, etwa einem Lager (betriebsraum), oder ohne eigenen Platz (none)?",
                    ),
                    norm: norm.into(),
                });
                // Until the answer no room cost reduces the profit.
                if !summe(66).is_zero() {
                    out.nicht_abziehbar.insert(66, summe(66));
                }
            }
            Some(room) => {
                let center = match text(a("home_office.center")) {
                    Some("yes") => ba::Center::Yes,
                    Some("no") => ba::Center::No,
                    Some(d) => d.parse().map(ba::Center::From).unwrap_or_default(),
                    None => ba::Center::Unknown,
                };
                let choice = match text(a("home_office.choice")) {
                    Some("actual_costs") => Some(ba::HomeOfficeChoice::ActualCosts),
                    Some("jahrespauschale") => Some(ba::HomeOfficeChoice::Jahrespauschale),
                    _ => None,
                };
                // The cap applies once per person over all activities, in no fixed order (kb
                // arbeitszimmer-und-tagespauschale.md, "mehrere Tätigkeiten"; BMF Rn. 29, 36): above
                // it the person states the amount for this Betrieb.
                let mut angestellt = 0i64;
                if let Some(pid) = person {
                    let w: Vec<Value> = sqlx::query_scalar(
                        "select werte from est_angabe where jahr = $1 and art = 'arbeit' and bezug = $2",
                    )
                    .bind(jahr)
                    .bind(pid)
                    .fetch_all(ctx.db())
                    .await?;
                    angestellt = w.iter().filter_map(|x| x["tage_zu_hause"].as_i64()).sum();
                }
                let andere: Vec<(Uuid, bool)> = match person {
                    Some(pid) => {
                        sqlx::query_as("select id, haupt from betrieb where person_id = $1 and id <> $2")
                            .bind(pid)
                            .bind(betrieb)
                            .fetch_all(ctx.db())
                            .await?
                    }
                    None => vec![],
                };
                let von = |b: Uuid, h: bool, k: &str| {
                    angaben
                        .get(&format!("{k}.{b}"))
                        .or_else(|| if h { angaben.get(k) } else { None })
                };
                let andere_betraege: Betrag = andere
                    .iter()
                    .map(|(b, h)| {
                        zahl(von(*b, *h, "home_office.share"))
                            .unwrap_or_else(|| Betrag::from(ganz(von(*b, *h, "home_office.days")).unwrap_or(0)) * rate)
                    })
                    .sum();
                // The one input of the Person for both sides (home_office.set_days, est-az-014): its
                // business days and the Anlage N side; while it asks, no Tagespauschale here either.
                let eingabe = match &tage_eingabe {
                    Some(w) => {
                        let x: ba::DaysSplit =
                            serde_json::from_value(w.clone()).map_err(|e| Error::new(Code::Internal, e.to_string()))?;
                        Some(ba::days_split(&p, &x).map_err(fehlt)?)
                    }
                    None => None,
                };
                let days = eingabe.as_ref().map_or(days, |r| r.days_euer);
                let arbeit = (Betrag::from(angestellt) * rate).min(cap);
                let eigen = Betrag::from(days) * rate;
                let mut elsewhere = arbeit + andere_betraege;
                let mut ohne_67 = false;
                if let Some(r) = &eingabe {
                    elsewhere = r.anlage_n.unwrap_or_default();
                    ohne_67 = r.euer.is_none();
                    for o in &r.questions {
                        out.fragen.push(frage(
                            sp,
                            o,
                            "home_office_days".into(),
                            "§ 4 Abs. 5 Satz 1 Nr. 6c Satz 1, § 9 Abs. 5 Satz 1 EStG; BMF vom 15.08.2023 Rn. 29",
                        ));
                    }
                } else if elsewhere > Betrag::ZERO && eigen + elsewhere > cap {
                    match zahl(a("home_office.share")) {
                        Some(s) if s + elsewhere <= cap => elsewhere = cap - s,
                        _ => {
                            ohne_67 = true;
                            out.fragen.push(Frage {
                                schluessel: schl("home_office.share"),
                                frage: tx(
                                    sp,
                                    format!(
                                        "The Tagespauschale of at most {} applies once for all your activities; the other ones claim {}. State the amount of the Tagespauschale for this Betrieb.",
                                        sp.eur(cap),
                                        sp.eur(elsewhere)
                                    ),
                                    format!(
                                        "Die Tagespauschale von höchstens {} gilt einmal für alle deine Tätigkeiten; die anderen beanspruchen {}. Gib den Betrag der Tagespauschale für diesen Betrieb an.",
                                        Sprache::De.eur(cap),
                                        Sprache::De.eur(elsewhere)
                                    ),
                                ),
                                norm: "§ 4 Abs. 5 Satz 1 Nr. 6c Satz 1 EStG; BMF vom 15.08.2023 Rn. 29, 36".into(),
                            });
                        }
                    }
                }
                let ganzjaehrig = room == ba::Room::Arbeitszimmer && center == ba::Center::Yes;
                // Days shared with another activity at home (employment or another Betrieb): asked,
                // also below the cap; until then the line counts only the days of this Betrieb alone
                // once the number is known, and none before (est-az-013).
                let andere_zu_hause = angestellt > 0 || andere_betraege > Betrag::ZERO;
                let geteilt = ganz(a("home_office.shared_days"));
                if eingabe.is_none() && andere_zu_hause && days > 0 && geteilt.is_none() && !ganzjaehrig {
                    ohne_67 = true;
                    out.fragen.push(Frage {
                        schluessel: schl("home_office.shared_days"),
                        frage: tx(
                            sp,
                            "You also worked at home for another activity (employment or another Betrieb). On how many of the home-office days of this Betrieb did you also work at home for the other activity (0 if none)?",
                            "Du hast zu Hause auch für eine andere Tätigkeit gearbeitet (Anstellung oder anderer Betrieb). An wie vielen der Homeoffice-Tage dieses Betriebs hast du zu Hause auch für die andere Tätigkeit gearbeitet (0, wenn an keinem)?",
                        ),
                        norm: "§ 4 Abs. 5 Satz 1 Nr. 6c EStG; BMF vom 15.08.2023 Rn. 29, 36".into(),
                    });
                }
                // Working at home without the Mittelpunkt the whole year: the Tagespauschale needs the
                // days; never assumed as none (D-262).
                if a("home_office.days").is_none()
                    && eingabe.is_none()
                    && !ganzjaehrig
                    && room != ba::Room::Betriebsraum
                    && !(room == ba::Room::Arbeitszimmer && center == ba::Center::Unknown)
                {
                    out.fragen.push(Frage {
                        schluessel: schl("home_office.days"),
                        frage: tx(
                            sp,
                            "On how many days did you work at home for this business (Tagespauschale)?",
                            "An wie vielen Tagen hast du für diesen Betrieb zu Hause gearbeitet (Tagespauschale)?",
                        ),
                        norm: "§ 4 Abs. 5 Satz 1 Nr. 6c EStG".into(),
                    });
                }
                let h = ba::HomeOffice {
                    year: jahr,
                    room,
                    center,
                    choice,
                    booked_costs: summe(66),
                    costs_center_period: zahl(a("home_office.costs_center_period")),
                    // With the Mittelpunkt the whole year no day is without it.
                    days: if ganzjaehrig { 0 } else { days },
                    days_in_center_months: if ganzjaehrig { days } else { 0 },
                    claimed_elsewhere: elsewhere,
                    days_shared: if ganzjaehrig || eingabe.is_some() {
                        0
                    } else {
                        geteilt.unwrap_or(0)
                    },
                    days_shared_assigned: ganz(a("home_office.shared_days_assigned")),
                    ..Default::default()
                };
                match ba::home_office(&p, &h) {
                    Ok(r) => {
                        for o in &r.questions {
                            let k = match o.code {
                                "home_office_center" => "home_office.center",
                                "home_office_choice" => "home_office.choice",
                                "home_office_costs_part_year" => "home_office.costs_center_period",
                                "home_office_shared_days" => "home_office.shared_days_assigned",
                                _ => "home_office.room",
                            };
                            out.fragen.push(frage(sp, o, schl(k), norm));
                        }
                        if let Some(x) = r.room_deductible {
                            out.weitere.push((66, x));
                        }
                        match r.room_not_deductible {
                            Some(x) => {
                                out.nicht_abziehbar.insert(66, x);
                            }
                            // Booked room costs never reduce the profit while asked.
                            None if r.room_deductible.is_none() && !h.booked_costs.is_zero() => {
                                out.nicht_abziehbar.insert(66, h.booked_costs);
                            }
                            None => {}
                        }
                        if let Some(t) = r.tagespauschale.filter(|_| !ohne_67) {
                            out.weitere.push((67, t));
                        }
                        if r.tagespauschale_not_deductible > Betrag::ZERO && !ohne_67 {
                            out.warnungen.push((
                                "tagespauschale_cap",
                                format!(
                                    "{} home-office days give {}; deductible are {}, so {} ({} days) are not deductible (cap {} per person and year).",
                                    r.days_counted,
                                    sp.eur(r.tagespauschale_computed),
                                    sp.eur(r.tagespauschale.unwrap_or_default()),
                                    sp.eur(r.tagespauschale_not_deductible),
                                    r.days_not_deductible,
                                    sp.eur(cap)
                                ),
                                format!(
                                    "{} Homeoffice-Tage ergeben {}; abziehbar sind {}, also sind {} ({} Tage) nicht abziehbar (höchstens {} je Person und Jahr).",
                                    r.days_counted,
                                    Sprache::De.eur(r.tagespauschale_computed),
                                    Sprache::De.eur(r.tagespauschale.unwrap_or_default()),
                                    Sprache::De.eur(r.tagespauschale_not_deductible),
                                    r.days_not_deductible,
                                    Sprache::De.eur(cap)
                                ),
                            ));
                        }
                        out.bericht.insert("home_office".into(), json!(r));
                    }
                    Err(ba::Refused::Combination(_, en, de)) => {
                        if !h.booked_costs.is_zero() {
                            out.nicht_abziehbar.insert(66, h.booked_costs);
                        }
                        out.warnungen.push(("home_office_combination", en.into(), de.into()));
                        let mut h2 = h.clone();
                        h2.days_in_center_months = 0;
                        if let Ok(r) = ba::home_office(&p, &h2) {
                            if let Some(x) = r.room_deductible {
                                out.weitere.push((66, x));
                            }
                            if let Some(x) = r.room_not_deductible {
                                out.nicht_abziehbar.insert(66, x);
                            }
                        }
                    }
                    Err(ba::Refused::Rule(f)) => return Err(fehlt(f)),
                }
            }
        }
    }

    if auto {
        let norm =
            "§ 6 Abs. 1 Nr. 4, § 4 Abs. 5 Satz 1 Nr. 6 EStG; Anleitung zur Anlage EÜR 2026, Zeilen 20 und 69 bis 74";
        let zeile = |z: u32| basis.zeilen.get(&f.zeile(z)).copied().unwrap_or_default();
        // Total costs: Zeilen 69 to 71 and the AfA of the group Kfz (interest: state the total).
        let gesamt = zahl(a("car.total_costs")).unwrap_or_else(|| {
            zeile(69) + zeile(70) + zeile(71) + aveuer.gruppen.get("kfz").map_or(Betrag::ZERO, |g| g.afa)
        });
        let km = |k: &str| ganz(a(k));
        let c = ba::Car {
            year: jahr,
            business_use_percent: zahl(a("car.business_use_percent")),
            assignment: match text(a("car.assignment")) {
                Some("gewillkuert") => Some(ba::Assignment::Gewillkuert),
                Some("privatvermoegen") => Some(ba::Assignment::Privatvermoegen),
                _ => None,
            },
            assigned_earlier: false,
            method: match text(a("car.method")) {
                Some("one_percent") => Some(ba::CarMethod::OnePercent),
                Some("fahrtenbuch") => Some(ba::CarMethod::Fahrtenbuch),
                _ => None,
            },
            drive: match text(a("car.drive")) {
                Some("electric") => ba::Drive::Electric,
                Some("hybrid") => ba::Drive::Hybrid,
                _ => ba::Drive::Combustion,
            },
            acquired: text(a("car.acquired")).and_then(|d| d.parse().ok()),
            disposed: text(a("car.disposed")).and_then(|d| d.parse().ok()),
            list_price: zahl(a("car.list_price")).unwrap_or_default(),
            special_equipment: zahl(a("car.special_equipment")).unwrap_or_default(),
            list_price_used: zahl(a("car.list_price_used")),
            co2_g_per_km: zahl(a("car.co2_g_per_km")),
            electric_range_km: zahl(a("car.electric_range_km")),
            months: km("car.months").map(|m| m.clamp(0, 12) as u32),
            distance_km: km("car.distance_km").unwrap_or(0),
            commute_days: km("car.commute_days").unwrap_or(0),
            total_costs: gesamt,
            logbook_km: km("car.logbook_total_km").map(|t| {
                (
                    t,
                    km("car.logbook_private_km").unwrap_or(0),
                    km("car.logbook_commute_km").unwrap_or(0),
                )
            }),
            business_km: km("car.business_km").unwrap_or(0),
        };
        // Facts that decide the amount are asked once the method is known, never assumed (D-262):
        // the drive (fraction of the list price), the months (acquisition date) and the total costs
        // (Kostendeckelung), when nothing booked gives them.
        let mut fehlend: Vec<(&str, &str, &str)> = vec![];
        if c.method == Some(ba::CarMethod::OnePercent) {
            if a("car.drive").is_none() {
                fehlend.push((
                    "car.drive",
                    "Gib die Antriebsart des Fahrzeugs an.",
                    "State the drive of the car.",
                ));
            }
            if a("car.acquired").is_none() && a("car.months").is_none() {
                fehlend.push((
                    "car.acquired",
                    "Gib an, seit wann das Fahrzeug zum Betrieb gehört (Anschaffungsdatum).",
                    "State since when the car belongs to the business (acquisition date).",
                ));
            }
        }
        if c.method.is_some() && gesamt.is_zero() && a("car.total_costs").is_none() {
            fehlend.push((
                "car.total_costs",
                "Gib die gesamten Kosten des Fahrzeugs im Jahr an, einschließlich AfA und Zinsen.",
                "State the car's total costs of the year, including AfA and interest.",
            ));
        }
        fehlend.sort_by_key(|f| f.0);
        match ba::car(&p, &c) {
            Ok(r) if r.questions.is_empty() && !fehlend.is_empty() => {
                for (k, de, en) in fehlend {
                    out.fragen.push(Frage {
                        schluessel: schl(k),
                        frage: tx(sp, en, de),
                        norm: norm.into(),
                    });
                }
            }
            Ok(r) => {
                for o in &r.questions {
                    let k = match o.code {
                        "car_business_use" => "car.business_use_percent",
                        "car_assignment" => "car.assignment",
                        "car_method" => "car.method",
                        "car_logbook_km" => "car.logbook_total_km",
                        "car_months" => "car.months",
                        "car_list_price" => "car.list_price",
                        "car_acquired" => "car.acquired",
                        _ => "car.list_price_used",
                    };
                    out.fragen.push(frage(sp, o, schl(k), norm));
                }
                // The monthly Buchungen of the private use (car.post_private_use) already stand in
                // Zeile 20 from the books: only the rest of the year's value is added (#230); months
                // not booked are named, more booked than the value asks (est-kfz-019).
                let gebucht = zeile(20);
                let rest = r.private_use.map(|x| (x - gebucht).max(Betrag::ZERO));
                let bericht = if r.questions.is_empty() {
                    let b = buchung_bericht(
                        sp,
                        &p,
                        &c,
                        &r,
                        a("car.acquired_with_vorsteuer").and_then(Value::as_bool),
                    )?;
                    out.bericht.insert("car_booking".into(), b.clone());
                    Some(b)
                } else {
                    None
                };
                if let (Some(wert), Some(b)) = (r.private_use, bericht.as_ref().filter(|b| b.get("booking").is_some()))
                {
                    let monat = |v: &Value| v.as_str().and_then(|m| m.get(5..7)?.parse::<u32>().ok());
                    let im_bv: Vec<u32> = b["months"].as_array().into_iter().flatten().filter_map(monat).collect();
                    let gebuchte: Vec<Option<String>> = sqlx::query_scalar(
                        "select distinct b.erfassung->$2->>'month' from buchung b where b.betrieb_id = $1 and b.erfassung ? $2
                            and b.erfassung->$2->>'month' like $3 and b.storno_von is null
                            and not exists(select 1 from buchung s where s.storno_von = b.id)",
                    )
                    .bind(betrieb)
                    .bind(crate::car_private_use::MARKER)
                    .bind(format!("{jahr}-%"))
                    .fetch_all(ctx.db())
                    .await?;
                    let gebuchte: Vec<u32> = gebuchte.iter().filter_map(|m| monat(&json!(m))).collect();
                    let buchung: ba::PrivateUseBooking = serde_json::from_value(b["booking"].clone())
                        .map_err(|e| Error::new(Code::Internal, e.to_string()))?;
                    let y = ba::private_use_year(wert, gebucht, &im_bv, &gebuchte, &buchung);
                    // Months are named only once something is booked: a year without monthly
                    // Buchungen takes the whole value in Zeile 20.
                    if !gebuchte.is_empty() && !y.missing.is_empty() {
                        let m = ba::months_de(&y.missing);
                        out.warnungen.push((
                            "car_private_use_months_missing",
                            format!("The private use is not booked for {m}; Zeile 20 adds it ({}). Book those months (proposed: the same monthly Buchung); the Umsatzsteuer of {} is still missing from the Voranmeldungen.", sp.eur(y.added), sp.eur(y.missing_vat)),
                            format!("Die private Nutzung ist für {m} nicht gebucht; Zeile 20 ergänzt sie ({}). Buche diese Monate (Vorschlag: dieselbe Monatsbuchung); die Umsatzsteuer von {} fehlt noch in den Voranmeldungen.", Sprache::De.eur(y.added), Sprache::De.eur(y.missing_vat)),
                        ));
                    }
                    if let Some(o) = &y.question {
                        let storno = if y.extra.is_empty() {
                            String::new()
                        } else {
                            format!(
                                " {} {} (Umsatzsteuer {}).",
                                sp.pick("Proposed: cancel", "Vorschlag: Storno"),
                                ba::months_de(&y.extra),
                                sp.eur(y.extra_vat)
                            )
                        };
                        out.fragen.push(Frage {
                            schluessel: schl("car.private_use_booked"),
                            frage: format!(
                                "{} ({} / {}){storno}",
                                tx(sp, o.text_en, o.text),
                                sp.eur(gebucht),
                                sp.eur(wert)
                            ),
                            norm: norm.into(),
                        });
                    }
                    out.bericht.insert("car_private_use_year".into(), json!(y));
                }
                for (z, x) in [
                    (20, rest),
                    (72, r.private_car_trips),
                    (73, r.commute_costs),
                    (74, r.entfernungspauschale),
                ] {
                    if let Some(x) = x.filter(|x| !x.is_zero()) {
                        out.weitere.push((z, x));
                    }
                }
                out.bericht.insert("car".into(), json!(r));
            }
            Err(ba::Refused::Combination(_, en, de)) => out.fragen.push(Frage {
                schluessel: schl("car.method"),
                frage: tx(sp, en, de),
                norm: norm.into(),
            }),
            Err(ba::Refused::Rule(f)) => return Err(fehlt(f)),
        }
    }
    Ok(out)
}

/// What car.post_private_use books per month (est-kfz-017): the months of the 1 percent rule in the
/// year and the Buchung of one month, or the question that keeps it from booking.
fn buchung_bericht(
    sp: Sprache,
    p: &Parameter,
    c: &ba::Car,
    r: &ba::CarResult,
    vorsteuer: Option<bool>,
) -> Result<Value, Error> {
    let Some(v) = vorsteuer else {
        return Ok(json!({ "key": "car.acquired_with_vorsteuer", "question": tx(
            sp,
            "Did you deduct the Vorsteuer when the car was acquired?",
            "Hast du beim Kauf des Fahrzeugs die Vorsteuer abgezogen?",
        ) }));
    };
    match ba::private_use_booking(p, c, r, v).map_err(fehlt)? {
        Err(o) => Ok(json!({ "key": "car.method", "question": tx(sp, o.text_en, o.text) })),
        Ok(b) => {
            // The last full months of the year in the Betriebsvermögen.
            let ende = c.disposed.filter(|d| d.year() == c.year).map_or(12, |d| d.month());
            let erster = (ende + 1).saturating_sub(r.months).max(1);
            let months: Vec<String> = (erster..=ende).map(|m| format!("{:04}-{m:02}", c.year)).collect();
            Ok(json!({ "months": months, "booking": b }))
        }
    }
}
