//! The Körperschaftsteuer- and Gewerbesteuererklärung of a year from the stored Jahresabschluss,
//! the Journal and the Angaben of the Mandant (Meldungsarten `koerperschaftsteuererklaerung` and
//! `gewerbesteuererklaerung`), and the Command that records an Angabe of a yearly return.

use std::collections::BTreeMap;

use chrono::NaiveDate;
use decuma_abschluss::regeln::Regeln as Jahr;
use decuma_abschluss::steuern::Finanzierungsentgelte;
use decuma_commands::{Actor, Code, Command, Ctx, Error, Kind};
use decuma_core::{Betrag, Uuid};
use decuma_meldung::tx;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::ertragsteuer::{self as est, Beteiligung, Eingaben, GewEingaben, Regeln};

pub const KST: &str = "koerperschaftsteuererklaerung";
pub const GEWST: &str = "gewerbesteuererklaerung";

/// The Angaben a Meldungsart takes (every other line is computed and refused as an Angabe), and
/// which of them are the person's own amount on a flag.
fn angaben_der_art(art: &str) -> Option<(&'static [&'static str], &'static [&'static str])> {
    match art {
        KST => Some((
            &[
                "verlustvortrag",
                "zuwendungsvortrag",
                "geschenke",
                "aufsichtsrat",
                "zuwendungen",
                "einlagen",
                "einlagen_paid_by_year_end",
                "investitionsabzug_deducted",
                "investitionsabzug_added_back",
                "investitionsabzug_added_back_year",
                "nebenleistungen",
                "steuerfrei",
                "gesamtbetrag_vorjahr",
                "gesamtbetrag_second_prior_year",
                "ruecktrag_second_prior_year",
                "verzicht_ruecktrag",
                "anteilsuebertragung",
                "beteiligungen",
                "vorauszahlungen_kst",
                "vorauszahlungen_soli",
                "einlagekonto",
                "nachschuss",
                "verdeckte_gewinnausschuettung",
            ],
            &["verdeckte_gewinnausschuettung"],
        )),
        GEWST => Some((
            &[
                "fehlbetrag",
                "hebesatz",
                "rechte_einordnung",
                "grundsteuer",
                "vorauszahlungen",
                "mehrere_gemeinden",
                "zuwendungsvortrag",
            ],
            &[],
        )),
        crate::jahr_meldung::EBILANZ => Some((
            &[
                "steuerbilanz_abweichend",
                "kapitalanpassung",
                "betriebsvermoegen_vorjahr",
            ],
            // Judgments only a person of the Mandant states (the Kapitalanpassung is never proposed).
            &["kapitalanpassung", "betriebsvermoegen_vorjahr"],
        )),
        // The line of a Konto (`zeile.<Konto>`) and the group of an asset (`gruppe.<Anlage>`).
        crate::jahr_meldung::EUER => Some((&[], &[])),
        crate::feststellung_befehle::FESTSTELLUNG => Some((crate::feststellung_befehle::ANGABEN, &[])),
        _ => None,
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[schemars(rename = "ErtragAngabePayload")]
#[serde(deny_unknown_fields)]
pub struct AngabePayload {
    /// koerperschaftsteuererklaerung, gewerbesteuererklaerung or ebilanz.
    pub meldungsart: String,
    #[serde(rename = "year")]
    pub jahr: i32,
    pub zeile: String,
    /// An amount as a decimal string, true or false, or for `beteiligungen` a list of
    /// { dividende, quote_kalenderjahr, quote_erhebungszeitraum, erwerb_im_jahr, kapitalertragsteuer,
    /// solidaritaetszuschlag, bescheinigung }.
    pub wert: Value,
    #[serde(rename = "reason")]
    pub grund: String,
    /// The document it comes from (an assessment notice, a tax certificate).
    #[serde(default)]
    pub beleg_id: Option<Uuid>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct AngabeGesetzt {
    pub angabe_id: Uuid,
}

pub struct AngabeSetzen;

impl Command for AngabeSetzen {
    const NAME: &'static str = "filing.set_input";
    const FREIGABEKLASSE: Option<decuma_commands::Freigabeklasse> = Some(decuma_commands::Freigabeklasse::LedgerWrite);
    const DESCRIPTION: &'static str = "Records an Angabe of a yearly return, a fact only the Mandant knows (loss carried forward from the last notice, Hebesatz, shareholdings, donations; for the Einnahmenüberschussrechnung the line of a Konto, home office `home_office.*` and car `car.*`), with its reason and optionally the Beleg it comes from. Insert-only; part of the Meldungsstand, so a change voids a Freigabe. A computed line is refused; the amount on the flag of a verdeckte Gewinnausschüttung is accepted from a person or an API-Schlüssel only.";
    type Payload = AngabePayload;
    type Output = AngabeGesetzt;
    async fn handle(p: AngabePayload, ctx: &mut Ctx) -> Result<AngabeGesetzt, Error> {
        let Some((erlaubt, markiert)) = angaben_der_art(&p.meldungsart) else {
            return Err(
                Error::new(Code::Validation, format!("{} takes no Angaben", p.meldungsart))
                    .de("Für diese Meldung gibt es keine Angaben."),
            );
        };
        let euer = p.meldungsart == crate::jahr_meldung::EUER
            && (p.zeile.strip_prefix("zeile.").is_some_and(|k| !k.is_empty())
                || p.zeile
                    .strip_prefix("gruppe.")
                    .is_some_and(|k| k.parse::<Uuid>().is_ok())
                // Whether a waived rest had a business reason (`waiver.<Buchung>`).
                || p.zeile
                    .strip_prefix(crate::euer_befehle::WAIVER)
                    .is_some_and(|k| k.parse::<Uuid>().is_ok() && matches!(p.wert.as_str(), Some("business" | "private")))
                || p.zeile
                    .strip_prefix(crate::euer_befehle::SETTLEMENT)
                    .is_some_and(|k| k.parse::<Uuid>().is_ok() && matches!(p.wert.as_str(), Some("payment" | "reduction")))
                // Which lines money back is of (`return.<Buchung>`): the payment itself, or a Steuerschlüssel.
                || p.zeile
                    .strip_prefix(crate::euer_befehle::RETURN)
                    .is_some_and(|k| k.parse::<Uuid>().is_ok() && p.wert.as_str().is_some_and(|w| !w.is_empty()))
                // Home office and car (`home_office.*`, `car.*`), each value checked by its kind.
                || crate::euer_abzug::pruefen(&p.zeile, &p.wert)?);
        let feststellung = p.meldungsart == crate::feststellung_befehle::FESTSTELLUNG
            && ["zahlung.", "ergaenzung."]
                .iter()
                .any(|x| p.zeile.strip_prefix(x).is_some_and(|k| k.parse::<Uuid>().is_ok()));
        if !erlaubt.contains(&p.zeile.as_str()) && !euer && !feststellung {
            return Err(Error::new(
                Code::Validation,
                format!("{} is computed from the books, not declared", p.zeile),
            )
            .de("Diese Zeile wird aus den Büchern berechnet und kann nicht angegeben werden."));
        }
        if markiert.contains(&p.zeile.as_str()) && matches!(ctx.actor, Actor::Regel { .. } | Actor::Agent { .. }) {
            return Err(Error::new(
                Code::NeedsHuman,
                "an amount on a flag is stated by a person of the Mandant",
            )
            .de("Einen Betrag zu einer Markierung gibst du als Mensch selbst an.")
            .next("Ask a person of the Mandant to state it.")
            .next_de("Den Betrag selbst als Mensch angeben"));
        }
        if p.grund.trim().is_empty() {
            return Err(Error::new(Code::Validation, "give a reason").de("Gib einen Grund an."));
        }
        if p.meldungsart == crate::feststellung_befehle::FESTSTELLUNG {
            crate::feststellung_befehle::angabe_pruefen(&p.zeile, &p.wert)?;
        }
        let betrag = |w: &Value| w.as_str().is_some_and(|x| x.parse::<Betrag>().is_ok());
        if matches!(
            p.zeile.as_str(),
            "kapitalanpassung"
                | "betriebsvermoegen_vorjahr"
                | "nebenleistungen"
                | "nachschuss"
                | "gesamtbetrag_second_prior_year"
                | "ruecktrag_second_prior_year"
        ) && !betrag(&p.wert)
        {
            return Err(Error::new(Code::Validation, "state an amount").de("Gib einen Betrag an."));
        }
        if p.zeile == "investitionsabzug_added_back_year" && jahr_von(&p.wert).is_none_or(|j| j >= i64::from(p.jahr)) {
            return Err(Error::new(Code::Validation, "state the earlier year of the deduction")
                .de("Gib das frühere Jahr an, in dem der Betrag abgezogen wurde."));
        }
        if p.zeile == "hebesatz" {
            let h: Betrag = p.wert.as_str().and_then(|x| x.parse().ok()).ok_or_else(|| {
                Error::new(Code::Validation, "the Hebesatz is a percentage").de("Der Hebesatz ist ein Prozentsatz.")
            })?;
            let stichtag = NaiveDate::from_ymd_opt(p.jahr, 12, 31)
                .ok_or_else(|| Error::new(Code::Validation, "no such year").de("Dieses Jahr gibt es nicht."))?;
            let r = decuma_buchhaltung::regeln::version(ctx, "abschluss", "ertragsteuern", stichtag).await?;
            let s = decuma_abschluss::steuern::Saetze::aus(&r.inhalt)
                .ok_or_else(|| Error::new(Code::Internal, "rule data ertragsteuern"))?;
            if let Err(min) = decuma_abschluss::steuern::hebesatz_pruefen(h, &s) {
                return Err(Error::new(
                    Code::Validation,
                    format!("a Hebesatz below {min} percent does not exist for {}", p.jahr),
                )
                .de(format!(
                    "Einen Hebesatz unter {min} Prozent gibt es für {} nicht.",
                    p.jahr
                ))
                .next("Check the Hebesatz of the Gemeinde for that year.")
                .next_de("Den Hebesatz der Gemeinde für dieses Jahr prüfen"));
            }
        }
        let id = Uuid::new_v4();
        let actor = serde_json::to_value(&ctx.actor).map_err(|e| Error::new(Code::Internal, e.to_string()))?;
        sqlx::query(
            "insert into meldung_angabe (mandant_id, id, meldungsart, jahr, zeile, wert, grund, beleg_id, actor, erfasst_am)
             values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
        )
        .bind(ctx.target.id())
        .bind(id)
        .bind(&p.meldungsart)
        .bind(p.jahr)
        .bind(&p.zeile)
        .bind(&p.wert)
        .bind(&p.grund)
        .bind(p.beleg_id)
        .bind(actor)
        .bind(ctx.now)
        .execute(ctx.db())
        .await?;
        Ok(AngabeGesetzt { angabe_id: id })
    }
}

/// The newest Angabe per line of a Meldungsart and year.
async fn angaben(ctx: &mut Ctx, art: &str, jahr: i32) -> Result<BTreeMap<String, Value>, Error> {
    crate::jahr_meldung::angaben_lesen(ctx, art, jahr).await
}

fn betrag(a: &BTreeMap<String, Value>, k: &str) -> Option<Betrag> {
    a.get(k)?.as_str()?.parse().ok()
}

/// A year stated as a number or as text.
fn jahr_von(w: &Value) -> Option<i64> {
    w.as_i64().or_else(|| w.as_str()?.trim().parse().ok())
}

fn ja(a: &BTreeMap<String, Value>, k: &str) -> bool {
    a.get(k).and_then(Value::as_bool) == Some(true)
}

fn beteiligungen(a: &BTreeMap<String, Value>) -> Vec<Beteiligung> {
    let p = |x: &Value, k: &str| x[k].as_str().and_then(|v| v.parse::<Betrag>().ok());
    a.get("beteiligungen")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|x| Beteiligung {
            dividende: p(x, "dividende").unwrap_or_default(),
            quote_kalenderjahr: p(x, "quote_kalenderjahr"),
            quote_erhebungszeitraum: p(x, "quote_erhebungszeitraum"),
            erwerb_im_jahr: x["erwerb_im_jahr"].as_bool() == Some(true),
            kapitalertragsteuer: p(x, "kapitalertragsteuer").unwrap_or_default(),
            solidaritaetszuschlag: p(x, "solidaritaetszuschlag").unwrap_or_default(),
            bescheinigung: x["bescheinigung"].as_bool() == Some(true),
        })
        .collect()
}

#[derive(Deserialize, schemars::JsonSchema)]
#[schemars(rename = "ErtragJahrPayload")]
#[serde(deny_unknown_fields)]
pub struct JahrPayload {
    #[serde(rename = "year")]
    pub jahr: i32,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Ertragsteuern {
    #[serde(rename = "year")]
    pub jahr: i32,
    /// wartet_auf_jahresabschluss or berechnet.
    #[serde(rename = "state")]
    pub zustand: String,
    /// How the returns hang together, in three lines.
    pub zusammenhang: Vec<String>,
    pub koerperschaftsteuer: Option<est::Ergebnis>,
    pub gewerbesteuer: Option<est::GewErgebnis>,
    /// The tax computed here against the tax expense of the Jahresabschluss (Vorauszahlungen plus
    /// provision): (tax, booked).
    pub vergleich_jahresabschluss: Option<(Betrag, Betrag)>,
    /// The forms the returns need, with the case each is needed in.
    pub vordrucke: Vec<(String, String)>,
    #[serde(rename = "next_step")]
    pub naechster_schritt: String,
}

/// Saldo (Soll minus Haben) per Konto of the Buchungen dated in the year.
async fn salden(
    ctx: &mut Ctx,
    betrieb: Uuid,
    von: NaiveDate,
    bis: NaiveDate,
) -> Result<BTreeMap<String, Betrag>, Error> {
    let rows: Vec<(String, Betrag)> = sqlx::query_as(
        "select l.konto, sum(case when l.seite = 'soll' then l.betrag else -l.betrag end) from buchungszeile l
           join buchung b on b.id = l.buchung_id where b.betrieb_id = $1 and b.datum between $2 and $3 group by l.konto",
    )
    .bind(betrieb)
    .bind(von)
    .bind(bis)
    .fetch_all(ctx.db())
    .await?;
    Ok(rows.into_iter().collect())
}

pub struct ErtragsteuernLesen;

impl Command for ErtragsteuernLesen {
    const NAME: &'static str = "ertragsteuer.get";
    const DESCRIPTION: &'static str = "The Körperschaftsteuer- and Gewerbesteuererklärung of a year as calculation schemes from the stored Jahresabschluss to the tax: every line with its norm and origin (computed from the books, Angabe, flag), the flags with their triggers, the questions still open, the comparison with the tax expense of the Jahresabschluss and the forms. Before the Jahresabschluss is aufgestellt: wartet_auf_jahresabschluss.";
    const KIND: Kind = Kind::Query;
    type Payload = JahrPayload;
    type Output = Ertragsteuern;
    async fn handle(p: JahrPayload, ctx: &mut Ctx) -> Result<Ertragsteuern, Error> {
        let (e, mehrere) = rechnen(ctx, p.jahr).await?;
        if mehrere {
            return Err(mehrere_gemeinden());
        }
        Ok(e)
    }
}

/// The remaining loss carried forward of the Körperschaftsteuer and the Gewerbeverlust of a year's
/// returns as computed here (Anlage Verluste, GewSt 1 A), each None while its return is not computed
/// (no stored Jahresabschluss, an open Rückfrage, several Gemeinden): the proposal of the year-end
/// of the next year ([`decuma_abschluss::VortragAusErklaerung`]).
pub fn vortrag_aus_erklaerung(ctx: &mut Ctx, jahr: i32) -> decuma_abschluss::Vortrag<'_> {
    Box::pin(async move {
        let Ok((e, mehrere)) = rechnen(ctx, jahr).await else {
            return Ok((None, None));
        };
        Ok((
            e.koerperschaftsteuer
                .as_ref()
                .filter(|k| k.steuer.is_some())
                .map(|k| k.verlustvortrag),
            e.gewerbesteuer
                .as_ref()
                .filter(|g| !mehrere && g.rueckfragen.is_empty())
                .map(|g| g.fehlbetrag),
        ))
    })
}

fn mehrere_gemeinden() -> Error {
    Error::new(
        Code::Conflict,
        "Betriebsstätten in more than one Gemeinde: the apportionment is not computed",
    )
    .de("Betriebsstätten in mehreren Gemeinden: Die Zerlegung berechnet Decuma nicht.")
    .next("File the Gewerbesteuererklärung with the Zerlegungserklärung by hand and record it as filed elsewhere.")
    .next_de("Gewerbesteuererklärung mit Zerlegungserklärung von Hand abgeben und als extern abgegeben vermerken")
}

/// Both schemes of a year, and whether the Mandant stated Betriebsstätten in more than one
/// Gemeinde (no apportionment is computed).
pub async fn rechnen(ctx: &mut Ctx, jahr: i32) -> Result<(Ertragsteuern, bool), Error> {
    rechnen_mit(ctx, jahr).await.map(|(e, m, _)| (e, m))
}

/// [`rechnen`] with what the schemes read (none before the Aufstellung).
async fn rechnen_mit(
    ctx: &mut Ctx,
    jahr: i32,
) -> Result<(Ertragsteuern, bool, Option<(Eingaben, GewEingaben)>), Error> {
    let p = JahrPayload { jahr };
    {
        let sp = ctx.sprache;
        let art: String = sqlx::query_scalar("select mandantenart from mandant")
            .fetch_one(ctx.db())
            .await?;
        if art != "juristische_person" {
            return Err(Error::new(
                Code::NotAllowed,
                "Körperschaftsteuer and Gewerbesteuer of a Kapitalgesellschaft only",
            )
            .de("Körperschaftsteuer und Gewerbesteuer gibt es hier nur für eine Kapitalgesellschaft."));
        }
        let betrieb = decuma_buchhaltung::betrieb(ctx, None).await?;
        let (von, bis) = (
            NaiveDate::from_ymd_opt(p.jahr, 1, 1).expect("date"),
            NaiveDate::from_ymd_opt(p.jahr, 12, 31).expect("date"),
        );
        let zusammenhang = vec![
            tx(
                sp,
                "The Jahresabschluss is the start of both returns.",
                "Der Jahresabschluss ist der Ausgangspunkt beider Erklärungen.",
            ),
            tx(
                sp,
                "The Körperschaftsteuer is computed first; the Gewerbesteuer starts from its Summe der Einkünfte.",
                "Zuerst wird die Körperschaftsteuer berechnet; die Gewerbesteuer beginnt bei ihrer Summe der Einkünfte.",
            ),
            tx(
                sp,
                "Nothing is circular: neither tax reduces the income it is computed from.",
                "Nichts ist zirkulär: Keine der beiden Steuern mindert das Einkommen, aus dem sie berechnet wird.",
            ),
        ];
        let gespeichert: Option<(i64, Value)> = sqlx::query_as(
            "select letzte_nummer, werte from jahresabschluss where betrieb_id = $1 and jahr = $2 order by version desc limit 1",
        )
        .bind(betrieb)
        .bind(p.jahr)
        .fetch_optional(ctx.db())
        .await?;
        let Some((nr, werte)) = gespeichert else {
            return Ok((
                Ertragsteuern {
                    jahr: p.jahr,
                    zustand: "wartet_auf_jahresabschluss".into(),
                    zusammenhang,
                    koerperschaftsteuer: None,
                    gewerbesteuer: None,
                    vergleich_jahresabschluss: None,
                    vordrucke: vec![],
                    naechster_schritt: tx(
                        sp,
                        "Set up the Jahresabschluss in the workbook of the year.",
                        "Jahresabschluss in der Arbeitsmappe des Jahres aufstellen",
                    ),
                },
                false,
                None,
            ));
        };
        let spaeter: bool = sqlx::query_scalar(
            "select exists(select 1 from buchung where betrieb_id = $1 and nummer > $2 and datum between $3 and $4)",
        )
        .bind(betrieb)
        .bind(nr)
        .bind(von)
        .bind(bis)
        .fetch_one(ctx.db())
        .await?;
        if spaeter {
            ctx.warn(
                "jahresabschluss_superseded",
                "A Buchung after the Aufstellung changed the year; the returns rest on the stored Jahresabschluss.",
                "Eine Buchung nach der Aufstellung hat das Jahr geändert; die Erklärungen beruhen auf dem gespeicherten Jahresabschluss.",
            );
        }
        let jahr = Jahr::laden(ctx, p.jahr, von, bis).await?;
        let e = decuma_buchhaltung::regeln::version(ctx, "abschluss", "erklaerung", bis)
            .await
            .map_err(|_| decuma_abschluss::regeln::ohne_regeln(p.jahr, "erklaerung"))?;
        let r = Regeln::aus(jahr.saetze.clone(), &e.inhalt)
            .ok_or_else(|| Error::new(Code::Internal, "rule data erklaerung"))?;
        let plan = decuma_buchhaltung::journal::plan(ctx, betrieb, bis, false).await?;
        let s = salden(ctx, betrieb, von, bis).await?;
        let k = |skr04: &str| -> Betrag {
            plan.konto_der_regel(skr04)
                .ok()
                .and_then(|n| s.get(&n).copied())
                .unwrap_or_default()
        };
        let summe_position = |pos: &str| -> Betrag {
            plan.konten
                .values()
                .filter(|x| x.position.as_deref() == Some(pos))
                .filter_map(|x| s.get(&x.nummer))
                .sum()
        };
        let kn = &jahr.konten;
        let (kst_b, soli_b, gew_b) = (
            k(&kn.koerperschaftsteuer),
            k(&kn.solidaritaetszuschlag),
            k(&kn.gewerbesteuer),
        );
        // Vorauszahlungen booked as expense: the expense less the provision formed in the year.
        let vz = |aufwand: Betrag, rueck: &str| aufwand + k(rueck);
        let kst_a = angaben(ctx, KST, p.jahr).await?;
        let gew_a = angaben(ctx, GEWST, p.jahr).await?;
        let hebesatz: Option<Betrag> = gew_a.get("hebesatz").and_then(|v| v.as_str()?.parse().ok()).or({
            let h: Option<Value> = sqlx::query_scalar(
                "select wert from abschluss_angabe where jahr = $1 and schluessel = 'hebesatz' order by erfasst_am desc limit 1",
            )
            .bind(p.jahr)
            .fetch_optional(ctx.db())
            .await?;
            h.and_then(|v| {
                v.as_str()
                    .or(v["hebesatz"].as_str())
                    .or(v["prozent"].as_str())
                    .map(str::to_owned)
            })
                .and_then(|x| x.parse().ok())
        });
        // The loss carried forward the person already gave for the Steuerrückstellungen of the year-end.
        let mut vortrag = [None, None];
        for (i, s) in ["verlustvortrag_koerperschaftsteuer", "verlustvortrag_gewerbesteuer"]
            .iter()
            .enumerate()
        {
            let w: Option<Value> = sqlx::query_scalar(
                "select wert from abschluss_angabe where jahr = $1 and schluessel = $2 order by erfasst_am desc limit 1",
            )
            .bind(p.jahr)
            .bind(s)
            .fetch_optional(ctx.db())
            .await?;
            vortrag[i] = w.and_then(|w| w["betrag"].as_str()?.parse::<Betrag>().ok());
        }
        // Triggers of a verdeckte Gewinnausschüttung: Buchungen on Konten with Gesellschafter in
        // their label, and every Buchung of the year with a Geschäftspartner who is Gesellschafter,
        // Geschäftsführer or nahestehende Person (buchung_partner).
        let mut ausloeser: Vec<String> = plan
            .konten
            .values()
            .filter(|x| x.bezeichnung.contains("Gesellschafter") && s.get(&x.nummer).is_some_and(|b| !b.is_zero()))
            .map(|x| format!("{} {}", x.nummer, x.bezeichnung))
            .collect();
        let verborgen: Vec<Uuid> = decuma_mandant::richtlinie::lohn_verborgen(ctx)
            .await?
            .into_keys()
            .collect();
        let partner: Vec<(i64, NaiveDate, String, String, String)> = sqlx::query_as(
            "select b.nummer, b.datum, case when b.id = any($4) then 'Lohn' else b.text end, g.name, g.beziehung from buchung b
               join buchung_partner p on p.buchung_id = b.id join geschaeftspartner g on g.id = p.geschaeftspartner_id
              where b.betrieb_id = $1 and b.datum between $2 and $3 and g.beziehung is not null order by b.nummer",
        )
        .bind(betrieb)
        .bind(von)
        .bind(bis)
        .bind(&verborgen)
        .fetch_all(ctx.db())
        .await?;
        for (nr, d, text, name, bz) in partner {
            ausloeser.push(format!(
                "Buchung {nr} vom {}: {text} ({name}, {})",
                sp.tag(d),
                bz.replace('_', " ")
            ));
        }
        let jue: Betrag = werte["jahresergebnis"]
            .as_str()
            .and_then(|x| x.parse().ok())
            .unwrap_or_default();
        let bewirtung = k("6640") + k("6644");
        let kr = plan.version.kennung.clone();
        let saldo = |n: &str| s.get(n).copied().unwrap_or_default();
        let x = Eingaben {
            jahresueberschuss: jue,
            koerperschaftsteuer: kst_b,
            solidaritaetszuschlag: soli_b,
            gewerbesteuer: gew_b,
            nebenleistungen: nebenleistungen(&kr, &saldo),
            bewirtung,
            geschenke: betrag(&kst_a, "geschenke").unwrap_or_default(),
            aufsichtsrat: betrag(&kst_a, "aufsichtsrat").unwrap_or_default(),
            zuwendungen: betrag(&kst_a, "zuwendungen").unwrap_or_default(),
            umsaetze: -summe_position("guv.1"),
            loehne: summe_position("guv.6.a"),
            beteiligungen: beteiligungen(&kst_a),
            investitionsabzug_deducted: betrag(&kst_a, "investitionsabzug_deducted").unwrap_or_default(),
            investitionsabzug_added_back: betrag(&kst_a, "investitionsabzug_added_back").unwrap_or_default(),
            einlagen: betrag(&kst_a, "einlagen").unwrap_or_default(),
            steuerfrei: betrag(&kst_a, "steuerfrei").unwrap_or_default(),
            vga: betrag(&kst_a, "verdeckte_gewinnausschuettung").unwrap_or_default(),
            verlustvortrag: betrag(&kst_a, "verlustvortrag").or(vortrag[0]),
            zuwendungsvortrag: betrag(&kst_a, "zuwendungsvortrag").unwrap_or_default(),
            gesamtbetrag_vorjahr: betrag(&kst_a, "gesamtbetrag_vorjahr"),
            gesamtbetrag_vorvorjahr: betrag(&kst_a, "gesamtbetrag_second_prior_year"),
            ruecktrag_vorvorjahr: betrag(&kst_a, "ruecktrag_second_prior_year"),
            verzicht_ruecktrag: ja(&kst_a, "verzicht_ruecktrag"),
            vga_ausloeser: ausloeser,
            anteilsuebertragung: ja(&kst_a, "anteilsuebertragung"),
            vorauszahlungen_kst: betrag(&kst_a, "vorauszahlungen_kst")
                .unwrap_or(vz(kst_b, &kn.koerperschaftsteuer_rueckstellung)),
            vorauszahlungen_soli: betrag(&kst_a, "vorauszahlungen_soli")
                .unwrap_or(vz(soli_b, &kn.solidaritaetszuschlag_rueckstellung)),
        };
        let kst = est::koerperschaftsteuer(&x, &r);
        let position = |n: &str| plan.konten.get(n).and_then(|k| k.position.clone());
        let gx = GewEingaben {
            gewinn: kst.summe_der_einkuenfte,
            // Of the Nebenleistungen on Konten of Zinsen und ähnliche Aufwendungen, the non-deductible
            // ones are added back in the Gewinn already and the deductible Säumniszuschläge are no
            // Entgelte für Schulden; the deductible interest of §§ 233a to 237 AO counts in full (kb
            // gewerbesteuer-erklaerung.md, "Steuerliche Nebenleistungen in Zeile 50").
            finanzierungsentgelte: Finanzierungsentgelte {
                zinsen: zinsen_und_saeumniszuschlaege(&kr, &s, &position).0,
                miete_unbeweglich: k("6310"),
                ..Default::default()
            },
            rechte_fraglich: k("6837"),
            rechte_einordnung: gew_a.get("rechte_einordnung").and_then(Value::as_bool),
            saeumniszuschlaege: zinsen_und_saeumniszuschlaege(&kr, &s, &position).1,
            beteiligungen: x.beteiligungen.clone(),
            grundsteuer: betrag(&gew_a, "grundsteuer").unwrap_or_default(),
            zuwendungen: x.zuwendungen,
            umsaetze: x.umsaetze,
            loehne: x.loehne,
            zuwendungsvortrag: betrag(&gew_a, "zuwendungsvortrag").unwrap_or_default(),
            fehlbetrag: betrag(&gew_a, "fehlbetrag").or(vortrag[1]),
            hebesatz,
            vorauszahlungen: betrag(&gew_a, "vorauszahlungen").unwrap_or(vz(gew_b, &kn.gewerbesteuer_rueckstellung)),
        };
        let gew = est::gewerbesteuer(&gx, &r);
        let vergleich = kst.steuer.as_ref().zip(gew.steuer).map(|(st, g)| {
            (
                crate::jahr_meldung::zwei(st.koerperschaftsteuer + st.solidaritaetszuschlag + g),
                crate::jahr_meldung::zwei(kst_b + soli_b + gew_b),
            )
        });
        let mut vordrucke = vec![
            ("KSt 1".to_string(), tx(sp, "always", "immer")),
            ("Anlage GK".into(), tx(sp, "always", "immer")),
            ("Anlage ZVE".into(), tx(sp, "always", "immer")),
            (
                "Anlage KSt 1 F".into(),
                tx(
                    sp,
                    "always, also with an Einlagekonto of zero",
                    "immer, auch mit einem Einlagekonto von null",
                ),
            ),
            ("GewSt 1 A".into(), tx(sp, "always", "immer")),
        ];
        if !x.beteiligungen.is_empty() {
            vordrucke.push((
                "Anlage WA".into(),
                tx(
                    sp,
                    "with withheld Kapitalertragsteuer",
                    "bei einbehaltener Kapitalertragsteuer",
                ),
            ));
            vordrucke.push((
                "Anlage BEG".into(),
                tx(sp, "with income from shareholdings", "bei Beteiligungserträgen"),
            ));
        }
        if kst.verlustvortrag > Betrag::ZERO || kst.gesamtbetrag_der_einkuenfte < Betrag::ZERO {
            vordrucke.push((
                "Anlage Verluste".into(),
                tx(
                    sp,
                    "with a loss or a loss carried forward",
                    "bei Verlust oder Verlustvortrag",
                ),
            ));
        }
        if !x.zuwendungen.is_zero() {
            vordrucke.push(("Anlage Z".into(), tx(sp, "with donations", "bei Spenden")));
        }
        let naechster_schritt = match kst.rueckfragen.first().or(gew.rueckfragen.first()) {
            Some(q) => tx(
                sp,
                format!("Answer the question {} (filing.set_input).", q.schluessel),
                format!("Offene Angabe {} beantworten", q.schluessel),
            ),
            None => tx(
                sp,
                "Check the schemes and the flags.",
                "Rechenschema und Markierungen prüfen",
            ),
        };
        Ok((
            Ertragsteuern {
                jahr: p.jahr,
                zustand: "berechnet".into(),
                zusammenhang,
                koerperschaftsteuer: Some(kst),
                gewerbesteuer: Some(gew),
                vergleich_jahresabschluss: vergleich,
                vordrucke,
                naechster_schritt,
            },
            ja(&gew_a, "mehrere_gemeinden"),
            Some((x, gx)),
        ))
    }
}

pub(crate) fn wartet(jahr: i32) -> Error {
    Error::new(
        Code::Conflict,
        format!("the Jahresabschluss {jahr} is not aufgestellt yet; the return rests on it"),
    )
    .de(format!(
        "Der Jahresabschluss {jahr} ist noch nicht aufgestellt; die Erklärung beruht auf ihm."
    ))
    .next("Set up the Jahresabschluss in the workbook of the year (#/steuern/jahresabschluss).")
    .next_de("Jahresabschluss in der Arbeitsmappe des Jahres aufstellen")
}

/// The question behind a Rückfrage of the schemes.
fn frage(k: &str, sp: decuma_commands::Sprache) -> String {
    let (en, de) = match k {
        "gesamtbetrag_vorjahr" => (
            "What was the Gesamtbetrag der Einkünfte of the previous year? It caps the carry-back of the loss.",
            "Wie hoch war der Gesamtbetrag der Einkünfte des Vorjahres? Er begrenzt den Rücktrag des Verlusts.",
        ),
        "gesamtbetrag_second_prior_year" => (
            "What was the Gesamtbetrag der Einkünfte of the second previous year? It takes the rest of the carry-back.",
            "Wie hoch war der Gesamtbetrag der Einkünfte des vorletzten Jahres? Er nimmt den Rest des Rücktrags auf.",
        ),
        "verlustvortrag" => (
            "What is the remaining loss carried forward in the last notice?",
            "Wie hoch ist der verbleibende Verlustvortrag laut letztem Bescheid?",
        ),
        "mindestbesteuerung" => (
            "The loss deduction above the base amount is not computed for this year; enter the return by hand.",
            "Den Verlustabzug über dem Sockelbetrag berechnet Decuma für dieses Jahr nicht; die Erklärung von Hand abgeben.",
        ),
        "beteiligungsquote" => (
            "What share did the company hold at the beginning of the calendar year?",
            "Wie hoch war die Beteiligung zu Beginn des Kalenderjahres?",
        ),
        "beteiligungsquote_erhebungszeitraum" => (
            "What share did the company hold at the beginning of the Erhebungszeitraum?",
            "Wie hoch war die Beteiligung zu Beginn des Erhebungszeitraums?",
        ),
        "steuerbescheinigung" => (
            "Is there a tax certificate for the withheld Kapitalertragsteuer?",
            "Liegt eine Steuerbescheinigung über die einbehaltene Kapitalertragsteuer vor?",
        ),
        "fehlbetrag" => (
            "What is the trade loss carried forward in the last Feststellungsbescheid?",
            "Wie hoch ist der vortragsfähige Gewerbeverlust laut letztem Feststellungsbescheid?",
        ),
        "hebesatz" => (
            "What is the Hebesatz of the Gemeinde for the year?",
            "Wie hoch ist der Hebesatz der Gemeinde für das Jahr?",
        ),
        "zuwendungen_fehlbetrag" => (
            "The reduction for donations would create or raise a trade loss; Decuma does not compute this year's Gewerbesteuer, enter the return by hand.",
            "Die Kürzung für Spenden würde einen Gewerbeverlust entstehen lassen oder erhöhen; die Gewerbesteuer dieses Jahres berechnet Decuma nicht, die Erklärung von Hand abgeben.",
        ),
        "saeumniszuschlaege" => (
            "Deductible Säumniszuschläge decide whether the Finanzierungsanteile exceed the Freibetrag of § 8 Nr. 1 GewStG: are they Entgelte für Schulden (GewSt 1 A Zeile 50)?",
            "Abziehbare Säumniszuschläge entscheiden, ob die Finanzierungsanteile den Freibetrag des § 8 Nr. 1 GewStG übersteigen: Sind sie Entgelte für Schulden (GewSt 1 A Zeile 50)?",
        ),
        "verlustruecktrag_hoechstbetrag" => (
            "How much of the loss is carried back into the second previous year? State it (ruecktrag_second_prior_year); the possible amounts stand with the marker of the same key.",
            "Wie viel des Verlusts wird in das vorletzte Jahr zurückgetragen? Gib den Betrag an; die möglichen Beträge stehen bei der Markierung.",
        ),
        "nachschuss" => (
            "A Nachschuss was credited to the Nachschusskapital: how much of it was paid in the financial year?",
            "Auf das Nachschusskapital wurde ein Nachschuss gebucht: Wie viel davon ist im Wirtschaftsjahr gezahlt worden?",
        ),
        _ => (k, k),
    };
    tx(sp, en, de)
}

fn markierung_titel(k: &str) -> &'static str {
    match k {
        "verdeckte_gewinnausschuettung" => "Verdeckte Gewinnausschüttung",
        "anteilsuebertragung" => "Übertragung von Anteilen im Jahr",
        "rechteueberlassung" => "Einordnung von Software- und Lizenzentgelten",
        "beteiligungserwerb_im_jahr" => "Beteiligung im Jahr erworben",
        "verlustruecktrag_hoechstbetrag" => "Rücktrag in das vorletzte Jahr",
        _ => "Markierung",
    }
}

/// The rows of a scheme as rows of the Meldung.
pub fn zeilen(z: &[est::Zeile], sp: decuma_commands::Sprache) -> Vec<crate::jahr_meldung::Zeile> {
    z.iter()
        .map(|z| crate::jahr_meldung::Zeile {
            schluessel: z.schluessel.into(),
            nr: z.nr.map(u32::from),
            formularzeile: None,
            formular: vec![],
            bezeichnung: crate::jahr_meldung::bezeichnung(z.schluessel, sp),
            herkunft: serde_json::to_value(z.herkunft)
                .ok()
                .and_then(|v| v.as_str().map(str::to_owned))
                .unwrap_or_default(),
            wert: z.betrag.map(crate::jahr_meldung::zwei),
        })
        .collect()
}

fn rechenzeile(k: &str, b: Betrag, sp: decuma_commands::Sprache) -> crate::jahr_meldung::Zeile {
    crate::jahr_meldung::Zeile {
        schluessel: k.into(),
        nr: None,
        formularzeile: None,
        formular: vec![],
        bezeichnung: crate::jahr_meldung::bezeichnung(k, sp),
        herkunft: "rechenschritt".into(),
        wert: Some(crate::jahr_meldung::zwei(b)),
    }
}

/// The Körperschaftsteuer- or Gewerbesteuererklärung as a Meldung (crate::jahr_meldung).
pub async fn als_meldung(
    ctx: &mut Ctx,
    art: crate::jahr_meldung::Art,
    jahr: i32,
) -> Result<crate::jahr_meldung::Berechnung, Error> {
    use crate::jahr_meldung::{Art, Berechnung, Frage, Markierung};
    let sp = ctx.sprache;
    let (e, mehrere, eingaben) = rechnen_mit(ctx, jahr).await?;
    let (Some(kst), Some(gew), Some((x, gx))) = (&e.koerperschaftsteuer, &e.gewerbesteuer, eingaben) else {
        return Ok(Berechnung::leer(wartet(jahr)));
    };
    let fragen = |r: &[est::Rueckfrage]| -> Vec<Frage> {
        r.iter()
            .map(|q| Frage {
                schluessel: q.schluessel.into(),
                frage: frage(q.schluessel, sp),
                norm: q.norm.into(),
            })
            .collect()
    };
    let marken = |m: &[est::Markierung]| -> Vec<Markierung> {
        m.iter()
            .map(|m| Markierung {
                schluessel: m.schluessel.into(),
                titel: markierung_titel(m.schluessel).into(),
                norm: m.norm.into(),
                ausloeser: m.ausloeser.clone(),
            })
            .collect()
    };
    // The lines of the official forms of the year, where the rule data name them (none for a year
    // without a version); the values the forms ask beyond the scheme only then.
    let linien = match NaiveDate::from_ymd_opt(jahr, 12, 31) {
        Some(tag) => decuma_buchhaltung::regeln::version(ctx, "abschluss", "formularzeilen", tag)
            .await
            .ok()
            .map(|v| v.inhalt),
        None => None,
    };
    let kst_a = angaben(ctx, KST, jahr).await?;
    let mut einlagen_offen = Betrag::ZERO;
    let mut erstes_jahr_leistung = false;
    let mut b = Berechnung::leer(wartet(jahr));
    b.wartet = None;
    match art {
        Art::Kst => {
            b.zeilen = zeilen(&kst.zeilen, sp);
            if let Some(st) = &kst.steuer {
                for (k, v) in [
                    ("festzusetzende_koerperschaftsteuer", st.koerperschaftsteuer),
                    ("festzusetzender_solidaritaetszuschlag", st.solidaritaetszuschlag),
                    ("anrechnung_kapitalertragsteuer", st.anrechnung_kapitalertragsteuer),
                    ("anrechnung_solidaritaetszuschlag", st.anrechnung_solidaritaetszuschlag),
                    ("abschluss_koerperschaftsteuer", st.abschluss_kst),
                    ("abschluss_solidaritaetszuschlag", st.abschluss_soli),
                ] {
                    b.zeilen.push(rechenzeile(k, v, sp));
                }
                b.abschluss = Some(crate::jahr_meldung::zwei(st.abschluss_kst + st.abschluss_soli));
            }
            // Einlagen in the Kapitalrücklage of the year, recorded outside the result (Anlage KSt 1 F;
            // kb koerperschaftsteuer-erklaerung.md, "Zeilen für die Übertragung").
            // A credit on the Nachschusskapital: how much of it was paid in the year is a Rückfrage
            // (Angabe `nachschuss`), and Zeile 95 shows nothing until then (ja-steuer-042); the
            // paid part is an Einlage of the year (§ 27 Abs. 1 Satz 1 KStG).
            let (einlagen, nachschuss) = einlagen_kapitalruecklage(ctx, jahr).await?;
            let angabe = angaben(ctx, KST, jahr).await?.remove("nachschuss");
            let gezahlt = nachschuss_gezahlt(nachschuss, angabe.as_ref());
            if let Some(g) = gezahlt
                && !(einlagen + g).is_zero()
            {
                b.zeilen.push(crate::jahr_meldung::Zeile {
                    herkunft: "berechnet".into(),
                    ..rechenzeile("einlagen_kapitalruecklage", einlagen + g, sp)
                });
            }
            if linien.is_some() {
                // The answered part of a Nachschuss counts in Zeile 95, so in Zeile 152 too.
                let mut z = kst_zusatz(ctx, jahr, &kst_a, einlagen + gezahlt.unwrap_or_default()).await?;
                z.einlagekonto_offen |= gezahlt.is_none();
                einlagen_offen = z.einlagen_offen;
                erstes_jahr_leistung = z.leistung_erstes_jahr || (z.eigenkapital.is_none() && x.vga > Betrag::ZERO);
                b.zeilen.extend(kst_zusatzzeilen(&x, &z, sp));
            }
            b.rueckfragen = fragen(&kst.rueckfragen);
            if gezahlt.is_none() {
                b.rueckfragen.push(Frage {
                    schluessel: "nachschuss".into(),
                    frage: frage("nachschuss", sp),
                    norm: "§ 27 Abs. 1 Satz 1 KStG; § 42 Abs. 2 GmbHG".into(),
                });
            }
            if erstes_jahr_leistung {
                b.rueckfragen.push(Frage {
                    schluessel: "leistung_erstes_wirtschaftsjahr".into(),
                    frage: tx(
                        sp,
                        "A Leistung to the shareholders is recorded in the first Wirtschaftsjahr: without a previous year there is no ausschüttbarer Gewinn; how far does it reduce the steuerliches Einlagekonto?",
                        "Im ersten Wirtschaftsjahr ist eine Leistung an die Gesellschafter erfasst: Ohne Vorjahr gibt es keinen ausschüttbaren Gewinn; wie weit mindert sie das steuerliche Einlagekonto?",
                    ),
                    norm: "§ 27 Abs. 1 Satz 3 bis 5 KStG".into(),
                });
            }
            if einlagen_offen > Betrag::ZERO {
                let (de, en) = (
                    decuma_commands::Sprache::De.eur(einlagen_offen),
                    decuma_commands::Sprache::En.eur(einlagen_offen),
                );
                b.rueckfragen.push(Frage {
                    schluessel: "eigenkapital_einlagen_offen".into(),
                    frage: tx(
                        sp,
                        format!("{en} of the Stammkapital are not called in and deducted openly in the Bilanz. Which Eigenkapital per the Steuerbilanz applies to the Feststellung?"),
                        format!("Das Stammkapital ist zu {de} nicht eingefordert und in der Bilanz offen abgesetzt. Welches Eigenkapital laut Steuerbilanz gilt für die Feststellung?"),
                    ),
                    norm: "§ 27 Abs. 1 Satz 5 KStG; § 272 Abs. 1 HGB".into(),
                });
            }
            b.markierungen = marken(&kst.markierungen);
            b.bericht = serde_json::to_value(kst).unwrap_or_default();
        }
        _ => {
            b.zeilen = zeilen(&gew.zeilen, sp);
            if let Some(a) = gew.abschluss {
                b.zeilen.push(rechenzeile("abschluss_gewerbesteuer", a, sp));
            }
            if linien.is_some() {
                let mut z = gew_zusatzzeilen(&gx, sp);
                // Zeile 50 waits for the answer on the Säumniszuschläge (ja-steuer-060).
                if gew.rueckfragen.iter().any(|q| q.schluessel == "saeumniszuschlaege") {
                    z.retain(|z| z.schluessel != "entgelte_fuer_schulden");
                }
                b.zeilen.extend(z);
            }
            b.abschluss = gew.abschluss.map(crate::jahr_meldung::zwei);
            b.rueckfragen = fragen(&gew.rueckfragen);
            b.markierungen = marken(&gew.markierungen);
            b.bericht = serde_json::to_value(gew).unwrap_or_default();
            if mehrere {
                b.nicht_unterstuetzt = Some(mehrere_gemeinden());
            }
        }
    }
    if let Some(v) = &linien {
        let a = Blattangaben {
            kapitalertragsteuer_angerechnet: kst
                .steuer
                .as_ref()
                .is_some_and(|s| !s.anrechnung_kapitalertragsteuer.is_zero()),
            nebenleistungen: betrag(&kst_a, "nebenleistungen"),
            investitionsabzug_jahr: kst_a.get("investitionsabzug_added_back_year").and_then(jahr_von),
            einlagen_geleistet: kst_a.get("einlagen_paid_by_year_end").and_then(Value::as_bool),
            steuerbilanz_abweichend: ja(
                &angaben(ctx, crate::jahr_meldung::EBILANZ, jahr).await?,
                "steuerbilanz_abweichend",
            ),
            einlagen_offen_abgesetzt: einlagen_offen > Betrag::ZERO,
        };
        for k in formular(v, art.kurz(), &mut b.zeilen, &a) {
            let (betrag, norm) = match k {
                "investitionsabzug_added_back_year" => (x.investitionsabzug_added_back, "§ 7g Abs. 2 Satz 1 EStG"),
                "einlagen_paid_by_year_end" => (x.einlagen, "§ 8 Abs. 3 Satz 3 KStG"),
                "nebenleistungen_negativ" => (x.nebenleistungen, "R 10.1 Abs. 2 Satz 3 KStR 2022"),
                _ => (Betrag::ZERO, "§ 10 Nr. 2 KStG; § 4 Abs. 5b EStG"),
            };
            b.rueckfragen.push(Frage {
                schluessel: k.into(),
                frage: blattfrage(k, betrag, sp),
                norm: norm.into(),
            });
        }
    }
    b.zusatz = json!({ "vordrucke": e.vordrucke });
    Ok(b)
}

/// The question behind an Angabe that decides the line of a form (D-262: where an amount is declared).
fn blattfrage(k: &str, b: Betrag, sp: decuma_commands::Sprache) -> String {
    let (de, en) = (decuma_commands::Sprache::De.eur(b), decuma_commands::Sprache::En.eur(b));
    match k {
        "investitionsabzug_added_back_year" => tx(
            sp,
            format!("In which year was the Investitionsabzugsbetrag of {en} deducted?"),
            format!("In welchem Jahr wurde der Investitionsabzugsbetrag von {de} abgezogen?"),
        ),
        "einlagen_paid_by_year_end" => tx(
            sp,
            format!("Was the Einlage of {en} paid by the end of the business year?"),
            format!("Wurde die Einlage von {de} bis zum Ende des Wirtschaftsjahrs geleistet?"),
        ),
        "nebenleistungen_negativ" => tx(
            sp,
            format!(
                "The refunded Nachzahlungszinsen are higher than the non-deductible Nebenleistungen of the year (balance {en}). How is the balance entered in Anlage GK Zeile 88? Until then the line is not shown."
            ),
            format!(
                "Die erstatteten Nachzahlungszinsen sind höher als die nicht abziehbaren Nebenleistungen des Jahrs (Saldo {de}). Wie wird der Saldo in Anlage GK Zeile 88 eingetragen? Bis dahin wird die Zeile nicht gezeigt."
            ),
        ),
        _ => tx(
            sp,
            "How much of the booked Körperschaftsteuer, Solidaritätszuschlag and Gewerbesteuer are Nebenleistungen (Säumniszuschläge, Verspätungszuschläge, interest)? 0 when none.",
            "Wie viel der gebuchten Körperschaftsteuer, des Solidaritätszuschlags und der Gewerbesteuer sind Nebenleistungen (Säumnis- und Verspätungszuschläge, Zinsen)? 0, wenn keine.",
        ),
    }
}

/// What the Körperschaftsteuer forms ask beyond the scheme and the books give or the person stated.
#[derive(Clone, Debug, Default)]
pub struct KstZusatz {
    pub einlagen_kapitalruecklage: Betrag,
    /// The Nebenleistungen in the booked taxes, as stated.
    pub nebenleistungen: Option<Betrag>,
    /// Passiva A at the end of the previous year (Zeile 17); None in the first Wirtschaftsjahr.
    pub eigenkapital: Option<Betrag>,
    pub nennkapital: Option<Betrag>,
    /// Uncalled Einlagen deducted openly from the gezeichnetes Kapital (`nennkapital`).
    pub einlagen_offen: Betrag,
    /// The steuerliches Einlagekonto at the end of the previous year, as stated.
    pub einlagekonto: Option<Betrag>,
    pub einlagen_geleistet: Option<bool>,
    /// A distribution flowed out in the year (a Leistung, § 27 Abs. 1 Satz 3 KStG), or a Nachschuss
    /// of Zeile 95 is asked: the end of the Einlagekonto is not computed.
    pub einlagekonto_offen: bool,
    /// A Leistung in the first Wirtschaftsjahr: Zeile 20 and the use of the Einlagekonto are asked
    /// (ja-steuer-058).
    pub leistung_erstes_jahr: bool,
}

async fn kst_zusatz(
    ctx: &mut Ctx,
    jahr: i32,
    a: &BTreeMap<String, Value>,
    einlagen_kapitalruecklage: Betrag,
) -> Result<KstZusatz, Error> {
    let betrieb = decuma_buchhaltung::betrieb(ctx, None).await?;
    // Zeile 18 from the balances at the end of the previous year (BMF vom 04.06.2003, Rn. 15): the
    // Buchungen of that year, or for a first year in Decuma the Saldenvortrag of this one.
    let (vj_von, vj_bis) = (
        NaiveDate::from_ymd_opt(jahr - 1, 1, 1).expect("date"),
        NaiveDate::from_ymd_opt(jahr - 1, 12, 31).expect("date"),
    );
    let mut vorjahr = salden(ctx, betrieb, vj_von, vj_bis).await?;
    if vorjahr.is_empty() {
        vorjahr = sqlx::query_as(
            "select l.konto, sum(case when l.seite = 'soll' then l.betrag else -l.betrag end) from buchungszeile l
               join buchung b on b.id = l.buchung_id
              where b.betrieb_id = $1 and b.datum between $2 and $3 and coalesce(b.erfassung ? 'saldenvortrag', false)
              group by l.konto",
        )
        .bind(betrieb)
        .bind(vj_bis + chrono::Duration::days(1))
        .bind(NaiveDate::from_ymd_opt(jahr, 12, 31).expect("date"))
        .fetch_all(ctx.db())
        .await?
        .into_iter()
        .collect();
    }
    let plan = decuma_buchhaltung::journal::plan(ctx, betrieb, vj_bis + chrono::Duration::days(1), false)
        .await
        .ok();
    let kr = plan
        .as_ref()
        .map_or(decuma_buchhaltung::regeln::KONTENRAHMEN.to_string(), |p| {
            p.version.kennung.clone()
        });
    // Zeile 17 (kb koerperschaftsteuer-erklaerung.md, "Stichtag der Zeilen 17 bis 20"; BMF vom
    // 04.06.2003 Rn. 15): the Eigenkapital at the end of the previous year, its result included, from
    // the same balances; none in the first Wirtschaftsjahr (no previous year, no Saldenvortrag).
    let eigenkapital = plan.as_ref().filter(|_| !vorjahr.is_empty()).map(|p| {
        eigenkapital_vorjahr(
            vorjahr
                .iter()
                .map(|(n, s)| (p.konten.get(n.as_str()).and_then(|k| k.position.as_deref()), *s)),
        )
    });
    let (nennkapital, einlagen_offen) = nennkapital(&kr, &|n| vorjahr.get(n).copied().unwrap_or_default());
    // A Leistung of the year: a distribution recorded or resolved that flowed out in it (the payout
    // day, else the day after the resolution; decuma-verwaltung ausschuettung::zufluss).
    let leistungen: bool = sqlx::query_scalar(
        "select exists(select 1 from ausschuettung where zufluss between make_date($1, 1, 1) and make_date($1, 12, 31))
             or exists(select 1 from ausschuettung_beschluss
          where coalesce((angaben->>'auszahlungstag')::date, beschluss_am + 1) between make_date($1, 1, 1) and make_date($1, 12, 31))",
    )
    .bind(jahr)
    .fetch_one(ctx.db())
    .await?;
    Ok(KstZusatz {
        einlagen_kapitalruecklage,
        nebenleistungen: betrag(a, "nebenleistungen"),
        leistung_erstes_jahr: eigenkapital.is_none() && leistungen,
        eigenkapital,
        nennkapital: Some(nennkapital).filter(|n| !n.is_zero()),
        einlagen_offen,
        einlagekonto: betrag(a, "einlagekonto"),
        einlagen_geleistet: a.get("einlagen_paid_by_year_end").and_then(Value::as_bool),
        einlagekonto_offen: leistungen,
    })
}

fn zusatzzeile(k: &str, herkunft: &str, b: Betrag, sp: decuma_commands::Sprache) -> crate::jahr_meldung::Zeile {
    crate::jahr_meldung::Zeile {
        herkunft: herkunft.into(),
        ..rechenzeile(k, b, sp)
    }
}

/// The values the Körperschaftsteuer forms ask that are no step of the scheme (kb
/// koerperschaftsteuer-erklaerung.md, "Zeilen für die Übertragung", table "Eingangsgrößen und
/// Angaben"): Nebenleistungen (Anlage GK 88), the loss carried forward and the waived carry-back
/// (Anlage Verluste 11, 20), turnover and wages (Anlage Z 10), Eigenkapital, Nennkapital and the
/// Einlagekonto (Anlage KSt 1 F 17, 18, 42, 152). The end of the Einlagekonto only without a
/// Leistung or verdeckte Gewinnausschüttung in the year (a Leistung reduces it only above the
/// ausschüttbarer Gewinn, § 27 Abs. 1 Satz 3 KStG, not computed here): the start plus the Einlagen of
/// the year (Zeilen 91 and 95).
pub fn kst_zusatzzeilen(x: &Eingaben, z: &KstZusatz, sp: decuma_commands::Sprache) -> Vec<crate::jahr_meldung::Zeile> {
    let mut v = vec![];
    if let Some(n) = z.nebenleistungen.filter(|n| !n.is_zero()) {
        v.push(zusatzzeile("nebenleistungen", "angabe", n, sp));
    }
    if let Some(n) = x.verlustvortrag.filter(|n| !n.is_zero()) {
        v.push(zusatzzeile("verlustvortrag", "angabe", n, sp));
    }
    if x.verzicht_ruecktrag {
        v.push(zusatzzeile("verzicht_ruecktrag", "angabe", Betrag::ZERO, sp));
    }
    if !x.zuwendungen.is_zero() {
        v.push(zusatzzeile(
            "umsaetze_und_loehne",
            "berechnet",
            x.umsaetze + x.loehne,
            sp,
        ));
    }
    for (k, w) in [("eigenkapital", z.eigenkapital), ("nennkapital", z.nennkapital)] {
        if let Some(w) = w {
            v.push(zusatzzeile(k, "berechnet", w, sp));
        }
    }
    // Zeilen 19 and 20 (§ 27 Abs. 1 Satz 5 KStG): the positive Einlagekonto at the end of the previous
    // year and the ausschüttbarer Gewinn, never negative; not in the first Wirtschaftsjahr.
    if let (Some(ek), Some(start)) = (z.eigenkapital, z.einlagekonto) {
        let start = start.max(Betrag::ZERO);
        v.push(zusatzzeile("einlagekonto_vorjahr", "angabe", start, sp));
        let gewinn = (ek - z.nennkapital.unwrap_or_default() - start).max(Betrag::ZERO);
        v.push(zusatzzeile("ausschuettbarer_gewinn", "rechenschritt", gewinn, sp));
    }
    if let Some(start) = z.einlagekonto {
        v.push(zusatzzeile("einlagekonto", "angabe", start, sp));
        let einlagen = match (x.einlagen.is_zero(), z.einlagen_geleistet) {
            (true, _) | (false, Some(false)) => Some(Betrag::ZERO),
            (false, Some(true)) => Some(x.einlagen),
            (false, None) => None,
        };
        if let Some(e) = einlagen.filter(|_| !z.einlagekonto_offen && x.vga.is_zero() && !z.leistung_erstes_jahr) {
            v.push(zusatzzeile(
                "einlagekonto_endbestand",
                "rechenschritt",
                start + e + z.einlagen_kapitalruecklage,
                sp,
            ));
        }
    }
    v
}

/// The values GewSt 1 A asks that are no step of the scheme (kb gewerbesteuer-erklaerung.md,
/// "Vordrucke 2025"): the Entgelte für Schulden in full (Zeile 50), the rents of § 8 Nr. 1 Buchst. d
/// and e (shown without a line: Zeilen 53 and 55 are open), the donations and turnover and wages
/// (Zeilen 92d, 94), the trade loss and the donations carried forward from the last notice (Zeilen 148,
/// 150).
pub fn gew_zusatzzeilen(x: &GewEingaben, sp: decuma_commands::Sprache) -> Vec<crate::jahr_meldung::Zeile> {
    let f = &x.finanzierungsentgelte;
    let mut v = vec![];
    for (k, w) in [
        ("entgelte_fuer_schulden", f.zinsen),
        ("miete_bewegliche_wirtschaftsgueter", f.miete_beweglich),
        ("miete_unbewegliche_wirtschaftsgueter", f.miete_unbeweglich),
    ] {
        if !w.is_zero() {
            v.push(zusatzzeile(k, "berechnet", w, sp));
        }
    }
    if !x.zuwendungen.is_zero() {
        v.push(zusatzzeile("zuwendungen", "berechnet", x.zuwendungen, sp));
        v.push(zusatzzeile(
            "umsaetze_und_loehne",
            "berechnet",
            x.umsaetze + x.loehne,
            sp,
        ));
    }
    if let Some(n) = x.fehlbetrag.filter(|n| !n.is_zero()) {
        v.push(zusatzzeile("fehlbetrag_vorjahr", "angabe", n, sp));
    }
    if !x.zuwendungsvortrag.is_zero() {
        v.push(zusatzzeile("zuwendungsvortrag", "angabe", x.zuwendungsvortrag, sp));
    }
    v
}

/// The Konten of the steuerliche Nebenleistungen in a Kontenrahmen (kb koerperschaftsteuer-
/// erklaerung.md, "Steuerliche Nebenleistungen: Konten und Anlage GK Zeile 88", Kontenrahmenlisten
/// 2026, rule data kontenrahmen Nachtrag skr03_nachtrag_7 / skr04_nachtrag_6): [non-deductible (to
/// Körperschaftsteuer, Solidaritätszuschlag, Kapitalertragsteuer, Gewerbesteuer), refunded
/// Nachzahlungszinsen (credit, they reduce Zeile 88), deductible Säumniszuschläge (no Entgelte für
/// Schulden, GewSt 1 A Zeile 50)]. The deductible interest of §§ 233a to 237 AO (2107, 2111 / 7305,
/// 7311) counts in Zeile 50 like any interest; Erstattungszinsen and Verspätungszuschläge have no line.
pub fn nebenleistungen_konten(kontenrahmen: &str) -> [&'static [&'static str]; 3] {
    match kontenrahmen {
        "skr03" => [&["2102", "2104", "2105", "2108", "4397"], &["2653", "2658"], &["2103"]],
        _ => [&["6437", "7302", "7304", "7306", "7308"], &["7106", "7107"], &["7303"]],
    }
}

/// GewSt 1 A Zeile 50 from the balances (debit positive): the Konten of Zinsen und ähnliche
/// Aufwendungen (GuV 13) without the non-deductible Nebenleistungen and the deductible
/// Säumniszuschläge; and those Säumniszuschläge (`GewEingaben::saeumniszuschlaege`).
pub fn zinsen_und_saeumniszuschlaege(
    kontenrahmen: &str,
    salden: &BTreeMap<String, Betrag>,
    position: &dyn Fn(&str) -> Option<String>,
) -> (Betrag, Betrag) {
    let [nicht_abziehbar, _, saeumnis] = nebenleistungen_konten(kontenrahmen);
    let zinsen = salden
        .iter()
        .filter(|(n, _)| position(n).as_deref() == Some("guv.13"))
        .filter(|(n, _)| !nicht_abziehbar.contains(&n.as_str()) && !saeumnis.contains(&n.as_str()))
        .map(|(_, s)| *s)
        .sum();
    let saldo = |n: &str| salden.get(n).copied().unwrap_or_default();
    (zinsen, saeumnis.iter().map(|n| saldo(n)).sum())
}

/// Anlage KSt 1 F Zeile 17 (kb koerperschaftsteuer-erklaerung.md, "Stichtag der Zeilen 17 bis 20"):
/// the Eigenkapital at the end of the previous year, its result included, from the balances of that
/// year or the Saldenvortrag of this one (debit positive, by the position of each Konto).
pub fn eigenkapital_vorjahr<'a>(salden: impl IntoIterator<Item = (Option<&'a str>, Betrag)>) -> Betrag {
    -salden
        .into_iter()
        .filter(|(p, _)| p.is_some_and(|x| x == "passiva.A" || x.starts_with("passiva.A.") || x.starts_with("guv.")))
        .map(|(_, s)| s)
        .sum::<Betrag>()
}

/// Anlage GK Zeile 88 from the balances (debit positive): the non-deductible Nebenleistungen after
/// the refunded Nachzahlungszinsen (R 10.1 Abs. 2 Satz 3 KStR 2022); negative when the refunds are
/// higher (then the line is asked, `formular`).
pub fn nebenleistungen(kontenrahmen: &str, saldo: &dyn Fn(&str) -> Betrag) -> Betrag {
    let [nicht_abziehbar, erstattet, _] = nebenleistungen_konten(kontenrahmen);
    nicht_abziehbar.iter().chain(erstattet).map(|n| saldo(n)).sum()
}

/// Anlage KSt 1 F Zeile 18 (kb koerperschaftsteuer-erklaerung.md, "Nennkapital in Anlage KSt 1 F
/// Zeile 18 bei ausstehenden Einlagen"; BMF vom 04.06.2003, Rn. 19 and 20) from the balances (debit
/// positive) at the end of the previous year: the nominal gezeichnetes Kapital (SKR04 2900, SKR03
/// 0800) less the nominal amount of eigene Anteile (2909, 0819), without deducting outstanding
/// Einlagen; and the uncalled Einlagen deducted openly (2910, 0820 to 0829), which make Zeile 17 a
/// Rückfrage (ja-steuer-049).
pub fn nennkapital(kontenrahmen: &str, saldo: &dyn Fn(&str) -> Betrag) -> (Betrag, Betrag) {
    let (gezeichnet, eigene, offen): (&str, &str, Vec<String>) = match kontenrahmen {
        "skr03" => ("0800", "0819", (820..=829).map(|n| format!("{n:04}")).collect()),
        _ => ("2900", "2909", vec!["2910".into()]),
    };
    (-saldo(gezeichnet) - saldo(eigene), offen.iter().map(|n| saldo(n)).sum())
}

/// The Konten of Anlage KSt 1 F Zeile 95 in a Kontenrahmen: the Kapitalrücklage whose credits
/// count, and the Nachschusskapital, credited when the Nachschuss is called in, whose payment the
/// books do not show (kb koerperschaftsteuer-erklaerung.md, "Konten der Zeile 95"; § 27 Abs. 1
/// Satz 1 KStG, § 42 Abs. 2 GmbHG). The gezeichnetes Kapital never counts.
pub fn zeile_95_konten(kontenrahmen: &str) -> (&'static [&'static str], &'static str) {
    match kontenrahmen {
        "skr03" => (&["0840", "0841", "0842", "0843", "0844"], "0845"),
        _ => (&["2920", "2925", "2926", "2927", "2928"], "2929"),
    }
}

/// Zeile 95 from the credits of the year per Konto (without the Saldenvortrag): the sum on the
/// Kapitalrücklage, and the sum on the Nachschusskapital, which makes it a Rückfrage (ja-steuer-041/042).
pub fn zeile_95(kontenrahmen: &str, gutschriften: &[(String, Betrag)]) -> (Betrag, Betrag) {
    let (zaehlt, nachschuss) = zeile_95_konten(kontenrahmen);
    let summe = |f: &dyn Fn(&str) -> bool| gutschriften.iter().filter(|(k, _)| f(k)).map(|(_, b)| *b).sum();
    (summe(&|k| zaehlt.contains(&k)), summe(&|k| k == nachschuss))
}

/// The part of the Nachschuss credited in the year that counts in Zeile 95: none credited, nothing;
/// else the amount the Angabe `nachschuss` states as paid in the year, between zero and the credit.
/// Without it, or with an amount outside that range, `None`: the Rückfrage stays.
pub fn nachschuss_gezahlt(gutgeschrieben: Betrag, angabe: Option<&Value>) -> Option<Betrag> {
    if gutgeschrieben.is_zero() {
        return Some(Betrag::ZERO);
    }
    let g: Betrag = angabe?.as_str()?.parse().ok()?;
    (g >= Betrag::ZERO && g <= gutgeschrieben).then_some(g)
}

/// The credits of the year on the Konten of Zeile 95, without the Saldenvortrag (`zeile_95`).
async fn einlagen_kapitalruecklage(ctx: &mut Ctx, jahr: i32) -> Result<(Betrag, Betrag), Error> {
    let betrieb = decuma_buchhaltung::betrieb(ctx, None).await?;
    let (von, bis) = (
        NaiveDate::from_ymd_opt(jahr, 1, 1).expect("date"),
        NaiveDate::from_ymd_opt(jahr, 12, 31).expect("date"),
    );
    let Ok(plan) = decuma_buchhaltung::journal::plan(ctx, betrieb, bis, false).await else {
        return Ok((Betrag::ZERO, Betrag::ZERO));
    };
    let kr = plan.version.kennung.clone();
    let (zaehlt, nachschuss) = zeile_95_konten(&kr);
    let konten: Vec<&str> = zaehlt.iter().copied().chain([nachschuss]).collect();
    let gutschriften: Vec<(String, Betrag)> = sqlx::query_as(
        "select l.konto, sum(l.betrag)
           from buchungszeile l join buchung b on b.id = l.buchung_id
          where b.betrieb_id = $1 and b.datum between $2 and $3 and l.konto = any($4) and l.seite = 'haben'
            and not coalesce(b.erfassung ? 'saldenvortrag', false)
          group by l.konto",
    )
    .bind(betrieb)
    .bind(von)
    .bind(bis)
    .bind(konten)
    .fetch_all(ctx.db())
    .await?;
    Ok(zeile_95(&kr, &gutschriften))
}

/// What the lines of the official forms depend on besides the values of the scheme (kb
/// koerperschaftsteuer-erklaerung.md, "Zeilen für die Übertragung (Eingabeblatt)").
#[derive(Clone, Debug, Default)]
pub struct Blattangaben {
    /// Credited Kapitalertragsteuer: Anlage GK Zeile 82 also asks the credited Solidaritätszuschlag on
    /// it, so the booked one is not its value and has no line (case ja-steuer-040).
    pub kapitalertragsteuer_angerechnet: bool,
    /// The Nebenleistungen in the booked taxes; None: not stated. They belong in Anlage GK 88; the
    /// scheme holds them in the lines of the taxes, so Zeilen 81 and 84 are shown only for a year
    /// stated without any.
    pub nebenleistungen: Option<Betrag>,
    /// The year an Investitionsabzugsbetrag added back was deducted (Anlage GK 70 to 72).
    pub investitionsabzug_jahr: Option<i64>,
    /// Whether the Einlagen were paid by the end of the year (Anlage GK 93 or 94).
    pub einlagen_geleistet: Option<bool>,
    /// The Steuerbilanz differs: the Eigenkapital of the books is not the one of KSt 1 F Zeile 17.
    pub steuerbilanz_abweichend: bool,
    /// Uncalled Einlagen are deducted openly from the gezeichnetes Kapital: whether Zeile 17 takes the
    /// Eigenkapital before or after is open (ja-steuer-049), so it has no line.
    pub einlagen_offen_abgesetzt: bool,
}

/// Sets on every row the lines of the official forms it fills, from the entries of the rule data
/// `abschluss` `formularzeilen` (with its Nachträge) of the return `art` (kst, gewst): an entry
/// `<art>.<row>` and every `<art>.<row>/<further>`; a row whose line an Angabe chooses takes the
/// variant `<row>/<variant>`. A "Davon ab" line (`davon_ab`) takes the amount without the minus sign
/// of the scheme. A zero amount fills no line (the waived carry-back is the entry 0). Returns the
/// Angaben whose answer is missing for a line (each a Rückfrage; D-262).
pub fn formular(
    eintraege: &[Value],
    art: &str,
    zeilen: &mut [crate::jahr_meldung::Zeile],
    a: &Blattangaben,
) -> Vec<&'static str> {
    let mut offen: Vec<&'static str> = vec![];
    let mut fragen = |k: &'static str| {
        if !offen.contains(&k) {
            offen.push(k);
        }
    };
    // Anlage GK Zeile 88 takes the Nebenleistungen on their own Konten and those stated in the booked
    // taxes together; a negative balance is asked, no line (ja-steuer-048).
    let neben = |k: &str| art == "kst" && matches!(k, "nebenleistungen" | "nebenleistungen_konten");
    let neben_negativ = zeilen
        .iter()
        .filter(|z| neben(&z.schluessel))
        .filter_map(|z| z.wert)
        .sum::<Betrag>()
        < Betrag::ZERO;
    for z in zeilen.iter_mut() {
        z.formular = vec![];
        z.formularzeile = None;
        let Some(wert) = z.wert.filter(|w| !w.is_zero() || z.schluessel == "verzicht_ruecktrag") else {
            continue;
        };
        let k = z.schluessel.as_str();
        let schluessel = match (art, k) {
            ("kst", "solidaritaetszuschlag") if a.kapitalertragsteuer_angerechnet => None,
            ("kst", "koerperschaftsteuer" | "gewerbesteuer") => match a.nebenleistungen {
                Some(n) if n.is_zero() => Some(k.to_string()),
                Some(_) => None,
                None => {
                    fragen("nebenleistungen");
                    None
                }
            },
            ("kst", "investitionsabzug_added_back") => match a.investitionsabzug_jahr {
                Some(j) => Some(format!("{k}/{j}")),
                None => {
                    fragen("investitionsabzug_added_back_year");
                    None
                }
            },
            ("kst", "einlagen") => match a.einlagen_geleistet {
                Some(true) => Some("einlagen/paid".into()),
                Some(false) => Some("einlagen/not_paid".into()),
                None => {
                    fragen("einlagen_paid_by_year_end");
                    None
                }
            },
            ("kst", "eigenkapital" | "ausschuettbarer_gewinn")
                if a.steuerbilanz_abweichend || a.einlagen_offen_abgesetzt =>
            {
                None
            }
            ("kst", "nebenleistungen" | "nebenleistungen_konten") if neben_negativ => {
                fragen("nebenleistungen_negativ");
                None
            }
            ("kst", "nebenleistungen_konten") => Some("nebenleistungen".into()),
            _ => Some(k.to_string()),
        };
        let Some(s) = schluessel.map(|s| format!("{art}.{s}")) else {
            continue;
        };
        z.formular = eintraege
            .iter()
            .filter_map(|e| {
                let n = e["schluessel"].as_str()?;
                if n != s && !n.strip_prefix(s.as_str()).is_some_and(|r| r.starts_with('/')) {
                    return None;
                }
                let zeile = e["zeile"]
                    .as_i64()
                    .map(|n| n.to_string())
                    .or(e["zeile"].as_str().map(str::to_owned))?;
                let w = if e["davon_ab"].as_bool() == Some(true) {
                    -wert
                } else {
                    wert
                };
                Some((format!("{}, Zeile {zeile}", e["vordruck"].as_str()?), w))
            })
            .collect();
        if !z.formular.is_empty() {
            z.formularzeile = Some(z.formular.iter().map(|f| f.0.as_str()).collect::<Vec<_>>().join("; "));
        }
    }
    offen
}

#[cfg(test)]
mod tests {
    use super::*;

    /// KSt 1 F Zeile 152: the start plus the Einlagen of the year (Zeilen 91 and 95) without a
    /// Leistung; none while a Leistung or the payment of an Einlage is open (§ 27 Abs. 1 KStG).
    #[test]
    fn einlagekonto_endbestand_only_without_a_leistung() {
        let d = |s: &str| s.parse::<Betrag>().unwrap();
        let ende = |x: &Eingaben, z: &KstZusatz| {
            kst_zusatzzeilen(x, z, decuma_commands::Sprache::De)
                .into_iter()
                .find(|r| r.schluessel == "einlagekonto_endbestand")
                .and_then(|r| r.wert)
        };
        let x = Eingaben {
            einlagen: d("5000.00"),
            ..Default::default()
        };
        let z = KstZusatz {
            einlagen_kapitalruecklage: d("10000.00"),
            einlagekonto: Some(d("20000.00")),
            einlagen_geleistet: Some(true),
            ..Default::default()
        };
        assert_eq!(ende(&x, &z), Some(d("35000.00")));
        assert_eq!(
            ende(
                &x,
                &KstZusatz {
                    einlagen_geleistet: Some(false),
                    ..z.clone()
                }
            ),
            Some(d("30000.00"))
        );
        assert_eq!(
            ende(
                &x,
                &KstZusatz {
                    einlagen_geleistet: None,
                    ..z.clone()
                }
            ),
            None
        );
        assert_eq!(
            ende(
                &x,
                &KstZusatz {
                    einlagekonto_offen: true,
                    ..z
                }
            ),
            None
        );
    }

    /// The answer path of the Rückfrage `nachschuss` (ja-steuer-042): the paid part counts in
    /// Zeile 95; no answer, or one outside zero to the credit, keeps the Rückfrage.
    #[test]
    fn the_paid_part_of_a_nachschuss_counts_once_answered() {
        let b = |x: &str| x.parse::<Betrag>().unwrap();
        assert_eq!(nachschuss_gezahlt(Betrag::ZERO, None), Some(Betrag::ZERO));
        assert_eq!(nachschuss_gezahlt(b("3000.00"), None), None);
        assert_eq!(
            nachschuss_gezahlt(b("3000.00"), Some(&json!("1000.00"))),
            Some(b("1000.00"))
        );
        assert_eq!(
            nachschuss_gezahlt(b("3000.00"), Some(&json!("0.00"))),
            Some(Betrag::ZERO)
        );
        assert_eq!(nachschuss_gezahlt(b("3000.00"), Some(&json!("3000.01"))), None);
        assert_eq!(nachschuss_gezahlt(b("3000.00"), Some(&json!("-1.00"))), None);
        assert_eq!(nachschuss_gezahlt(b("3000.00"), Some(&json!(true))), None);
    }
}
