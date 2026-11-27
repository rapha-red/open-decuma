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
                "investitionsabzug",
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
    const DESCRIPTION: &'static str = "Records an Angabe of a yearly return, a fact only the Mandant knows (loss carried forward from the last notice, Hebesatz, shareholdings, donations), with its reason and optionally the Beleg it comes from. Insert-only; part of the Meldungsstand, so a change voids a Freigabe. A computed line is refused; the amount on the flag of a verdeckte Gewinnausschüttung is accepted from a person or an API-Schlüssel only.";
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
                    .is_some_and(|k| k.parse::<Uuid>().is_ok()));
        if !erlaubt.contains(&p.zeile.as_str()) && !euer {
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
        let betrag = |w: &Value| w.as_str().is_some_and(|x| x.parse::<Betrag>().is_ok());
        if matches!(
            p.zeile.as_str(),
            "kapitalanpassung"
                | "betriebsvermoegen_vorjahr"
                | "nachschuss"
                | "gesamtbetrag_second_prior_year"
                | "ruecktrag_second_prior_year"
        ) && !betrag(&p.wert)
        {
            return Err(Error::new(Code::Validation, "state an amount").de("Gib einen Betrag an."));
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
    let rows: Vec<(String, Value)> = sqlx::query_as(
        "select distinct on (zeile) zeile, wert from meldung_angabe where meldungsart = $1 and jahr = $2
          order by zeile, erfasst_am desc, id desc",
    )
    .bind(art)
    .bind(jahr)
    .fetch_all(ctx.db())
    .await?;
    Ok(rows.into_iter().collect())
}

fn betrag(a: &BTreeMap<String, Value>, k: &str) -> Option<Betrag> {
    a.get(k)?.as_str()?.parse().ok()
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
    const DESCRIPTION: &'static str = "The Körperschaftsteuer- and Gewerbesteuererklärung of a year as calculation schemes from the stored Jahresabschluss to the tax: every line with its norm and origin (computed from the books, Angabe, flag), the flags with their triggers, the Rückfragen still open, the comparison with the tax expense of the Jahresabschluss and the forms. Before the Jahresabschluss is aufgestellt: wartet_auf_jahresabschluss.";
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
        let partner: Vec<(i64, NaiveDate, String, String, String)> = sqlx::query_as(
            "select b.nummer, b.datum, b.text, g.name, g.beziehung from buchung b
               join buchung_partner p on p.buchung_id = b.id join geschaeftspartner g on g.id = p.geschaeftspartner_id
              where b.betrieb_id = $1 and b.datum between $2 and $3 and g.beziehung is not null order by b.nummer",
        )
        .bind(betrieb)
        .bind(von)
        .bind(bis)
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
        let x = Eingaben {
            jahresueberschuss: jue,
            koerperschaftsteuer: kst_b,
            solidaritaetszuschlag: soli_b,
            gewerbesteuer: gew_b,
            bewirtung,
            geschenke: betrag(&kst_a, "geschenke").unwrap_or_default(),
            aufsichtsrat: betrag(&kst_a, "aufsichtsrat").unwrap_or_default(),
            zuwendungen: betrag(&kst_a, "zuwendungen").unwrap_or_default(),
            umsaetze: -summe_position("guv.1"),
            loehne: summe_position("guv.6.a"),
            beteiligungen: beteiligungen(&kst_a),
            investitionsabzug: betrag(&kst_a, "investitionsabzug").unwrap_or_default(),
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
        let gew = est::gewerbesteuer(
            &GewEingaben {
                gewinn: kst.summe_der_einkuenfte,
                finanzierungsentgelte: Finanzierungsentgelte {
                    zinsen: summe_position("guv.13"),
                    miete_unbeweglich: k("6310"),
                    ..Default::default()
                },
                rechte_fraglich: k("6837"),
                rechte_einordnung: gew_a.get("rechte_einordnung").and_then(Value::as_bool),
                beteiligungen: x.beteiligungen.clone(),
                grundsteuer: betrag(&gew_a, "grundsteuer").unwrap_or_default(),
                zuwendungen: x.zuwendungen,
                umsaetze: x.umsaetze,
                loehne: x.loehne,
                fehlbetrag: betrag(&gew_a, "fehlbetrag").or(vortrag[1]),
                hebesatz,
                vorauszahlungen: betrag(&gew_a, "vorauszahlungen")
                    .unwrap_or(vz(gew_b, &kn.gewerbesteuer_rueckstellung)),
            },
            &r,
        );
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
        ))
    }
}

fn wartet(jahr: i32) -> Error {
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

fn zeilen(z: &[est::Zeile], sp: decuma_commands::Sprache) -> Vec<crate::jahr_meldung::Zeile> {
    z.iter()
        .map(|z| crate::jahr_meldung::Zeile {
            schluessel: z.schluessel.into(),
            nr: z.nr.map(u32::from),
            formularzeile: None,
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
    let (e, mehrere) = rechnen(ctx, jahr).await?;
    let (Some(kst), Some(gew)) = (&e.koerperschaftsteuer, &e.gewerbesteuer) else {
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
            b.rueckfragen = fragen(&kst.rueckfragen);
            if gezahlt.is_none() {
                b.rueckfragen.push(Frage {
                    schluessel: "nachschuss".into(),
                    frage: frage("nachschuss", sp),
                    norm: "§ 27 Abs. 1 Satz 1 KStG; § 42 Abs. 2 GmbHG".into(),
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
            b.abschluss = gew.abschluss.map(crate::jahr_meldung::zwei);
            b.rueckfragen = fragen(&gew.rueckfragen);
            b.markierungen = marken(&gew.markierungen);
            b.bericht = serde_json::to_value(gew).unwrap_or_default();
            if mehrere {
                b.nicht_unterstuetzt = Some(mehrere_gemeinden());
            }
        }
    }
    // The lines of the official form of the year, where the rule data name them (none for a year
    // without a version).
    if let Some(tag) = NaiveDate::from_ymd_opt(jahr, 12, 31)
        && let Ok(v) = decuma_buchhaltung::regeln::version(ctx, "abschluss", "formularzeilen", tag).await
    {
        let kest = b
            .zeilen
            .iter()
            .any(|z| z.schluessel == "anrechnung_kapitalertragsteuer" && z.wert.is_some_and(|w| !w.is_zero()));
        for z in &mut b.zeilen {
            z.formularzeile = formularzeile(&v.inhalt, art.kurz(), &z.schluessel, kest);
        }
    }
    b.zusatz = json!({ "vordrucke": e.vordrucke });
    Ok(b)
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

/// The line of the official form of scheme line `schluessel` of the return `art` (kst, gewst) in
/// the entries of the rule data `abschluss` `formularzeilen`, as "<Vordruck>, Zeile <n>". In a year
/// with credited Kapitalertragsteuer (`kapitalertragsteuer_angerechnet`) Anlage GK Zeile 82 also asks
/// for the credited Solidaritätszuschlag on it, so the booked one is not its value and the
/// Solidaritätszuschlag shows no line (kb koerperschaftsteuer-erklaerung.md, "Zeilen für die
/// Übertragung", Zeile 82 und Kapitalertragsteuer; case ja-steuer-040).
pub fn formularzeile(
    eintraege: &[Value],
    art: &str,
    schluessel: &str,
    kapitalertragsteuer_angerechnet: bool,
) -> Option<String> {
    if kapitalertragsteuer_angerechnet && art == "kst" && schluessel == "solidaritaetszuschlag" {
        return None;
    }
    let e = eintraege
        .iter()
        .find(|e| e["schluessel"] == format!("{art}.{schluessel}"))?;
    Some(format!("{}, Zeile {}", e["vordruck"].as_str()?, e["zeile"].as_i64()?))
}

#[cfg(test)]
mod tests {
    use super::*;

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
