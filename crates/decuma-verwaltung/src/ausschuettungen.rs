//! The Gewinnausschüttung in the Journal and its Kapitalertragsteuer-Anmeldung (Verwaltung 1,
//! block 6). `distribution.post` posts the Buchungen of the kb table (the resolution on its
//! day; withholding, payout and payment to the Finanzamt on the day of receipt) on the Konten of
//! an open distribution (SKR04 2970, 3519, 3760; SKR03 0860, 0755, 1746). The rest of the
//! full-euro rounding of the day stays on the Konto of the withheld taxes. The Anmeldung is a
//! Meldung (I-12): computed from that record, released by a human with the second factor for its
//! hash, filed by hand, locked after the Übermittlung, or recorded as filed elsewhere.
//! kb verwaltung/gewinnausschuettung-gmbh.md, kb jahresabschluss/jahreswechsel-eroeffnung-und-festschreibung.md.

use chrono::NaiveDate;
use decuma_buchhaltung::journal::{self, Neu, Seite, Zeile as JZeile};
use decuma_buchhaltung::regeln::KONTENRAHMEN;
use decuma_commands::{Code, Command, Ctx, Error, Freigabeklasse, Kind};
use decuma_core::{Betrag, Uuid};
use decuma_meldung::angaben::{self, Fakten};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::ausschuettung::{self as a, Empfaenger, Tag};
use crate::{conflict, internal, validation};

pub const MELDUNGSART: &str = "kapitalertragsteuer_anmeldung";

#[derive(Clone, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Kirchensteuermerkmal {
    /// 8 or 9 (percent), as the Bundeszentralamt für Steuern returned it.
    pub satz: Betrag,
    /// The year it holds for.
    #[serde(rename = "year")]
    pub jahr: i32,
    /// The Religionsgemeinschaft of the Religionsschlüssel returned with it, in plain text as the
    /// Steuerbescheinigung names it (§ 51a Abs. 2c Satz 6 EStG); taken when the certificate is issued.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub religionsgemeinschaft: Option<String>,
}

#[derive(Clone, Deserialize, Serialize, schemars::JsonSchema)]
#[schemars(rename = "AusschuettungGesellschafter")]
#[serde(deny_unknown_fields)]
pub struct Gesellschafter {
    pub name: String,
    pub anteil_prozent: Betrag,
    /// A domestic Kapitalgesellschaft; otherwise a natural person.
    #[serde(default)]
    pub kapitalgesellschaft: bool,
    /// None: not kirchensteuerpflichtig or a Nullwert.
    #[serde(default)]
    pub kirchensteuermerkmal: Option<Kirchensteuermerkmal>,
}

#[derive(Clone, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BuchenPayload {
    /// The signed Gesellschafterbeschluss (distribution.resolve): amount, payees, days and
    /// the Beleg every Buchung cites.
    pub beschluss_id: Uuid,
    /// The Bankkonto that pays out and pays the Finanzamt.
    #[serde(rename = "bank_account_id")]
    pub bankkonto_id: Uuid,
}

/// The inputs of a posted distribution, from its resolution.
#[derive(Clone, Deserialize, Serialize)]
struct Eingaben {
    beschluss_am: NaiveDate,
    auszahlungstag: Option<NaiveDate>,
    betrag: Betrag,
    gesellschafter: Vec<Gesellschafter>,
    bankkonto_id: Uuid,
    beleg_id: Uuid,
    beschluss_id: Uuid,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "AusschuettungenGebucht")]
pub struct Gebucht {
    pub ausschuettung_id: Uuid,
    pub zufluss: NaiveDate,
    pub tag: Tag,
    pub buchungen: Vec<Uuid>,
    /// Liability to the Gesellschafter afterwards (0), the bank outflow (the gross amount less
    /// the rounding rest), the rest left on the Konto of the withheld taxes.
    pub verbindlichkeit_gesellschafter_danach: Betrag,
    pub abfluss_bank: Betrag,
    pub rest_einbehaltung: Betrag,
    #[serde(rename = "next_step")]
    pub naechster_schritt: String,
}

struct Konten {
    gewinnvortrag: &'static str,
    gesellschafter: &'static str,
    einbehaltung: &'static str,
}

fn konten(plan: &journal::Plan) -> Konten {
    if plan.version.kennung == KONTENRAHMEN {
        Konten {
            gewinnvortrag: "2970",
            gesellschafter: "3519",
            einbehaltung: "3760",
        }
    } else {
        Konten {
            gewinnvortrag: "0860",
            gesellschafter: "0755",
            einbehaltung: "1746",
        }
    }
}

pub(crate) fn zeile(konto: &str, seite: Seite, betrag: Betrag) -> JZeile {
    JZeile {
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

async fn werte(ctx: &mut Ctx, tag: NaiveDate) -> Result<crate::zahlung::Werte, Error> {
    let v: Option<Value> = sqlx::query_scalar(
        "select inhalt from regelwerk_version where art = 'verwaltung' and kennung = 'ausschuettung' and gueltig_ab <= $1
          order by gueltig_ab desc limit 1",
    )
    .bind(tag)
    .fetch_optional(ctx.db())
    .await?;
    v.map(|v| crate::zahlung::Werte::aus(&v)).ok_or_else(|| {
        validation(
            "no rule data of the distribution are loaded",
            "Für diesen Tag sind keine Regeldaten der Ausschüttung geladen.",
        )
    })
}

pub struct Buchen;

impl Command for Buchen {
    const NAME: &'static str = "distribution.post";
    const DESCRIPTION: &'static str = "Posts the Gewinnausschüttung of a signed Gesellschafterbeschluss, which every Buchung cites as its Beleg: the resolution on its day (Gewinnvortrag to the liability to the Gesellschafter), and on the day of receipt the withholding of Kapitalertragsteuer, Solidaritätszuschlag and Kirchensteuer, the payout and the payment to the Finanzamt. The rest of the full-euro rounding of the day stays on the Konto of the withheld taxes.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = BuchenPayload;
    type Output = Gebucht;
    async fn handle(b: BuchenPayload, ctx: &mut Ctx) -> Result<Gebucht, Error> {
        let bs = crate::beschluss::laden(ctx, b.beschluss_id).await?;
        if bs.gebucht {
            return Err(conflict(
                "this distribution is booked already",
                "Diese Ausschüttung ist schon gebucht.",
                "Nothing to do.",
                "Nichts zu tun",
            ));
        }
        let Some(beleg_id) = bs.beleg_id else {
            return Err(conflict(
                "the resolution is not signed yet; the signed document is the Beleg of the Buchungen",
                "Der Beschluss ist noch nicht unterschrieben; das unterschriebene Dokument ist der Beleg der Buchungen.",
                "Sign the resolution and upload it (distribution.record_signed).",
                "Beschluss unterschreiben und hochladen",
            ));
        };
        let angaben: Value = sqlx::query_scalar("select angaben from ausschuettung_beschluss where id = $1")
            .bind(b.beschluss_id)
            .fetch_one(ctx.db())
            .await?;
        let bp: crate::beschluss::BeschliessenPayload = serde_json::from_value(angaben).map_err(internal)?;
        let p = Eingaben {
            beschluss_am: bp.beschluss_am,
            auszahlungstag: bp.auszahlungstag,
            betrag: bp.betrag,
            gesellschafter: bp.gesellschafter,
            bankkonto_id: b.bankkonto_id,
            beleg_id,
            beschluss_id: b.beschluss_id,
        };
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
        let zufluss = a::zufluss(p.beschluss_am, p.auszahlungstag);
        let w = werte(ctx, zufluss).await?;
        let anteile: Vec<Betrag> = p.gesellschafter.iter().map(|g| g.anteil_prozent).collect();
        let je: Vec<(Betrag, Empfaenger)> = a::verteilen(p.betrag, &anteile)
            .into_iter()
            .zip(&p.gesellschafter)
            .map(|(b, g)| {
                let e = if g.kapitalgesellschaft {
                    Empfaenger::Kapitalgesellschaft
                } else {
                    Empfaenger::Person {
                        kirchensteuer_satz: a::kirchensteuer_satz(
                            g.kirchensteuermerkmal.as_ref().map(|m| (m.satz, m.jahr)),
                            zufluss,
                        ),
                    }
                };
                (b, e)
            })
            .collect();
        let tag = a::tag(&w, &je);
        let bank: String = sqlx::query_scalar("select konto from bankkonto where id = $1")
            .bind(p.bankkonto_id)
            .fetch_optional(ctx.db())
            .await?
            .ok_or_else(|| Error::new(Code::NotFound, "no such Bankkonto").de("Dieses Bankkonto gibt es nicht."))?;
        let betriebe: Vec<Uuid> = sqlx::query_scalar("select id from betrieb").fetch_all(ctx.db()).await?;
        let [betrieb] = betriebe[..] else {
            return Err(validation(
                "the Mandant has not exactly one Betrieb",
                "Es gibt nicht genau einen Betrieb.",
            ));
        };
        let plan = journal::plan(ctx, betrieb, zufluss, true).await?;
        let k = konten(&plan);
        let steuern: Betrag = tag.je_gesellschafter.iter().map(|x| x.summe_abzug).sum();
        let auszahlung: Betrag = tag.je_gesellschafter.iter().map(|x| x.auszahlung).sum();
        let abfuehrung = tag.abfuehrung();
        let schritte: [(NaiveDate, &str, Vec<JZeile>); 4] = [
            (
                p.beschluss_am,
                "Gewinnausschüttung, Beschluss",
                vec![
                    zeile(k.gewinnvortrag, Seite::Soll, p.betrag),
                    zeile(k.gesellschafter, Seite::Haben, p.betrag),
                ],
            ),
            (
                zufluss,
                "Einbehalt Kapitalertragsteuer, Solidaritätszuschlag und Kirchensteuer",
                vec![
                    zeile(k.gesellschafter, Seite::Soll, steuern),
                    zeile(k.einbehaltung, Seite::Haben, steuern),
                ],
            ),
            (
                zufluss,
                "Auszahlung an die Gesellschafter",
                vec![
                    zeile(k.gesellschafter, Seite::Soll, auszahlung),
                    zeile(&bank, Seite::Haben, auszahlung),
                ],
            ),
            (
                zufluss,
                "Abführung an das Finanzamt",
                vec![
                    zeile(k.einbehaltung, Seite::Soll, abfuehrung),
                    zeile(&bank, Seite::Haben, abfuehrung),
                ],
            ),
        ];
        let mut buchungen = vec![];
        for (datum, text, zeilen) in schritte {
            let plan = journal::plan(ctx, betrieb, datum, true).await?;
            let (id, _) = journal::buchen(
                ctx,
                &plan,
                Neu {
                    betrieb,
                    datum,
                    text: text.into(),
                    zeilen,
                    belege: vec![p.beleg_id],
                    vorgang: None,
                    storno_von: None,
                    korrektur_von: None,
                    erfassung: None,
                },
            )
            .await?;
            buchungen.push(id);
        }
        let id = Uuid::new_v4();
        sqlx::query(
            "insert into ausschuettung (mandant_id, id, beschluss_am, zufluss, angaben, tag, buchungen, erfasst_am, beschluss_id)
             values ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
        )
        .bind(ctx.target.id())
        .bind(id)
        .bind(p.beschluss_am)
        .bind(zufluss)
        .bind(serde_json::to_value(&p).map_err(internal)?)
        .bind(serde_json::to_value(&tag).map_err(internal)?)
        .bind(&buchungen)
        .bind(ctx.now)
        .bind(p.beschluss_id)
        .execute(ctx.db())
        .await?;
        let sp = ctx.sprache;
        let rest = tag.rest_der_verbindlichkeit();
        if rest > Betrag::ZERO {
            let de = format!(
                "Auf dem Konto der Einbehaltungen bleiben {}: das stammt aus der gesetzlichen Rundung auf volle Euro (§ 44 Abs. 1 Satz 6 EStG).",
                sp.eur(rest)
            );
            ctx.warn(
                "rounding_remainder_withholding",
                &format!("{rest} stays on the Konto of the withheld taxes: it comes from the statutory rounding to full euros."),
                &de,
            );
        }
        Ok(Gebucht {
            ausschuettung_id: id,
            zufluss,
            verbindlichkeit_gesellschafter_danach: p.betrag - steuern - auszahlung,
            abfluss_bank: auszahlung + abfuehrung,
            rest_einbehaltung: rest,
            tag,
            buchungen,
            naechster_schritt: sp
                .pick(
                    "File the Kapitalertragsteuer-Anmeldung for the day of receipt.",
                    "Kapitalertragsteuer-Anmeldung zum Tag des Zuflusses abgeben",
                )
                .into(),
        })
    }
}

// ---------- the Kapitalertragsteuer-Anmeldung ----------

fn name(zufluss: NaiveDate) -> String {
    format!("kapest-{zufluss}")
}

struct Stand {
    zufluss: NaiveDate,
    werte: Value,
    stand: Value,
    hash: Vec<u8>,
    f: Fakten,
}

async fn stand(ctx: &mut Ctx, zufluss: NaiveDate) -> Result<Stand, Error> {
    let tage: Vec<Value> = sqlx::query_scalar("select tag from ausschuettung where zufluss = $1 order by erfasst_am")
        .bind(zufluss)
        .fetch_all(ctx.db())
        .await?;
    if tage.is_empty() {
        return Err(conflict(
            "no distribution is posted for this day; the Anmeldung is computed from its Buchungen",
            "Für diesen Tag ist keine Ausschüttung gebucht; die Anmeldung entsteht aus ihren Buchungen.",
            "Post the distribution first (distribution.post).",
            "erst buchen",
        ));
    }
    let mut brutto = Betrag::ZERO;
    let mut kest = Betrag::ZERO;
    let mut soli = Betrag::ZERO;
    let mut kist = Betrag::ZERO;
    for t in tage {
        let t: Tag = serde_json::from_value(t).map_err(internal)?;
        kest += t.kapitalertragsteuer_abzufuehren;
        for x in t.je_gesellschafter {
            brutto += x.brutto;
            soli += x.solidaritaetszuschlag;
            kist += x.kirchensteuer;
        }
    }
    let werte = json!({
        "kapitalertraege": brutto.to_string(),
        "kapitalertragsteuer": kest.to_string(),
        "solidaritaetszuschlag": soli.to_string(),
        "kirchensteuer": kist.to_string(),
    });
    let steuernummer: Option<String> = sqlx::query_scalar("select steuernummer from mandant")
        .fetch_one(ctx.db())
        .await?;
    let stand =
        json!({ "v": 1, "meldungsart": MELDUNGSART, "zufluss": zufluss, "steuernummer": steuernummer, "werte": werte });
    let hash = decuma_meldung::hash(&stand);
    let meldung = name(zufluss);
    let gesendet = angaben::gesendet(ctx, &meldung).await?;
    let version = gesendet.last().map_or(1, |g| g.version);
    let f = Fakten::laden(ctx, &meldung, gesendet, version, &hash).await?;
    Ok(Stand {
        zufluss,
        werte,
        stand,
        hash,
        f,
    })
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "AusschuettungenAnmeldung")]
pub struct Anmeldung {
    pub meldung: String,
    pub zufluss: NaiveDate,
    /// Due with the receipt: Anmeldung and payment on that day (§§ 44 Abs. 1 Satz 5, 45a Abs. 1 EStG).
    pub frist: NaiveDate,
    /// Labels to values; the lines of the official form beyond these follow from the portal.
    pub werte: Value,
    /// entwurf, freigegeben or uebermittelt.
    #[serde(rename = "state")]
    pub zustand: String,
    pub stand_hash: String,
    /// A copy of the resolution goes with the Anmeldung.
    pub aufgaben: Vec<String>,
}

fn ausgabe(s: &Stand) -> Anmeldung {
    Anmeldung {
        meldung: name(s.zufluss),
        zufluss: s.zufluss,
        frist: s.zufluss,
        werte: s.werte.clone(),
        zustand: if s.f.bereits_uebermittelt() {
            "uebermittelt"
        } else if s.f.gueltige(&s.hash).is_some() {
            "freigegeben"
        } else {
            "entwurf"
        }
        .into(),
        stand_hash: hex::encode(&s.hash),
        aufgaben: vec!["Abschrift des Ausschüttungsbeschlusses an das Finanzamt".into()],
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ZuflussPayload {
    pub zufluss: NaiveDate,
}

pub struct AnmeldungLesen;

impl Command for AnmeldungLesen {
    const NAME: &'static str = "kapitalertragsteuer_anmeldung.get";
    const DESCRIPTION: &'static str = "The Kapitalertragsteuer-Anmeldung of a day of receipt, computed from the posted distributions: Kapitalerträge, Kapitalertragsteuer in full euros, Solidaritätszuschlag, Kirchensteuer; its day, state and hash.";
    const KIND: Kind = Kind::Query;
    type Payload = ZuflussPayload;
    type Output = Anmeldung;
    async fn handle(p: ZuflussPayload, ctx: &mut Ctx) -> Result<Anmeldung, Error> {
        Ok(ausgabe(&stand(ctx, p.zufluss).await?))
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[schemars(rename = "AusschuettungenFreigebenPayload")]
#[serde(deny_unknown_fields)]
pub struct FreigebenPayload {
    pub zufluss: NaiveDate,
    pub hash: String,
    #[serde(rename = "checked")]
    pub geprueft: bool,
}

fn schon() -> Error {
    conflict(
        "this Anmeldung is transmitted and locked",
        "Diese Anmeldung ist übermittelt und gesperrt.",
        "Nothing to do.",
        "Nichts zu tun",
    )
}

pub struct AnmeldungFreigeben;

impl Command for AnmeldungFreigeben {
    const NAME: &'static str = "kapitalertragsteuer_anmeldung.release";
    const DESCRIPTION: &'static str = "Gives the Freigabe for exactly the Kapitalertragsteuer-Anmeldung the person saw (its hash): a human of the Mandant with the second factor; refused before the distribution is posted.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::Filing);
    const HUMAN_INHABER_ONLY: bool = true;
    const ZWEITER_FAKTOR: bool = true;
    const FREIGABE_ORT: Option<&'static str> = Some("#/steuern/verwaltung/ausschuettung/anmeldung");
    type Payload = FreigebenPayload;
    type Output = Anmeldung;
    async fn handle(p: FreigebenPayload, ctx: &mut Ctx) -> Result<Anmeldung, Error> {
        let s = stand(ctx, p.zufluss).await?;
        if s.f.bereits_uebermittelt() {
            return Err(schon());
        }
        if p.hash != hex::encode(&s.hash) {
            return Err(angaben::hash_geaendert());
        }
        if !p.geprueft {
            return Err(validation(
                "confirm that you checked the values (geprueft: true)",
                "Bestätige, dass du die Werte geprüft hast.",
            ));
        }
        angaben::freigabe_speichern(
            ctx,
            angaben::NeueFreigabe {
                meldung: &name(s.zufluss),
                version: s.f.version,
                hash: &s.hash,
                stand: &s.stand,
                werte: s.werte.clone(),
                formular: "kapesta",
                formular_ab: s.zufluss,
                stammdaten: json!({}),
            },
        )
        .await?;
        Ok(ausgabe(&stand(ctx, p.zufluss).await?))
    }
}

pub struct AnmeldungUebermitteln;

impl Command for AnmeldungUebermitteln {
    const NAME: &'static str = "kapitalertragsteuer_anmeldung.transmit";
    const DESCRIPTION: &'static str = "Starts the Übermittlung of the released Kapitalertragsteuer-Anmeldung by hand in Mein ELSTER; it waits for the Transferticket.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::Filing);
    type Payload = ZuflussPayload;
    type Output = Anmeldung;
    async fn handle(p: ZuflussPayload, ctx: &mut Ctx) -> Result<Anmeldung, Error> {
        let s = stand(ctx, p.zufluss).await?;
        if s.f.bereits_uebermittelt() {
            return Err(schon());
        }
        let f = s.f.gueltige(&s.hash).ok_or_else(angaben::keine_gueltige)?;
        angaben::uebermittlung_beginnen(
            ctx,
            angaben::Beginn {
                meldung: &name(s.zufluss),
                meldungsart: MELDUNGSART,
                von: s.zufluss,
                bis: s.zufluss,
                version: s.f.version,
                freigabe_id: Some(f.id),
                weg: "von_hand",
                hash: &s.hash,
                stand: &s.stand,
                stammdaten: &json!({}),
                protokoll: Some(s.werte.clone()),
            },
        )
        .await?;
        Ok(ausgabe(&s))
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[schemars(rename = "AusschuettungenVermerkenPayload")]
#[serde(deny_unknown_fields)]
pub struct VermerkenPayload {
    pub zufluss: NaiveDate,
    pub transferticket: String,
}

pub struct AnmeldungVermerken;

impl Command for AnmeldungVermerken {
    const NAME: &'static str = "kapitalertragsteuer_anmeldung.mark_as_transmitted";
    const ANHALTEN: bool = true;
    const DESCRIPTION: &'static str =
        "Records the Transferticket of the Kapitalertragsteuer-Anmeldung: transmitted and locked.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::Filing);
    type Payload = VermerkenPayload;
    type Output = Anmeldung;
    async fn handle(p: VermerkenPayload, ctx: &mut Ctx) -> Result<Anmeldung, Error> {
        let ticket = angaben::transferticket(&p.transferticket)?;
        let s = stand(ctx, p.zufluss).await?;
        if s.f.bereits_uebermittelt() {
            return Err(schon());
        }
        let f = s.f.freigabe.as_ref().ok_or_else(angaben::nicht_freigegeben)?;
        if s.f.gueltige(&s.hash).is_none() {
            return Err(angaben::verfallen());
        }
        let u = angaben::begonnene(ctx, f.id)
            .await?
            .ok_or_else(angaben::nicht_begonnen)?;
        let heute = ctx.heute();
        angaben::angenommen(ctx, u, &name(s.zufluss), s.f.version, &ticket, heute).await?;
        Ok(ausgabe(&stand(ctx, p.zufluss).await?))
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[schemars(rename = "AusschuettungenExternPayload")]
#[serde(deny_unknown_fields)]
pub struct ExternPayload {
    pub zufluss: NaiveDate,
    #[serde(rename = "transmitted_on")]
    pub uebermittelt_am: NaiveDate,
    pub transferticket: String,
}

pub struct AnmeldungExtern;

impl Command for AnmeldungExtern {
    const NAME: &'static str = "kapitalertragsteuer_anmeldung.record_external";
    const DESCRIPTION: &'static str = "Records a Kapitalertragsteuer-Anmeldung filed outside the product (extern abgegeben) for the computed values of the day.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::Filing);
    type Payload = ExternPayload;
    type Output = Anmeldung;
    async fn handle(p: ExternPayload, ctx: &mut Ctx) -> Result<Anmeldung, Error> {
        let ticket = angaben::transferticket(&p.transferticket)?;
        if p.uebermittelt_am > ctx.heute() {
            return Err(validation(
                "the day lies in the future",
                "Der Tag liegt in der Zukunft.",
            ));
        }
        let s = stand(ctx, p.zufluss).await?;
        if s.f.bereits_uebermittelt() {
            return Err(schon());
        }
        let id = angaben::uebermittlung_beginnen(
            ctx,
            angaben::Beginn {
                meldung: &name(s.zufluss),
                meldungsart: MELDUNGSART,
                von: s.zufluss,
                bis: s.zufluss,
                version: s.f.version,
                freigabe_id: None,
                weg: "extern",
                hash: &s.hash,
                stand: &s.stand,
                stammdaten: &json!({}),
                protokoll: None,
            },
        )
        .await?;
        angaben::angenommen(ctx, id, &name(s.zufluss), s.f.version, &ticket, p.uebermittelt_am).await?;
        Ok(ausgabe(&stand(ctx, p.zufluss).await?))
    }
}

/// The rows of the payment plan: the withheld taxes due on the day of receipt (cannot be deferred).
pub async fn plan_zeilen(ctx: &mut Ctx, jahr: i32) -> Result<Vec<(NaiveDate, Betrag)>, Error> {
    let rows: Vec<(NaiveDate, Value)> =
        sqlx::query_as("select zufluss, tag from ausschuettung where extract(year from zufluss) = $1 order by zufluss")
            .bind(jahr)
            .fetch_all(ctx.db())
            .await?;
    rows.into_iter()
        .map(|(d, t)| Ok((d, serde_json::from_value::<Tag>(t).map_err(internal)?.abfuehrung())))
        .collect()
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BescheinigungPayload {
    /// The Gesellschafterbeschluss of the distribution.
    pub beschluss_id: Uuid,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Bescheinigung {
    pub gesellschafter: String,
    pub daten: a::Bescheinigungsdaten,
    /// From the Kirchensteuermerkmal of the resolution, where recorded.
    pub religionsgemeinschaft: Option<String>,
}

pub struct Bescheinigungsdaten;

impl Command for Bescheinigungsdaten {
    const NAME: &'static str = "distribution.certificate_data";
    const DESCRIPTION: &'static str = "The data of the Steuerbescheinigung per Gesellschafter of a posted distribution (§ 45a Abs. 2 EStG): Kapitalerträge, Kapitalertragsteuer, Solidaritätszuschlag, Kirchensteuer, day of payment. Refused before the distribution with the payment of the withheld tax is posted (distribution.post). The document itself is not built.";
    const KIND: Kind = Kind::Query;
    type Payload = BescheinigungPayload;
    type Output = Vec<Bescheinigung>;
    async fn handle(p: BescheinigungPayload, ctx: &mut Ctx) -> Result<Vec<Bescheinigung>, Error> {
        let jahr: Option<i32> = sqlx::query_scalar("select geschaeftsjahr from ausschuettung_beschluss where id = $1")
            .bind(p.beschluss_id)
            .fetch_optional(ctx.db())
            .await?;
        let jahr = jahr.ok_or_else(|| {
            Error::new(Code::NotFound, "no such Gesellschafterbeschluss")
                .de("Diesen Gesellschafterbeschluss gibt es nicht.")
        })?;
        // The payment to the Finanzamt is the fourth Buchung of distribution.post.
        let row: Option<(NaiveDate, NaiveDate, Value, Value, Option<NaiveDate>)> = sqlx::query_as(
            "select a.beschluss_am, a.zufluss, a.angaben, a.tag, (select b.datum from buchung b where b.id = a.buchungen[4])
               from ausschuettung a where a.beschluss_id = $1 order by a.erfasst_am limit 1",
        )
        .bind(p.beschluss_id)
        .fetch_optional(ctx.db())
        .await?;
        let Some((beschluss, zufluss, angaben, tag, abgefuehrt)) = row else {
            return Err(conflict(
                "the Steuerbescheinigung follows the payout and the payment of the withheld tax",
                "Die Steuerbescheinigung folgt erst auf die Auszahlung und die Zahlung der einbehaltenen Steuer.",
                "Post the distribution first (distribution.post).",
                "erst buchen",
            ));
        };
        let e: Eingaben = serde_json::from_value(angaben).map_err(internal)?;
        let t: Tag = serde_json::from_value(tag).map_err(internal)?;
        e.gesellschafter
            .iter()
            .zip(&t.je_gesellschafter)
            .map(|(g, abzug)| {
                Ok(Bescheinigung {
                    gesellschafter: g.name.clone(),
                    daten: a::bescheinigungsdaten(beschluss, zufluss, jahr, abzug, abgefuehrt)?,
                    religionsgemeinschaft: g
                        .kirchensteuermerkmal
                        .as_ref()
                        .and_then(|m| m.religionsgemeinschaft.clone()),
                })
            })
            .collect()
    }
}
