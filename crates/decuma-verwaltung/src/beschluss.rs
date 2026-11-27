//! The Gewinnausschüttung before its Buchungen (Verwaltung 1, block 6; kb
//! verwaltung/gewinnausschuettung-gmbh.md): `distribution.available` reads what may be distributed
//! from the books of the year and runs the checks before the resolution; `distribution.resolve`
//! checks the amount again, then prepares the Gesellschafterbeschluss from the template of the kb
//! (a sole Gesellschafter: the record to be signed, § 48 Abs. 3 GmbHG; several: the resolution);
//! `distribution.record_signed` records the day and the signed document, which becomes the Beleg
//! of every Buchung of `distribution.post`. The Feststellung stays the year-end's record.

use chrono::NaiveDate;
use decuma_abschluss::befehle as ja;
use decuma_abschluss::groesse::Klasse;
use decuma_commands::{Code, Command, Ctx, Error, Freigabeklasse, Kind, Sprache};
use decuma_core::{Betrag, Uuid};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::ausschuettung::{self as a, Grundlagen};
use crate::ausschuettungen::Gesellschafter;
use crate::zahlung::Werte;
use crate::{conflict, internal, validation};

async fn werte(ctx: &mut Ctx, tag: NaiveDate) -> Result<Werte, Error> {
    let v: Option<Value> = sqlx::query_scalar(
        "select inhalt from regelwerk_version where art = 'verwaltung' and kennung = 'ausschuettung' and gueltig_ab <= $1
          order by gueltig_ab desc limit 1",
    )
    .bind(tag)
    .fetch_optional(ctx.db())
    .await?;
    v.map(|v| Werte::aus(&v)).ok_or_else(|| {
        validation(
            "no rule data of the distribution are loaded",
            "Für diesen Tag sind keine Regeldaten der Ausschüttung geladen.",
        )
    })
}

/// The value of a position in a tree of the Jahresabschluss.
fn knoten(baum: &Value, position: &str) -> Option<Betrag> {
    for n in baum.as_array()? {
        if n["position"] == position {
            return n["wert"].as_str().and_then(|s| s.parse().ok());
        }
        if let Some(b) = knoten(&n["kinder"], position) {
            return Some(b);
        }
    }
    None
}

#[derive(Clone, Serialize, schemars::JsonSchema)]
pub struct Rahmen {
    pub geschaeftsjahr: i32,
    pub abschlussstichtag: NaiveDate,
    pub bilanzsumme: Betrag,
    pub jahresueberschuss: Betrag,
    pub gewinnvortrag: Betrag,
    pub verlustvortrag: Betrag,
    pub eigenkapital: Betrag,
    pub stammkapital: Betrag,
    /// The statutory reserve of a UG (§ 5a Abs. 3 GmbHG) posted for the year; it is not distributable. Zero
    /// for a GmbH and for a UG year without one.
    pub einstellung_gesetzliche_ruecklage: Betrag,
    /// Jahresüberschuss plus Gewinnvortrag less Verlustvortrag (§ 29 Abs. 1 GmbHG), less the reserve of a UG.
    #[serde(rename = "available")]
    pub verfuegbar: Betrag,
    /// The planned amount, if given, with its checks.
    #[serde(rename = "amount")]
    pub betrag: Option<Betrag>,
    pub eigenkapital_danach: Option<Betrag>,
    /// The last day of the resolution (§ 42a Abs. 2 GmbHG).
    pub frist_des_beschlusses: NaiveDate,
    pub festgestellt_am: Option<NaiveDate>,
    /// The bank balance today, beside the taxes of the payment plan still open: the person's check.
    pub bankguthaben: Betrag,
    pub steuern_offen: Betrag,
    /// What the books cannot tell; each depends on your case.
    #[serde(rename = "questions")]
    pub fragen: Vec<String>,
    #[serde(rename = "next_step")]
    pub naechster_schritt: String,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RahmenPayload {
    /// The business year whose result is distributed.
    pub geschaeftsjahr: i32,
    #[serde(default)]
    #[serde(rename = "amount")]
    pub betrag: Option<Betrag>,
    /// The steuerliches Einlagekonto (§ 27 KStG) as the person knows it; 0 when none.
    #[serde(default)]
    pub steuerliches_einlagekonto: Option<Betrag>,
}

pub async fn rahmen(ctx: &mut Ctx, p: &RahmenPayload) -> Result<Rahmen, Error> {
    let j = ja::jahr_laden(ctx, p.geschaeftsjahr, true).await?;
    let (x, v, _) = ja::werte(ctx, &j, false, Some(decuma_auswertung::Form::Klein)).await?;
    let st = ja::stand(ctx, p.geschaeftsjahr).await?;
    let w = werte(ctx, j.stichtag).await?;
    // A UG (haftungsbeschränkt): the quarter of the year (§ 5a Abs. 3 GmbHG) is posted with the closing
    // entries and is not distributable; the Bilanzgewinn is what remains (§ 29 Abs. 1 GmbHG). The year
    // without a reserve (base zero or below) is a year like that of a GmbH.
    let ug_eintrag = v.iter().find(|e| e.schluessel == "ug_ruecklage");
    if ug_eintrag.is_some_and(|e| e.zustand != "gebucht") {
        return Err(conflict(
            "the statutory reserve of the year is not posted yet; it comes first, because it may not be distributed",
            "Die gesetzliche Rücklage des Jahres ist noch nicht gebucht. Sie kommt zuerst, weil sie nicht ausgeschüttet werden darf.",
            "Post the closing entries of the year, then check the amount again.",
            "Abschlussbuchungen des Jahres in der Arbeitsmappe buchen",
        ));
    }
    let einstellung = ug_eintrag
        .and_then(|e| e.zeilen.iter().find(|l| l.seite == "soll"))
        .map_or(Betrag::ZERO, |l| l.betrag);
    let vortrag = if einstellung > Betrag::ZERO {
        knoten(&x.passiva, "passiva.A.VI").unwrap_or_default() + einstellung - x.jahresergebnis
    } else {
        knoten(&x.passiva, "passiva.A.IV").unwrap_or_default()
    };
    let g = Grundlagen {
        jahresueberschuss: x.jahresergebnis,
        gewinnvortrag: vortrag.max(Betrag::ZERO),
        verlustvortrag: (-vortrag).max(Betrag::ZERO),
        einstellung_ug: einstellung,
        eigenkapital: knoten(&x.passiva, "passiva.A").unwrap_or_default(),
        stammkapital: knoten(&x.passiva, "passiva.A.I").unwrap_or_default(),
        steuerliches_einlagekonto: p.steuerliches_einlagekonto.unwrap_or_default(),
        geschaeftsjahr: p.geschaeftsjahr,
        klein: x.groessenklasse.klasse.is_some_and(|k| k <= Klasse::Klein),
    };
    // The checks before the resolution: refused above what may be distributed or into the
    // Stammkapital, and with an Einlagekonto in use.
    let r = a::rahmen(&w, &g, p.betrag.unwrap_or_default())?;
    let sp = ctx.sprache;
    let festgestellt_am = st.as_ref().and_then(|s| s.festgestellt_am);
    if festgestellt_am.is_none() {
        ctx.warn(
            "closing_not_festgestellt",
            "The year is not adopted yet: the figures are those of the books as they stand.",
            "Das Jahr ist noch nicht festgestellt: Die Zahlen sind die der Bücher, wie sie stehen.",
        );
    }
    // From the latest Saldenvortrag on: the opening values carry what lies before them.
    let betrieb = decuma_buchhaltung::betrieb(ctx, None).await?;
    let ab = decuma_buchhaltung::journal::eroeffnung(ctx, betrieb, Some(ctx.heute())).await?;
    let bankguthaben: Betrag = sqlx::query_scalar(
        "select coalesce(sum(case when l.seite = 'soll' then l.betrag else -l.betrag end), 0)
           from buchungszeile l join buchung b on b.id = l.buchung_id
          where l.konto in (select konto from bankkonto) and b.datum <= $1 and ($2::date is null or b.datum >= $2)",
    )
    .bind(ctx.heute())
    .bind(ab)
    .fetch_one(ctx.db())
    .await?;
    let heute = ctx.heute();
    let steuern_offen = crate::zahlungsplan::offen_summe(ctx, chrono::Datelike::year(&heute)).await?;
    let mut fragen = vec![];
    if x.groessenklasse.klasse.is_none() {
        fragen.push(
            sp.pick(
                "The size class is open in the Jahresabschluss: until it is answered the earlier deadline of a larger company is shown.",
                "Die Größenklasse ist im Jahresabschluss noch offen: bis dahin steht die frühere Frist einer größeren Gesellschaft.",
            )
            .to_string(),
        );
    }
    let fehlbetrag = x.jahresergebnis < Betrag::ZERO;
    if fehlbetrag {
        fragen.push(
            sp.pick(
                "The year closes with a Jahresfehlbetrag: no distribution is proposed. Whether an older Gewinnvortrag may be distributed depends on your case.",
                "Das Jahr schließt mit einem Jahresfehlbetrag: Decuma schlägt keine Ausschüttung vor. Ob aus einem älteren Gewinnvortrag ausgeschüttet werden darf, hängt von deinem Fall ab.",
            )
            .to_string(),
        );
    }
    fragen.extend([
        sp.pick(
            "The steuerliches Einlagekonto and amounts barred from distribution (§ 268 Abs. 8 HGB): depends on your case.",
            "Steuerliches Einlagekonto und gesperrte Beträge (§ 268 Abs. 8 HGB): hängt von deinem Fall ab.",
        )
        .to_string(),
        sp.pick(
            "Liquidity: compare the bank balance with the taxes still due.",
            "Liquidität: vergleiche das Bankguthaben mit den Steuern, die noch fällig werden.",
        )
        .to_string(),
    ]);
    Ok(Rahmen {
        geschaeftsjahr: p.geschaeftsjahr,
        abschlussstichtag: j.stichtag,
        bilanzsumme: x.bilanzsumme,
        jahresueberschuss: g.jahresueberschuss,
        gewinnvortrag: g.gewinnvortrag,
        verlustvortrag: g.verlustvortrag,
        eigenkapital: g.eigenkapital,
        stammkapital: g.stammkapital,
        einstellung_gesetzliche_ruecklage: einstellung,
        verfuegbar: r.verfuegbar,
        betrag: p.betrag,
        eigenkapital_danach: p.betrag.map(|_| r.eigenkapital_danach),
        frist_des_beschlusses: r.frist_des_beschlusses,
        festgestellt_am,
        bankguthaben,
        steuern_offen,
        fragen,
        naechster_schritt: if fehlbetrag {
            sp.pick(
                "Adopt the year with the Jahresfehlbetrag carried forward (Feststellungsbeschluss).",
                "Feststellungsbeschluss mit Vortrag auf neue Rechnung nehmen",
            )
        } else {
            sp.pick(
                "Prepare the Gesellschafterbeschluss.",
                "Gesellschafterbeschluss vorbereiten",
            )
        }
        .into(),
    })
}

pub struct RahmenLesen;

impl Command for RahmenLesen {
    const NAME: &'static str = "distribution.available";
    const DESCRIPTION: &'static str = "What may be distributed from the books of a business year (Jahresüberschuss plus Gewinnvortrag less Verlustvortrag) and the checks before the resolution: the amount covered, the Stammkapital preserved, the last day of the resolution, the bank balance beside the taxes still due. Refuses an amount above what may be distributed or into the Stammkapital. For a UG (haftungsbeschränkt) the statutory reserve posted for the year (§ 5a Abs. 3 GmbHG) is not distributable and shown apart; while it is not posted the query is refused with the next step.";
    const KIND: Kind = Kind::Query;
    type Payload = RahmenPayload;
    type Output = Rahmen;
    async fn handle(p: RahmenPayload, ctx: &mut Ctx) -> Result<Rahmen, Error> {
        rahmen(ctx, &p).await
    }
}

// ---------- the resolution ----------

#[derive(Clone, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BeschliessenPayload {
    pub geschaeftsjahr: i32,
    pub beschluss_am: NaiveDate,
    #[serde(rename = "amount")]
    pub betrag: Betrag,
    /// The day of payment; it fixes the day the income counts as received. Without it the day
    /// after the resolution (§ 44 Abs. 2 EStG).
    #[serde(default)]
    pub auszahlungstag: Option<NaiveDate>,
    /// The payees with their shares; empty: the Gesellschafter of the master data on the day of the
    /// resolution (gesellschafter.record) with their Geschäftsanteile.
    #[serde(default)]
    pub gesellschafter: Vec<Gesellschafter>,
    #[serde(default)]
    pub steuerliches_einlagekonto: Option<Betrag>,
}

#[derive(Clone, Serialize, schemars::JsonSchema)]
pub struct Beschluss {
    pub id: Uuid,
    pub geschaeftsjahr: i32,
    pub beschluss_am: NaiveDate,
    #[serde(rename = "amount")]
    pub betrag: Betrag,
    /// The day of payment, or the day after the resolution.
    pub zufluss: NaiveDate,
    pub je_gesellschafter: Vec<(String, Betrag)>,
    /// The Gesellschafterbeschluss as text (print view and "Text kopieren").
    pub text: String,
    /// The signed document: the Beleg of the Buchungen.
    pub beleg_id: Option<Uuid>,
    pub unterschrieben_am: Option<NaiveDate>,
    #[serde(rename = "posted")]
    pub gebucht: bool,
    #[serde(rename = "next_step")]
    pub naechster_schritt: String,
}

fn euro(b: Betrag) -> String {
    Sprache::De.eur(b).trim_end_matches(" €").to_string() + " Euro"
}

/// The Gesellschafterbeschluss in the wording of the kb (synthetic template, "Anwendung").
fn vorlage(firma: &str, p: &BeschliessenPayload, r: &Rahmen, je: &[(String, Betrag)], zufluss: NaiveDate) -> String {
    let tag = |d: NaiveDate| Sprache::De.tag(d);
    let allein = p.gesellschafter.len() == 1;
    let kopf = if allein {
        format!(
            "Gesellschafterbeschluss der {firma} vom {}. Der alleinige Gesellschafter {} beschließt unter Verzicht auf alle Formen und Fristen der Einberufung:",
            tag(p.beschluss_am),
            p.gesellschafter[0].name
        )
    } else {
        format!(
            "Gesellschafterbeschluss der {firma} vom {}. Die Gesellschafter {} beschließen unter Verzicht auf alle Formen und Fristen der Einberufung:",
            tag(p.beschluss_am),
            p.gesellschafter
                .iter()
                .map(|g| g.name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        )
    };
    let mut punkte = vec![];
    if r.festgestellt_am.is_none() {
        punkte.push(format!(
            "Der Jahresabschluss zum {} mit einer Bilanzsumme von {} und einem Jahresüberschuss von {} wird festgestellt.",
            tag(r.abschlussstichtag),
            euro(r.bilanzsumme),
            euro(r.jahresueberschuss)
        ));
    }
    let an = if allein {
        "an den Gesellschafter".to_string()
    } else {
        format!(
            "an die Gesellschafter nach dem Verhältnis ihrer Geschäftsanteile ausgeschüttet ({})",
            je.iter()
                .map(|(n, b)| format!("{n} {}", euro(*b)))
                .collect::<Vec<_>>()
                .join(", ")
        )
    };
    punkte.push(format!(
        "Vom Jahresüberschuss {} zuzüglich Gewinnvortrag, zusammen {}, werden {} {}{}; {} werden auf neue Rechnung vorgetragen.",
        p.geschaeftsjahr,
        euro(r.verfuegbar),
        euro(p.betrag),
        an,
        if allein { " ausgeschüttet" } else { "" },
        euro(r.verfuegbar - p.betrag)
    ));
    punkte.push(format!(
        "Die Ausschüttung ist am {} zur Auszahlung fällig.",
        tag(zufluss)
    ));
    let liste: Vec<String> = punkte
        .iter()
        .enumerate()
        .map(|(i, s)| format!("{}. {s}", i + 1))
        .collect();
    format!("{kopf} {} Unterschrift.", liste.join(" "))
}

pub async fn laden(ctx: &mut Ctx, id: Uuid) -> Result<Beschluss, Error> {
    let row: Option<(i32, NaiveDate, Value, String)> =
        sqlx::query_as("select geschaeftsjahr, beschluss_am, angaben, text from ausschuettung_beschluss where id = $1")
            .bind(id)
            .fetch_optional(ctx.db())
            .await?;
    let (geschaeftsjahr, beschluss_am, angaben, text) =
        row.ok_or_else(|| Error::new(Code::NotFound, "no such resolution").de("Diesen Beschluss gibt es nicht."))?;
    let p: BeschliessenPayload = serde_json::from_value(angaben).map_err(internal)?;
    let unterschrift: Option<(Uuid, NaiveDate)> = sqlx::query_as(
        "select beleg_id, am from ausschuettung_unterschrift where beschluss_id = $1 order by erfasst_am desc limit 1",
    )
    .bind(id)
    .fetch_optional(ctx.db())
    .await?;
    let gebucht: bool = sqlx::query_scalar("select exists(select 1 from ausschuettung where beschluss_id = $1)")
        .bind(id)
        .fetch_one(ctx.db())
        .await?;
    let anteile: Vec<Betrag> = p.gesellschafter.iter().map(|g| g.anteil_prozent).collect();
    let je = p
        .gesellschafter
        .iter()
        .map(|g| g.name.clone())
        .zip(a::verteilen(p.betrag, &anteile))
        .collect();
    let sp = ctx.sprache;
    Ok(Beschluss {
        id,
        geschaeftsjahr,
        beschluss_am,
        betrag: p.betrag,
        zufluss: a::zufluss(beschluss_am, p.auszahlungstag),
        je_gesellschafter: je,
        text,
        beleg_id: unterschrift.map(|u| u.0),
        unterschrieben_am: unterschrift.map(|u| u.1),
        gebucht,
        naechster_schritt: if unterschrift.is_none() {
            sp.pick(
                "Sign the resolution and upload the signed document.",
                "Beschluss unterschreiben und das unterschriebene Dokument hochladen",
            )
        } else if !gebucht {
            sp.pick("Book the distribution.", "Ausschüttung buchen")
        } else {
            sp.pick(
                "File the Kapitalertragsteuer-Anmeldung for the day of receipt.",
                "Kapitalertragsteuer-Anmeldung zum Tag des Zuflusses abgeben",
            )
        }
        .into(),
    })
}

pub struct Beschliessen;

impl Command for Beschliessen {
    const NAME: &'static str = "distribution.resolve";
    const DESCRIPTION: &'static str = "Prepares the Gesellschafterbeschluss of a distribution: the amount is checked against what may be distributed and the Stammkapital before anything is written; the payee per Gesellschafter by share; the day of payment (else the day after the resolution). Returns the text of the resolution from the template, to be signed and uploaded.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = BeschliessenPayload;
    type Output = Beschluss;
    async fn handle(mut p: BeschliessenPayload, ctx: &mut Ctx) -> Result<Beschluss, Error> {
        // The Gesellschafter of the master data; a split that deviates from their Geschäftsanteile is
        // accepted with a warning (kb verwaltung/gewinnausschuettung-gmbh.md: § 29 Abs. 3 GmbHG, by the
        // Geschäftsanteile unless the articles provide otherwise; that depends on the case).
        let stamm = crate::anteile::stand(ctx, p.beschluss_am).await?;
        let anteile: Vec<Gesellschafter> = stamm
            .gesellschafter
            .iter()
            .map(|g| Gesellschafter {
                name: g.angaben.name.clone(),
                anteil_prozent: g.prozent,
                kapitalgesellschaft: g.angaben.art == crate::anteile::Art::Kapitalgesellschaft,
                kirchensteuermerkmal: g.angaben.kirchensteuermerkmal.clone(),
            })
            .collect();
        // While the Stammkapital disagrees, who receives how much is not derived (kb
        // verwaltung/gesellschafter-stammdaten.md, "Folgen für die Software").
        if !stamm.eigene_anteile.is_zero() {
            return Err(crate::conflict(
                "the company holds its own shares (warning eigene_anteile); the distribution is not split onto the Gesellschafter",
                "Die Gesellschaft hält eigene Anteile; die Ausschüttung wird deshalb nicht auf die Gesellschafter verteilt.",
                "Clarify how the own shares are treated, then prepare the resolution outside Decuma or once they are gone.",
                "Behandlung der eigenen Anteile klären, dann den Beschluss außerhalb von Decuma vorbereiten",
            ));
        }
        if stamm.stammkapital_weicht_ab {
            return Err(crate::conflict(
                "the Stammkapital disagrees with the Geschäftsanteile or the books (stammkapital_weicht_ab); the distribution is not split onto the Gesellschafter",
                "Das Stammkapital stimmt nicht mit den Geschäftsanteilen oder den Büchern überein; die Ausschüttung wird deshalb nicht auf die Gesellschafter verteilt.",
                "Correct the Geschäftsanteile (gesellschafter.record) or the Stammkapital (gesellschaftsvertrag.record), or the Buchung of the Gezeichnetes Kapital, then resolve again.",
                "Geschäftsanteile, Stammkapital oder die Buchung des Gezeichneten Kapitals berichtigen, dann erneut beschließen",
            ));
        }
        if p.gesellschafter.is_empty() {
            p.gesellschafter = anteile;
        } else if !anteile.is_empty() {
            let a: Vec<(String, Betrag)> = anteile.iter().map(|g| (g.name.clone(), g.anteil_prozent)).collect();
            let b: Vec<(String, Betrag)> = p
                .gesellschafter
                .iter()
                .map(|g| (g.name.clone(), g.anteil_prozent))
                .collect();
            if crate::anteile::verteilung_weicht_ab(&a, &b, stamm.verteilungsmassstab.is_some()) {
                ctx.warn(
                    "verteilung_weicht_ab",
                    "The split deviates from the Geschäftsanteile in the master data; by law it follows them unless the articles provide otherwise (§ 29 Abs. 3 GmbHG). That depends on your case.",
                    "Die Verteilung weicht von den Geschäftsanteilen in den Stammdaten ab; nach dem Gesetz folgt sie ihnen, wenn der Gesellschaftsvertrag nichts anderes festsetzt (§ 29 Abs. 3 GmbHG). Das hängt von deinem Fall ab.",
                );
            }
        }
        if p.gesellschafter.is_empty()
            || p.gesellschafter.iter().map(|g| g.anteil_prozent).sum::<Betrag>() != Betrag::from(100)
        {
            return Err(validation(
                "the shares of the Gesellschafter add up to 100 percent",
                "Die Anteile der Gesellschafter ergeben zusammen 100 Prozent.",
            ));
        }
        if p.betrag <= Betrag::ZERO {
            return Err(validation("the amount is positive", "Der Betrag ist positiv."));
        }
        if p.beschluss_am < chrono::NaiveDate::from_ymd_opt(p.geschaeftsjahr + 1, 1, 1).unwrap_or(p.beschluss_am) {
            // An advance distribution during the year is not supported (no rule).
            return Err(Error::new(
                Code::NotAllowed,
                "a resolution before the end of the business year (an advance distribution) is not supported",
            )
            .de("Einen Beschluss vor dem Ende des Geschäftsjahrs (Vorabausschüttung) unterstützt Decuma nicht.")
            .next("Resolve the distribution after the end of the business year, or prepare and book it outside Decuma.")
            .next_de("Nach dem Ende des Geschäftsjahrs beschließen oder außerhalb von Decuma vorbereiten und buchen"));
        }
        // The distributable amount is checked BEFORE the resolution is written.
        let r = rahmen(
            ctx,
            &RahmenPayload {
                geschaeftsjahr: p.geschaeftsjahr,
                betrag: Some(p.betrag),
                steuerliches_einlagekonto: p.steuerliches_einlagekonto,
            },
        )
        .await?;
        if p.beschluss_am > r.frist_des_beschlusses {
            let de = format!(
                "Der Beschluss liegt nach dem letzten Tag des § 42a Abs. 2 GmbHG ({}).",
                Sprache::De.tag(r.frist_des_beschlusses)
            );
            ctx.warn(
                "resolution_frist_exceeded",
                "The resolution lies after the last day of § 42a Abs. 2 GmbHG.",
                &de,
            );
        }
        let zufluss = a::zufluss(p.beschluss_am, p.auszahlungstag);
        if p.auszahlungstag.is_none() {
            let de = format!(
                "Ohne Auszahlungstag gilt der Tag nach dem Beschluss als Tag des Zuflusses: {} (§ 44 Abs. 2 EStG).",
                Sprache::De.tag(zufluss)
            );
            ctx.warn(
                "zufluss_day_after_resolution",
                "Without a day of payment the day after the resolution counts as the day of receipt (§ 44 Abs. 2 EStG).",
                &de,
            );
        }
        if r.festgestellt_am.is_none() {
            ctx.warn(
                "feststellung_in_jahresabschluss",
                "The resolution also adopts the Jahresabschluss: record the Feststellung in the Jahresabschluss too.",
                "Der Beschluss stellt auch den Jahresabschluss fest: halte die Feststellung auch im Jahresabschluss fest.",
            );
        }
        let anteile: Vec<Betrag> = p.gesellschafter.iter().map(|g| g.anteil_prozent).collect();
        let je: Vec<(String, Betrag)> = p
            .gesellschafter
            .iter()
            .map(|g| g.name.clone())
            .zip(a::verteilen(p.betrag, &anteile))
            .collect();
        let firma: String = sqlx::query_scalar("select anzeigename from mandant")
            .fetch_one(ctx.db())
            .await?;
        let text = vorlage(&firma, &p, &r, &je, zufluss);
        let id = Uuid::new_v4();
        let actor = serde_json::to_value(&ctx.actor).map_err(internal)?;
        sqlx::query(
            "insert into ausschuettung_beschluss (mandant_id, id, geschaeftsjahr, beschluss_am, angaben, text, actor, erfasst_am)
             values ($1, $2, $3, $4, $5, $6, $7, $8)",
        )
        .bind(ctx.target.id())
        .bind(id)
        .bind(p.geschaeftsjahr)
        .bind(p.beschluss_am)
        .bind(serde_json::to_value(&p).map_err(internal)?)
        .bind(&text)
        .bind(actor)
        .bind(ctx.now)
        .execute(ctx.db())
        .await?;
        laden(ctx, id).await
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UnterschriebenPayload {
    pub id: Uuid,
    /// The day the resolution was taken and signed.
    pub am: NaiveDate,
    /// The signed document in the Belegablage.
    pub beleg_id: Uuid,
}

pub struct Unterschrieben;

impl Command for Unterschrieben {
    const NAME: &'static str = "distribution.record_signed";
    const DESCRIPTION: &'static str = "\"Beschluss gefasst und unterschrieben\": records the day and the signed Gesellschafterbeschluss uploaded to the Belegablage; it becomes the Beleg of the Buchungen of the distribution.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = UnterschriebenPayload;
    type Output = Beschluss;
    async fn handle(p: UnterschriebenPayload, ctx: &mut Ctx) -> Result<Beschluss, Error> {
        let b = laden(ctx, p.id).await?;
        if b.gebucht {
            return Err(conflict(
                "the distribution is booked already",
                "Die Ausschüttung ist schon gebucht.",
                "Nothing to do.",
                "Nichts zu tun",
            ));
        }
        let da: bool = sqlx::query_scalar("select exists(select 1 from beleg where id = $1)")
            .bind(p.beleg_id)
            .fetch_one(ctx.db())
            .await?;
        if !da {
            return Err(Error::new(Code::NotFound, "no such Beleg").de("Diesen Beleg gibt es nicht."));
        }
        let actor = serde_json::to_value(&ctx.actor).map_err(internal)?;
        sqlx::query(
            "insert into ausschuettung_unterschrift (mandant_id, id, beschluss_id, beleg_id, am, actor, erfasst_am)
             values ($1, $2, $3, $4, $5, $6, $7)",
        )
        .bind(ctx.target.id())
        .bind(Uuid::new_v4())
        .bind(p.id)
        .bind(p.beleg_id)
        .bind(p.am)
        .bind(actor)
        .bind(ctx.now)
        .execute(ctx.db())
        .await?;
        laden(ctx, p.id).await
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "BeschlussIdPayload")]
pub struct IdPayload {
    pub id: Uuid,
}

pub struct BeschlussLesen;

impl Command for BeschlussLesen {
    const NAME: &'static str = "distribution.get_resolution";
    const DESCRIPTION: &'static str = "A Gesellschafterbeschluss of a distribution: amount, payees, day of receipt, the text, the signed Beleg, whether booked, and the next step.";
    const KIND: Kind = Kind::Query;
    type Payload = IdPayload;
    type Output = Beschluss;
    async fn handle(p: IdPayload, ctx: &mut Ctx) -> Result<Beschluss, Error> {
        laden(ctx, p.id).await
    }
}

// ---------- the Feststellungsbeschluss without a distribution ----------

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "FeststellungsbeschlussPayload")]
pub struct FeststellungPayload {
    pub geschaeftsjahr: i32,
    /// The day of the resolution; default today.
    #[serde(default)]
    pub beschluss_am: Option<NaiveDate>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Feststellungsbeschluss {
    pub geschaeftsjahr: i32,
    pub bilanzsumme: Betrag,
    /// Negative: a Jahresfehlbetrag.
    pub jahresueberschuss: Betrag,
    /// The Vortrag after the year; negative: a Verlustvortrag.
    pub gewinnvortrag_danach: Betrag,
    /// The Gesellschafter of the master data who resolve.
    pub gesellschafter: Vec<String>,
    /// The text to print and sign; record the day and the signed document with the Feststellung of
    /// the Jahresabschluss.
    pub text: String,
    /// Set when half the Stammkapital is lost (§ 49 Abs. 3 GmbHG): the meeting is to be called.
    pub einberufung: Option<String>,
    #[serde(rename = "notice")]
    pub hinweis: String,
}

/// The template of kb verwaltung/offenlegung-feststellung-transparenzregister.md ("Anwendung"):
/// the Jahresabschluss adopted with its figures and the result carried forward without a
/// distribution; the variant for a sole Gesellschafter. A Jahresfehlbetrag is carried forward with
/// the Vortrag after it, the balance with the Vortrag of the year before (`vortrag`: a Gewinnvortrag
/// positive, a Verlustvortrag negative), and no distribution.
pub fn feststellung_text(
    firma: &str,
    am: NaiveDate,
    gesellschafter: &[String],
    stichtag: NaiveDate,
    bilanzsumme: Betrag,
    jahresergebnis: Betrag,
    vortrag: Betrag,
) -> String {
    let tag = |d: NaiveDate| Sprache::De.tag(d);
    let kopf = match gesellschafter {
        [g] => format!(
            "Gesellschafterbeschluss der {firma} vom {}. Der alleinige Gesellschafter {g} beschließt unter Verzicht auf alle Formen und Fristen der Einberufung:",
            tag(am)
        ),
        v => format!(
            "Gesellschafterbeschluss der {firma} vom {}. Die Gesellschafter {} beschließen unter Verzicht auf alle Formen und Fristen der Einberufung:",
            tag(am),
            v.join(", ")
        ),
    };
    if jahresergebnis >= Betrag::ZERO {
        return format!(
            "{kopf} 1. Der Jahresabschluss zum {} mit einer Bilanzsumme von {} und einem Jahresüberschuss von {} wird festgestellt. 2. Der Jahresüberschuss von {} wird auf neue Rechnung vorgetragen. Unterschrift.",
            tag(stichtag),
            euro(bilanzsumme),
            euro(jahresergebnis),
            euro(jahresergebnis)
        );
    }
    let art = |b: Betrag| {
        if b >= Betrag::ZERO {
            "Gewinnvortrag"
        } else {
            "Verlustvortrag"
        }
    };
    let euro = |b: Betrag| euro(b.abs());
    let danach = vortrag + jahresergebnis;
    let zusammen = if vortrag.is_zero() {
        String::new()
    } else {
        format!(
            " Zusammen mit dem {} von {} ergibt sich ein {} von {}.",
            art(vortrag),
            euro(vortrag),
            art(danach),
            euro(danach)
        )
    };
    format!(
        "{kopf} 1. Der Jahresabschluss zum {} mit einer Bilanzsumme von {} und einem Jahresfehlbetrag von {} wird festgestellt. 2. Der Jahresfehlbetrag von {} wird auf neue Rechnung vorgetragen.{zusammen} Eine Ausschüttung erfolgt nicht. Unterschrift.",
        tag(stichtag),
        euro(bilanzsumme),
        euro(jahresergebnis),
        euro(jahresergebnis)
    )
}

pub struct FeststellungsbeschlussLesen;

impl Command for FeststellungsbeschlussLesen {
    const NAME: &'static str = "closing.feststellungsbeschluss";
    const DESCRIPTION: &'static str = "The Feststellungsbeschluss of a business year without a distribution from the template, with the figures of the Jahresabschluss (Bilanzsumme, the Jahresüberschuss or Jahresfehlbetrag carried forward with the Vortrag after it) and the Gesellschafter of the master data; warns when half the Stammkapital is lost (§ 49 Abs. 3 GmbHG). A resolution with a distribution is prepared with distribution.resolve.";
    const KIND: Kind = Kind::Query;
    type Payload = FeststellungPayload;
    type Output = Feststellungsbeschluss;
    async fn handle(p: FeststellungPayload, ctx: &mut Ctx) -> Result<Feststellungsbeschluss, Error> {
        let r = rahmen(
            ctx,
            &RahmenPayload {
                geschaeftsjahr: p.geschaeftsjahr,
                betrag: None,
                steuerliches_einlagekonto: None,
            },
        )
        .await?;
        let einberufung = a::haelfte_verloren(r.eigenkapital, r.stammkapital).then(|| {
            ctx.sprache.pick(
                "The equity of the balance sheet is below half the Stammkapital: the Gesellschafterversammlung must be called without delay (§ 49 Abs. 3 GmbHG).",
                "Das Eigenkapital der Bilanz ist kleiner als die Hälfte des Stammkapitals: Die Gesellschafterversammlung ist unverzüglich einzuberufen (§ 49 Abs. 3 GmbHG).",
            )
            .to_string()
        });
        let am = p.beschluss_am.unwrap_or(ctx.heute());
        let gesellschafter: Vec<String> = crate::anteile::stand(ctx, am)
            .await?
            .gesellschafter
            .into_iter()
            .map(|g| g.angaben.name)
            .collect();
        if gesellschafter.is_empty() {
            return Err(validation(
                "record the Gesellschafter first (gesellschafter.record)",
                "Erfasse zuerst die Gesellschafter.",
            ));
        }
        let firma: String = sqlx::query_scalar("select anzeigename from mandant")
            .fetch_one(ctx.db())
            .await?;
        let text = feststellung_text(
            &firma,
            am,
            &gesellschafter,
            r.abschlussstichtag,
            r.bilanzsumme,
            r.jahresueberschuss,
            r.gewinnvortrag - r.verlustvortrag,
        );
        Ok(Feststellungsbeschluss {
            geschaeftsjahr: p.geschaeftsjahr,
            bilanzsumme: r.bilanzsumme,
            jahresueberschuss: r.jahresueberschuss,
            gewinnvortrag_danach: r.gewinnvortrag - r.verlustvortrag + r.jahresueberschuss,
            gesellschafter,
            text,
            einberufung,
            hinweis: ctx
                .sprache
                .pick(
                    "Sign it, upload it and record the Feststellung with its day in the Jahresabschluss.",
                    "Unterschreiben, hochladen und die Feststellung mit Datum im Jahresabschluss festhalten.",
                )
                .into(),
        })
    }
}
