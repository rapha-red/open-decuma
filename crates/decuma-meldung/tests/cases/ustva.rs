//! Runner of the domain `ustva`: a case books Belege as the capture does (the same pure steps:
//! allowed keys, derived lines, tax per invoice, Ist at payment, Storno), turns the lines into
//! what the engine reads and computes the Meldung of one period with the Formulardefinition.

use std::collections::{BTreeMap, BTreeSet};

use chrono::NaiveDate;
use decuma_buchhaltung::journal::{self, Basis, Rolle, Seite, Teil, Zeile as JZeile};
use decuma_buchhaltung::regeln::{Status, Tage};
use decuma_buchhaltung::{erfassung, kleinunternehmer, ku_advance, zahlung};
use decuma_commands::{Error, Sprache};
use decuma_core::{Betrag, Uuid};
use decuma_mandant::fristen::{self, Zeitraum};
use decuma_mandant::mandant::Voranmeldungszeitraum;
use decuma_meldung::formular::{self, Eingabe, Ergebnis, Zeile};
use serde::Deserialize;

use crate::regeln::Regeln;
use crate::{Fall, Gedeckt};

#[derive(Clone, Debug, Default, Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct Gegeben {
    /// `2026-03` or `2026-Q1`.
    pub zeitraum: String,
    /// soll (default) or ist.
    #[serde(default)]
    pub besteuerungsart: Option<String>,
    /// Istversteuerung from this day on, Soll before.
    #[serde(default)]
    pub ist_ab: Option<NaiveDate>,
    #[serde(default)]
    pub kleinunternehmer: bool,
    /// The Kleinunternehmer status ends on this day.
    #[serde(default)]
    pub regelbesteuerung_ab: Option<NaiveDate>,
    /// Why it ends: grenze, verzicht (Kennzahl 70) or vorjahr (no date in Kennzahl 70).
    #[serde(default)]
    pub wechsel: Option<String>,
    /// The Meldung is a Berichtigung (version 2 or later).
    #[serde(default)]
    pub berichtigt: bool,
    #[serde(default)]
    pub sondervorauszahlung: Option<Betrag>,
    #[serde(default)]
    pub buchung: Vec<Buchung>,
}

/// One line of a Beleg as captured. Lines with the same `beleg` are one invoice.
#[derive(Clone, Debug, Default, Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct Buchung {
    pub schluessel: String,
    #[serde(default)]
    pub netto: Option<Betrag>,
    #[serde(default)]
    pub brutto: Option<Betrag>,
    /// The tax as typed from the invoice.
    #[serde(default)]
    pub steuer: Option<Betrag>,
    /// Shorthand: Leistung, Rechnung and Eingang on this day unless given.
    #[serde(default)]
    pub tag: Option<NaiveDate>,
    #[serde(default)]
    pub leistung: Option<NaiveDate>,
    #[serde(default)]
    pub rechnung: Option<NaiveDate>,
    /// The day the invoice came into possession, as stated.
    #[serde(default)]
    pub erhalten: Option<NaiveDate>,
    /// The day the Beleg came into the product.
    #[serde(default)]
    pub eingang: Option<NaiveDate>,
    #[serde(default)]
    pub beleg: Option<String>,
    /// Overrides what the status allows (a Vorgang used for tax-free turnover, for example).
    #[serde(default)]
    pub vorsteuer_abziehbar: Option<bool>,
    /// sofort: paid on the Rechnung date (bank or cash); default noch offen.
    #[serde(default)]
    pub bezahlt: Option<String>,
    /// Later payments of a Forderung (gross; the last without amount takes the rest).
    #[serde(default)]
    pub zahlung: Vec<Zahlung>,
    /// Reversed by a Storno on this day.
    #[serde(default)]
    pub storniert: Option<NaiveDate>,
    /// A reduction of the base of an earlier line (§ 17 UStG; Books 4: Skonto, Forderungsausfall):
    /// the line on the opposite side with its key, dated on the change.
    #[serde(default)]
    pub minderung: bool,
    /// The reduction is a write-off for uncollectability (Kennzahl 50 or 37).
    #[serde(default)]
    pub uneinbringlich: bool,
    /// The supply is a section: its last day is `leistung`.
    #[serde(default)]
    pub section: bool,
    /// Refunds of its payment without an invoice (refund::lines).
    #[serde(default)]
    pub refund: Vec<Zahlung>,
}

#[derive(Clone, Debug, Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct Zahlung {
    pub datum: NaiveDate,
    #[serde(default)]
    pub betrag: Option<Betrag>,
    /// A payment captured wrongly and reversed on this day (journal::storno keeps its days).
    #[serde(default)]
    pub storniert: Option<NaiveDate>,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Erwartet {
    /// The values of the Meldungsstand, exactly: every field with a value plus the required ones.
    #[serde(default)]
    werte: BTreeMap<String, String>,
    /// Exact (unrounded) sums of chosen fields.
    #[serde(default)]
    exakt: BTreeMap<String, Betrag>,
    /// Failed checks as `code:kennzahl`.
    #[serde(default)]
    pruefungen: Vec<String>,
}

pub struct Stammdaten<'a>(pub &'a Gegeben);

impl Stammdaten<'_> {
    pub fn ist(&self, d: NaiveDate) -> bool {
        match self.0.ist_ab {
            Some(ab) => d >= ab,
            None => self.0.besteuerungsart.as_deref() == Some("ist"),
        }
    }
    pub fn kleinunternehmer(&self, d: NaiveDate) -> bool {
        self.0.kleinunternehmer && self.0.regelbesteuerung_ab.is_none_or(|ab| d < ab)
    }
    pub fn status(&self, d: NaiveDate) -> Status {
        Status {
            kleinunternehmer: self.kleinunternehmer(d),
            ist: self.ist(d),
        }
    }
}

pub fn zeitraum(kennung: &str) -> Result<Zeitraum, String> {
    let jahr: i32 = kennung.get(..4).and_then(|j| j.parse().ok()).ok_or("zeitraum")?;
    let vaz = if kennung.contains('Q') {
        Voranmeldungszeitraum::Quartal
    } else {
        Voranmeldungszeitraum::Monat
    };
    fristen::zeitraeume(jahr, |_| Some(vaz))
        .into_iter()
        .find(|z| z.kennung() == kennung)
        .ok_or_else(|| format!("no period {kennung}"))
}

/// What decides a payment on `paid` for a line of `md` as an advance received as a Kleinunternehmer
/// (ku_advance::of_line); none: it is none.
pub fn ku_facts(
    g: &Gegeben,
    md: NaiveDate,
    header: Option<NaiveDate>,
    payments: &[Zahlung],
    paid: NaiveDate,
    brutto: Betrag,
) -> Option<ku_advance::Facts> {
    let change = g.regelbesteuerung_ab.filter(|ab| g.kleinunternehmer && paid < *ab)?;
    let rest = payments.iter().map(|z| z.datum).filter(|d| *d >= change).min();
    let mut sum = Betrag::ZERO;
    let mut before = Betrag::ZERO;
    for z in payments {
        let x = z.betrag.unwrap_or(brutto - sum);
        sum += x;
        if z.datum < change {
            before += x;
        }
    }
    let supply = ku_advance::supplied(md, header, change, rest);
    (paid < supply).then(|| ku_advance::Facts {
        paid,
        supply,
        change,
        by_limit: g.wechsel.as_deref() == Some("grenze"),
        ist: Stammdaten(g).ist(md),
        rest,
        full: before >= brutto,
    })
}

/// The Journal lines of the given Buchungen (each with its Buchung date), as the capture, the
/// payment and the Storno post them.
pub fn buchen(r: &Regeln, g: &Gegeben) -> Result<Vec<(NaiveDate, Vec<JZeile>)>, Error> {
    let plan = r.plan();
    let st = Stammdaten(g);
    let mut belege: Vec<(Option<&str>, Vec<&Buchung>)> = vec![];
    for b in &g.buchung {
        match belege.iter_mut().find(|(k, _)| k.is_some() && *k == b.beleg.as_deref()) {
            Some((_, v)) => v.push(b),
            None => belege.push((b.beleg.as_deref(), vec![b])),
        }
    }
    let mut out = vec![];
    for (_, zeilen_des_belegs) in belege {
        let erste = zeilen_des_belegs[0];
        let tage = |b: &Buchung| Tage {
            leistung: b.leistung.or(b.tag),
            rechnung: b.rechnung.or(b.tag),
            erhalten: b.erhalten,
            eingang: b.eingang.or(b.tag),
        };
        let belegdatum = tage(erste)
            .rechnung
            .or(tage(erste).leistung)
            .expect("a day of the Beleg");
        let wechsel = g.regelbesteuerung_ab.filter(|_| g.wechsel.as_deref() == Some("grenze"));
        let erhalten = wechsel.and_then(|w| erste.zahlung.iter().map(|z| z.datum).filter(|d| *d >= w).min());
        let status = st.status(belegdatum);
        let (status_einnahme, meldetag_einnahme) =
            kleinunternehmer::status_nach_grenze(status, belegdatum, wechsel, erhalten);
        let mut teile = vec![];
        let mut einnahme = false;
        for b in &zeilen_des_belegs {
            let regel = plan.regel(&b.schluessel)?;
            einnahme |= regel.richtung == "ausgang";
            let status = if regel.richtung == "ausgang" {
                status_einnahme
            } else {
                status
            };
            let abziehbar = journal::zulassen(regel, status, &plan.schluessel)?;
            let empfaenger = regel.steuer_schuldet.as_deref() == Some("empfaenger") && regel.richtung == "eingang";
            // A negative line is the reversal of a positive one deciding on its own day: the
            // reduction of a § 14c amount, a lowered base (journal::storno of derived lines).
            let negativ = b.netto.is_some_and(|n| n < Betrag::ZERO);
            let (betrag, ist_brutto) = match (b.netto, b.brutto) {
                (Some(n), _) => (n.abs(), false),
                (None, Some(x)) => (x, !empfaenger),
                _ => {
                    return Err(Error::new(decuma_commands::Code::Validation, "give netto or brutto")
                        .de("Gib netto oder brutto an."));
                }
            };
            let a = journal::ableiten(
                &plan,
                &Basis {
                    // The Konto marks a write-off for uncollectability for `lesen`.
                    konto: match (b.uneinbringlich, regel.richtung == "ausgang") {
                        (true, _) => "uneinbringlich",
                        (false, true) => "ertrag",
                        (false, false) => "aufwand",
                    }
                    .into(),
                    seite: if (regel.richtung == "ausgang") != b.minderung {
                        Seite::Haben
                    } else {
                        Seite::Soll
                    },
                    betrag,
                    ist_brutto,
                    steuer: b.steuer.map(|x| x.abs()),
                    schluessel: b.schluessel.clone(),
                    vorsteuer_abziehbar: b.vorsteuer_abziehbar.unwrap_or(abziehbar),
                    kostenstelle_id: None,
                },
                &Tage {
                    leistung: meldetag_einnahme
                        .filter(|_| regel.richtung == "ausgang")
                        .or(tage(b).leistung),
                    ..tage(b)
                },
            )?;
            let a = if negativ {
                journal::Abgeleitet {
                    zeilen: journal::storno(a.zeilen),
                    netto: -a.netto,
                    steuer: -a.steuer,
                }
            } else {
                a
            };
            teile.push(Teil {
                schluessel: b.schluessel.clone(),
                ist_brutto,
                getippt: b.steuer.is_some(),
                betrag,
                a,
            });
        }
        journal::je_rechnung(&plan, &mut teile)?;
        let mut zeilen: Vec<JZeile> = teile.into_iter().flat_map(|t| t.a.zeilen).collect();
        if einnahme && status.ist && erste.bezahlt.as_deref() == Some("sofort") {
            erfassung::bei_zahlung(&plan, &mut zeilen, belegdatum);
        }
        let s = journal::saldo(&zeilen);
        zeilen.push(JZeile {
            konto: if s > Betrag::ZERO {
                "verbindlichkeit"
            } else {
                "forderung"
            }
            .into(),
            seite: if s > Betrag::ZERO { Seite::Haben } else { Seite::Soll },
            betrag: s.abs(),
            steuerschluessel: None,
            steuerschluessel_ab: None,
            rolle: None,
            meldedatum: None,
            bei_zahlung: false,
            leistung_meldedatum: None,
            kostenstelle_id: None,
        });
        let brutto = s.abs();
        let mut refunded = Betrag::ZERO;
        for z in &erste.refund {
            let x = z.betrag.unwrap_or(brutto - refunded);
            let original: Vec<JZeile> = zeilen[..zeilen.len() - 1].to_vec();
            out.push((
                z.datum,
                decuma_buchhaltung::refund::lines(&original, brutto, refunded, x, z.datum),
            ));
            refunded += x;
        }
        // Payments of the Forderung under Ist: the due shares of each line.
        let mut vorher = Betrag::ZERO;
        for z in &erste.zahlung {
            let betrag = z.betrag.unwrap_or(brutto - vorher);
            for l in zeilen.iter().filter(|l| l.rolle == Some(Rolle::Basis)) {
                if let Some(regel) = l.steuerschluessel.as_deref().and_then(|k| r.regel(k)) {
                    zahlung::vor_leistung_pruefen(regel, l.meldedatum, z.datum, betrag)?;
                    let ist_r = l.meldedatum.is_some_and(|d| st.ist(d));
                    zahlung::zahlung_pruefen(regel, ist_r, st.ist(z.datum), vorher, betrag, brutto)?;
                }
            }
            let rechnung: Vec<(JZeile, zahlung::Zaehlt)> = zeilen
                .iter()
                .filter(|l| matches!(l.rolle, Some(Rolle::Basis | Rolle::Steuer | Rolle::Vorsteuer)) && !l.bei_zahlung)
                .filter(|l| l.steuerschluessel.is_some())
                .map(|l| {
                    let zaehlt = match (l.steuerschluessel.as_deref().and_then(|k| r.regel(k)), l.meldedatum) {
                        (Some(x), Some(d)) => zahlung::zaehlt(
                            x,
                            Some(d),
                            tage(erste).leistung,
                            erste.section,
                            // Possession as stated, else the invoice date (zahlung::rechnungsbesitz).
                            tage(erste).erhalten.or(tage(erste).rechnung),
                            z.datum,
                            st.ist(d),
                            st.kleinunternehmer(z.datum),
                            ku_facts(g, d, tage(erste).leistung, &erste.zahlung, z.datum, brutto)
                                .and_then(|f| f.verdict())
                                .as_ref(),
                            betrag,
                        ),
                        _ => zahlung::Zaehlt::Nein,
                    };
                    (l.clone(), zaehlt)
                })
                .collect();
            let anteile = zahlung::ist_anteile_aus(&rechnung, vorher, betrag, brutto, z.datum, &Default::default())?;
            if let Some(tag) = z.storniert {
                out.push((tag, journal::storno(anteile.clone())));
                out.push((z.datum, anteile));
                continue;
            }
            out.push((z.datum, anteile));
            vorher += betrag;
        }
        if let Some(tag) = erste.storniert {
            out.push((tag, journal::storno(zeilen.clone())));
        }
        out.push((belegdatum, zeilen));
    }
    Ok(out)
}

/// The lines as the engine reads them (only lines with a key).
pub fn lesen(r: &Regeln, g: &Gegeben, z: &Zeitraum, buchungen: &[(NaiveDate, Vec<JZeile>)]) -> Vec<Zeile> {
    let st = Stammdaten(g);
    let mut out = vec![];
    for (n, (datum, zeilen)) in buchungen.iter().enumerate() {
        let uneinbringlich = zeilen.iter().any(|l| l.konto == "uneinbringlich");
        for (pos, l) in zeilen.iter().enumerate() {
            let Some(key) = &l.steuerschluessel else { continue };
            let mut zeile = Zeile {
                buchung_id: Uuid::from_u128(n as u128 + 1),
                nummer: n as i64 + 1,
                datum: *datum,
                text: key.clone(),
                pos: pos as i32 + 1,
                konto: l.konto.clone(),
                seite: if l.seite == Seite::Soll { "soll" } else { "haben" }.into(),
                betrag: l.betrag,
                steuerschluessel: Some(key.clone()),
                rolle: l
                    .rolle
                    .map(|x| serde_json::to_value(x).unwrap().as_str().unwrap().to_string()),
                meldedatum: l.meldedatum,
                betrieb_id: Uuid::nil(),
                beleg_ids: vec![],
                bei_zahlung: l.bei_zahlung,
                satz: None,
                ist_bei_zahlung: false,
                ist: false,
                uneinbringlich,
            };
            decuma_meldung::einordnen(&mut zeile, r.regel(key), l.leistung_meldedatum, z, None, |d| st.ist(d));
            out.push(zeile);
        }
    }
    out
}

pub fn rechnen(r: &Regeln, g: &Gegeben, z: &Zeitraum, zeilen: &[Zeile]) -> Ergebnis {
    let datum_wechsel = formular::kz70(
        &r.def,
        z.von,
        z.bis,
        g.regelbesteuerung_ab
            .filter(|_| matches!(g.wechsel.as_deref(), Some("grenze" | "verzicht"))),
    );
    // The crossing turnover: a Buchung with a payment on the day of the change by the limit.
    let kreuzend = datum_wechsel
        .filter(|_| g.wechsel.as_deref() == Some("grenze"))
        .and_then(|w| {
            g.buchung
                .iter()
                .filter(|b| b.zahlung.iter().any(|z| z.datum == w))
                .find_map(|b| b.leistung.or(b.tag).filter(|l| *l != w))
                .map(|l| (l, w))
        });
    let mut e = formular::berechnen(
        &r.def,
        &Eingabe {
            von: z.von,
            bis: z.bis,
            zeilen,
            datum_wechsel,
            berichtigt: g.berichtigt,
            sondervorauszahlung: g.sondervorauszahlung,
            sprache: Sprache::De,
            eingaben: Default::default(),
        },
    );
    if let Some((l, w)) = kreuzend {
        e.pruefungen.push(formular::kz70_datum_offen(Sprache::De, l, w));
    }
    // An overpayment of a Forderung with a line whose excess is not computed (no own tax, with a
    // Kennzahl): the Abgleich raises the Rückfrage `ueberzahlung`, which blocks the period while
    // it is open.
    for b in g.buchung.iter().filter(|b| !b.zahlung.is_empty()) {
        let Some(regel) = r.regel(&b.schluessel).filter(|x| zahlung::ueberzahlung_sperrt(x)) else {
            continue;
        };
        // ponytail: one line per Beleg; a Beleg of several lines is not summed here.
        let brutto = b.brutto.or(b.netto.map(|n| {
            n + b
                .steuer
                .unwrap_or_else(|| decuma_buchhaltung::regeln::steuer_aus_netto(n, regel.satz.unwrap_or_default()))
        }));
        let Some(brutto) = brutto else { continue };
        let mut summe = Betrag::ZERO;
        for zz in &b.zahlung {
            let vorher = summe;
            summe += zz.betrag.unwrap_or(brutto - vorher);
            if summe > brutto && zz.datum >= z.von && zz.datum <= z.bis {
                e.pruefungen.push(formular::ueberzahlung_offen(
                    Sprache::De,
                    zz.datum,
                    summe - brutto.max(vorher),
                ));
            }
        }
    }
    e
}

pub fn fall(f: &Fall, r: &Regeln) -> Result<Gedeckt, String> {
    let g: Gegeben = crate::gegeben(f)?;
    let e: Erwartet = crate::erwartet(f)?;
    let z = zeitraum(&g.zeitraum)?;
    let buchungen = match buchen(r, &g) {
        Ok(b) => b,
        Err(err) => return crate::ablehnung_pruefen(f, &err).map(|_| Gedeckt::new()),
    };
    if f.erwartet_ablehnung.is_some() {
        return Err("expected a refusal, the Buchungen were accepted".into());
    }
    let zeilen = lesen(r, &g, &z, &buchungen);
    let st = Stammdaten(&g);
    let ku = st.kleinunternehmer(z.von) && st.kleinunternehmer(z.bis);
    let status = f.erwartet_status.as_deref().unwrap_or("berechnet");
    let mut gedeckt = gebucht(&buchungen);
    if !decuma_meldung::meldet(ku, &z, &zeilen, &r.schluessel) {
        return if status == "keine_meldung" {
            Ok(gedeckt)
        } else {
            Err("no Meldung is due for this Kleinunternehmer period".into())
        };
    }
    if status == "keine_meldung" {
        return Err("a Meldung is due, expected none".into());
    }
    let ergebnis = rechnen(r, &g, &z, &zeilen);
    let werte = formular::werte(&r.def, &ergebnis, None);
    let mut diff = vec![];
    let alle: BTreeSet<&String> = werte.keys().chain(e.werte.keys()).collect();
    for k in alle {
        let (ist, soll) = (werte.get(k), e.werte.get(k));
        if ist != soll {
            diff.push(format!(
                "{k}: got {}, expected {}",
                ist.map_or("-", String::as_str),
                soll.map_or("-", String::as_str)
            ));
        }
    }
    for (k, soll) in &e.exakt {
        match ergebnis.wert(k) {
            Some(w) if w.exakt == *soll => {}
            w => diff.push(format!("{k} exakt: got {:?}, expected {soll}", w.map(|w| w.exakt))),
        }
    }
    let offen: Vec<String> = ergebnis
        .pruefungen
        .iter()
        .filter(|p| !p.ok)
        .map(|p| format!("{}:{}", p.code, p.kennzahl.as_deref().unwrap_or("")))
        .collect();
    if offen != e.pruefungen {
        diff.push(format!("failed checks: got {offen:?}, expected {:?}", e.pruefungen));
    }
    if (status == "nicht_berechenbar") == offen.is_empty() {
        diff.push(format!("status {status}, failed checks {offen:?}"));
    }
    // A blocked Meldung is never transmitted; every other one must pass the record check.
    if offen.is_empty()
        && let Err(x) = crate::struktur::meldungsstand_pruefen(&r.def, &f.id, &g.zeitraum, &werte)
    {
        diff.push(x);
    }
    if !diff.is_empty() {
        return Err(diff.join("\n"));
    }
    gedeckt.extend(gemeldet(r, &ergebnis, &werte));
    Ok(gedeckt)
}

/// Coverage of the keys and treatments the Buchungen touched.
pub fn gebucht(buchungen: &[(NaiveDate, Vec<JZeile>)]) -> Gedeckt {
    let mut gedeckt = Gedeckt::new();
    for (_, b) in buchungen {
        for l in b {
            let Some(k) = &l.steuerschluessel else { continue };
            gedeckt.insert(format!("steuerschluessel.{k}"));
            if l.bei_zahlung {
                gedeckt.insert(format!("steuerschluessel.{k}@ist"));
            }
            if l.rolle == Some(Rolle::NichtAbziehbar) {
                gedeckt.insert(format!("steuerschluessel.{k}@ohne_vorsteuerabzug"));
            }
        }
    }
    gedeckt
}

/// Coverage of the fields and checks a Meldung reported.
pub fn gemeldet(r: &Regeln, ergebnis: &Ergebnis, werte: &BTreeMap<String, String>) -> Gedeckt {
    let mut gedeckt = Gedeckt::new();
    for (k, v) in werte {
        if v != "0" && v != "0.00" || k == "83" {
            gedeckt.insert(format!("feld.{k}"));
        }
    }
    let kz_feld = |kz: &str| {
        r.def
            .felder
            .iter()
            .find(|f| f.kennzahl.as_deref() == Some(kz))
            .map(|f| f.schluessel.clone())
    };
    for p in ergebnis.pruefungen.iter().filter(|p| !p.ok) {
        if let Some(k) = p.kennzahl.as_deref().and_then(kz_feld) {
            gedeckt.insert(format!("feld.{k}"));
        }
        for d in r.def.pruefungen.iter().filter(|d| d.code == p.code) {
            gedeckt.insert(format!("pruefung.{}", d.schluessel));
        }
    }
    if werte.get("83").is_some_and(|v| v == "0.00") {
        gedeckt.insert("pruefung.83.pflicht".into());
    }
    gedeckt
}
