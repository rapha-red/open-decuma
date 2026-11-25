//! Zahlungen of a payroll month (#133 block 6): what the settled run owes to whom on which day, the
//! payment by hand with its date and its reversal, and the SEPA files. Due days: the day of the
//! Lohnzahlung for the net wages, the Frist of the Lohnsteuer-Anmeldung (§ 41a Abs. 1 EStG, § 108
//! Abs. 3 AO) and the third-last Bankarbeitstag at the seat of the Einzugsstelle (§ 23 Abs. 1
//! Satz 2 SGB IV; kb lohn/sozialversicherung-beitraege.md). The product initiates no payment.

use chrono::{Datelike, NaiveDate};
use decuma_buchhaltung::journal::{self, Neu, Seite, Zeile as JZeile};
use decuma_commands::{Code, Command, Ctx, Error, Freigabeklasse, Kind, Sprache};
use decuma_core::Uuid;
use decuma_mandant::fristen;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::befehle::{Anmeldungszeitraum, Einstellungen, MonatPayload, betrieb, internal, monat_parse, monatsende};
use crate::monat::Funktion;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(rename = "LohnZahlungsgruppe")]
pub enum Gruppe {
    Nettolohn,
    Lohnsteuer,
    Beitraege,
}

impl Gruppe {
    fn funktion(self) -> Funktion {
        match self {
            Gruppe::Nettolohn => Funktion::VerbindlichkeitenLohnGehalt,
            Gruppe::Lohnsteuer => Funktion::VerbindlichkeitenLohnsteuer,
            Gruppe::Beitraege => Funktion::VerbindlichkeitenSozialeSicherheit,
        }
    }
}

#[derive(Clone, Serialize, schemars::JsonSchema)]
#[schemars(rename = "LohnBezahlt")]
pub struct Bezahlt {
    pub lohn_zahlung_id: Uuid,
    pub datum: NaiveDate,
    pub betrag: Decimal,
    pub buchung_id: Uuid,
}

#[derive(Clone, Serialize, schemars::JsonSchema)]
#[schemars(rename = "LohnZahlungsposten")]
pub struct Posten {
    /// Stable key of the item within the month: `nettolohn-<arbeitnehmer_id>`, `lohnsteuer`,
    /// `beitraege-<Einzugsstelle>`.
    pub schluessel: String,
    pub gruppe: Gruppe,
    pub empfaenger: String,
    pub betrag: Decimal,
    /// None when the day cannot be computed (`regel` says why).
    pub faellig: Option<NaiveDate>,
    /// The rule behind the day, in words with its norm.
    pub regel: String,
    pub bezahlt: Option<Bezahlt>,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "LohnZahlungen")]
pub struct Zahlungen {
    pub monat: String,
    /// False while the month is not settled: nothing is owed yet.
    pub abgerechnet: bool,
    pub lohnzahlung: Option<NaiveDate>,
    pub posten: Vec<Posten>,
}

/// The active run of a month: id, Lohnzahlung, result, Beleg.
async fn lauf(ctx: &mut Ctx, b: Uuid, m: NaiveDate) -> Result<Option<(Uuid, NaiveDate, Value, Uuid)>, Error> {
    Ok(sqlx::query_as(
        "select l.id, l.lohnzahlung, l.ergebnis, l.beleg_id from lohnlauf l where l.betrieb_id = $1 and l.monat = $2
           and not exists (select 1 from lohnlauf_korrektur k where k.lohnlauf_id = l.id)",
    )
    .bind(b)
    .bind(m)
    .fetch_optional(ctx.db())
    .await?)
}

pub(crate) fn d(v: &Value) -> Decimal {
    v.as_str().and_then(|x| x.parse().ok()).unwrap_or_default()
}

pub(crate) async fn einstellungen(ctx: &mut Ctx, b: Uuid, tag: NaiveDate) -> Result<Option<Einstellungen>, Error> {
    let e: Option<Value> = sqlx::query_scalar(
        "select daten from lohn_einstellung where betrieb_id = $1 and gueltig_ab <= $2 order by gueltig_ab desc limit 1",
    )
    .bind(b)
    .bind(tag)
    .fetch_optional(ctx.db())
    .await?;
    e.map(serde_json::from_value).transpose().map_err(internal)
}

/// Name and seat of an Einzugsstelle by its key in the Beitragsnachweise (Betriebsnummer, or the
/// Minijob-Zentrale with its seat from rule data).
pub(crate) async fn einzugsstelle(
    ctx: &mut Ctx,
    key: &str,
    w: &crate::werte::Werte,
) -> Result<(String, Option<fristen::Land>), Error> {
    let land = |s: String| serde_json::from_value::<fristen::Land>(Value::String(s)).ok();
    if key == "Minijob-Zentrale" {
        return Ok((key.into(), w.s("sv.sitz_minijob_zentrale").ok().and_then(land)));
    }
    let r: Option<(String, String)> = sqlx::query_as(
        "select name, sitz_land from krankenkasse where betriebsnummer = $1 order by gueltig_ab desc, angelegt_am desc limit 1",
    )
    .bind(key)
    .fetch_optional(ctx.db())
    .await?;
    Ok(match r {
        Some((n, l)) => (n, land(l)),
        None => (key.into(), None),
    })
}

/// What the settled run of a month owes, with the state of each item.
pub(crate) async fn posten(
    ctx: &mut Ctx,
    b: Uuid,
    m: NaiveDate,
) -> Result<Option<(NaiveDate, Uuid, Vec<Posten>)>, Error> {
    let sp = ctx.sprache;
    let Some((_, lohnzahlung, e, beleg)) = lauf(ctx, b, m).await? else {
        return Ok(None);
    };
    let ende = monatsende(m);
    let w = crate::befehle::werte(ctx, ende).await?;
    let mut out = Vec::new();
    let personen: Vec<(Uuid, i32, String)> =
        sqlx::query_as("select id, personalnummer, name from arbeitnehmer where betrieb_id = $1")
            .bind(b)
            .fetch_all(ctx.db())
            .await?;
    for a in e["abrechnungen"].as_array().into_iter().flatten() {
        let netto = d(&a["nettolohn"]);
        let Some((id, _, name)) = personen.iter().find(|p| Some(p.1 as i64) == a["nr"].as_i64()) else {
            continue;
        };
        if netto > Decimal::ZERO {
            out.push(Posten {
                schluessel: format!("nettolohn-{id}"),
                gruppe: Gruppe::Nettolohn,
                empfaenger: name.clone(),
                betrag: netto,
                faellig: Some(lohnzahlung),
                regel: sp
                    .pick(
                        "the day of the Lohnzahlung given when the month was settled",
                        "der Tag der Lohnzahlung, den du beim Abrechnen angegeben hast",
                    )
                    .into(),
                bezahlt: None,
            });
        }
    }
    let lst = e["lohnsteuer_anmeldung"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|k| k[0] == "83")
        .map(|k| d(&k[1]))
        .unwrap_or_default();
    if lst > Decimal::ZERO {
        let es = einstellungen(ctx, b, ende).await?;
        let (faellig, regel) = match es.as_ref().and_then(|e| e.anmeldungszeitraum) {
            Some(art) => {
                let (von, monate) = match art {
                    Anmeldungszeitraum::Monat => (m, 1),
                    Anmeldungszeitraum::Vierteljahr => {
                        (NaiveDate::from_ymd_opt(m.year(), m.month0() / 3 * 3 + 1, 1).unwrap(), 3)
                    }
                    Anmeldungszeitraum::Jahr => (NaiveDate::from_ymd_opt(m.year(), 1, 1).unwrap(), 12),
                };
                let bis = monatsende(von + chrono::Months::new(monate - 1));
                let land = es
                    .as_ref()
                    .and_then(|e| serde_json::from_value(Value::String(e.land.clone())).ok());
                let f = fristen::frist_mit_land(ctx, "lohnsteuer_anmeldung", fristen::Zeitraum { von, bis }, land)
                    .await
                    .ok();
                (
                    f.map(|f| f.zahlung_bis.unwrap_or(f.abgabe_bis)),
                    sp.pick(
                        "with the Lohnsteuer-Anmeldung, at the latest on the tenth day after the end of the Anmeldungszeitraum (§ 41a Abs. 1 EStG), moved past a weekend or holiday (§ 108 Abs. 3 AO)",
                        "mit der Lohnsteuer-Anmeldung, spätestens am zehnten Tag nach Ablauf des Anmeldungszeitraums (§ 41a Abs. 1 EStG), nach einem Wochenende oder Feiertag am nächsten Werktag (§ 108 Abs. 3 AO)",
                    ),
                )
            }
            None => (
                None,
                sp.pick(
                    "the Anmeldungszeitraum of the Lohnsteuer-Anmeldung is not confirmed yet (Lohn, Meldungen)",
                    "der Anmeldungszeitraum der Lohnsteuer-Anmeldung ist noch nicht bestätigt (Lohn, Meldungen)",
                ),
            ),
        };
        out.push(Posten {
            schluessel: "lohnsteuer".into(),
            gruppe: Gruppe::Lohnsteuer,
            empfaenger: es
                .and_then(|e| e.lohnsteuer_finanzamt)
                .unwrap_or_else(|| sp.pick("Finanzamt", "Finanzamt").into()),
            betrag: lst,
            faellig,
            regel: regel.into(),
            bezahlt: None,
        });
    }
    let kalender = fristen::kalender(ctx).await?;
    if let Some(bn) = e["beitragsnachweise"].as_object() {
        for (key, felder) in bn {
            let summe = felder
                .as_array()
                .into_iter()
                .flatten()
                .find(|f| f[0] == "Gesamtsumme")
                .map(|f| d(&f[1]))
                .unwrap_or_default();
            if summe <= Decimal::ZERO {
                continue;
            }
            let (name, sitz) = einzugsstelle(ctx, key, &w).await?;
            let faellig = sitz.and_then(|l| fristen::sv_termine(m, &kalender, l).ok().map(|t| t.faellig));
            out.push(Posten {
                schluessel: format!("beitraege-{key}"),
                gruppe: Gruppe::Beitraege,
                empfaenger: name,
                betrag: summe,
                regel: match faellig {
                    Some(_) => sp.pick(
                        "the third-last Bankarbeitstag of the month at the seat of the Einzugsstelle (§ 23 Abs. 1 Satz 2 SGB IV)",
                        "drittletzter Bankarbeitstag des Monats am Sitz der Einzugsstelle (§ 23 Abs. 1 Satz 2 SGB IV)",
                    ),
                    None => sp.pick(
                        "the third-last Bankarbeitstag of the month at the seat of the Einzugsstelle; take the day from the published dates of the Einzugsstelle",
                        "drittletzter Bankarbeitstag des Monats am Sitz der Einzugsstelle; den Tag aus den veröffentlichten Terminen der Einzugsstelle übernehmen",
                    ),
                }
                .into(),
                faellig,
                bezahlt: None,
            });
        }
    }
    let bezahlt: Vec<(Uuid, String, NaiveDate, Decimal, Uuid)> = sqlx::query_as(
        "select z.id, z.schluessel, z.datum, z.betrag, z.buchung_id from lohn_zahlung z
          where z.betrieb_id = $1 and z.monat = $2
            and not exists (select 1 from buchung s where s.storno_von = z.buchung_id)",
    )
    .bind(b)
    .bind(m)
    .fetch_all(ctx.db())
    .await?;
    for p in &mut out {
        p.bezahlt = bezahlt.iter().find(|z| z.1 == p.schluessel).map(|z| Bezahlt {
            lohn_zahlung_id: z.0,
            datum: z.2,
            betrag: z.3,
            buchung_id: z.4,
        });
    }
    Ok(Some((lohnzahlung, beleg, out)))
}

pub struct ZahlungenLesen;

impl Command for ZahlungenLesen {
    const NAME: &'static str = "lohn.zahlungen";
    const DESCRIPTION: &'static str = "What the settled payroll month owes: the net wage per person, the Lohnsteuer with Solidaritätszuschlag and Kirchensteuer to the Finanzamt, the contributions and Umlagen per Einzugsstelle; each with amount, due day, the rule behind the day and whether it is recorded as paid.";
    const KIND: Kind = Kind::Query;
    type Payload = MonatPayload;
    type Output = Zahlungen;
    async fn handle(p: MonatPayload, ctx: &mut Ctx) -> Result<Zahlungen, Error> {
        let b = betrieb(ctx, p.betrieb_id).await?;
        let m = monat_parse(&p.monat)?;
        let r = posten(ctx, b, m).await?;
        Ok(Zahlungen {
            monat: p.monat,
            abgerechnet: r.is_some(),
            lohnzahlung: r.as_ref().map(|r| r.0),
            posten: r.map(|r| r.2).unwrap_or_default(),
        })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "LohnZahlungVermerkenPayload")]
pub struct VermerkenPayload {
    #[serde(default)]
    pub betrieb_id: Option<Uuid>,
    /// YYYY-MM
    pub monat: String,
    /// The `schluessel` of the item (lohn.zahlungen).
    pub posten: String,
    /// The day of the payment (value date); never assumed.
    pub datum: NaiveDate,
    #[serde(default)]
    pub bankkonto_id: Option<Uuid>,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "LohnZahlungVermerkt")]
pub struct ZahlungVermerkt {
    pub lohn_zahlung_id: Uuid,
    pub buchung_id: Uuid,
}

async fn finden(ctx: &mut Ctx, b: Uuid, monat: &str, schluessel: &str) -> Result<(NaiveDate, Uuid, Posten), Error> {
    let m = monat_parse(monat)?;
    let (_, beleg, alle) = posten(ctx, b, m).await?.ok_or_else(|| {
        Error::new(Code::Conflict, format!("{monat} is not settled; nothing is owed yet"))
            .de(format!(
                "{} ist nicht abgerechnet; es ist noch nichts zu zahlen.",
                Sprache::De.monat(m)
            ))
            .next("Settle the month first (lohnlauf.abrechnen).")
            .next_de("Zuerst den Monat abrechnen")
    })?;
    let p = alle.into_iter().find(|p| p.schluessel == schluessel).ok_or_else(|| {
        Error::new(Code::NotFound, format!("{monat} owes no item {schluessel}"))
            .de(format!("Im Monat gibt es keine Zahlung {schluessel}."))
    })?;
    Ok((m, beleg, p))
}

pub struct ZahlungVermerken;

impl Command for ZahlungVermerken {
    const NAME: &'static str = "lohn.zahlung_vermerken";
    const DESCRIPTION: &'static str = "Record that an item of a payroll month was paid, with the day of the payment: posts the payment Buchung (liability against the Bankkonto) with the Lohnjournal as Beleg. A payment dated before the run is valid. Warns zahlung_nach_faelligkeit after the due day.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = VermerkenPayload;
    type Output = ZahlungVermerkt;
    async fn handle(p: VermerkenPayload, ctx: &mut Ctx) -> Result<ZahlungVermerkt, Error> {
        let b = betrieb(ctx, p.betrieb_id).await?;
        let (m, beleg, x) = finden(ctx, b, &p.monat, &p.posten).await?;
        if x.bezahlt.is_some() {
            return Err(Error::new(Code::Conflict, "this item is recorded as paid already")
                .de("Diese Zahlung ist schon vermerkt.")
                .next("Take the recorded payment back first (lohn.zahlung_zuruecknehmen).")
                .next_de("Zuerst die vermerkte Zahlung zurücknehmen"));
        }
        let w = crate::befehle::werte(ctx, monatsende(m)).await?;
        let plan = journal::plan(ctx, b, p.datum, true).await?;
        let schuld = crate::befehle::konten(&w, &plan, &[x.gruppe.funktion()])?.remove(0).1;
        let (bank, _) = decuma_buchhaltung::zahlung::bank_konto(ctx, p.bankkonto_id).await?;
        let zeile = |konto: String, seite| JZeile {
            konto,
            seite,
            betrag: x.betrag,
            steuerschluessel: None,
            steuerschluessel_ab: None,
            rolle: None,
            meldedatum: None,
            bei_zahlung: false,
            leistung_meldedatum: None,
            kostenstelle_id: None,
        };
        let (buchung_id, _) = journal::buchen(
            ctx,
            &plan,
            Neu {
                betrieb: b,
                datum: p.datum,
                text: format!("Zahlung {} {}", x.empfaenger, p.monat),
                zeilen: vec![zeile(schuld, Seite::Soll), zeile(bank, Seite::Haben)],
                belege: vec![beleg],
                vorgang: None,
                storno_von: None,
                korrektur_von: None,
                erfassung: None,
            },
        )
        .await?;
        let id = Uuid::new_v4();
        sqlx::query(
            "insert into lohn_zahlung (mandant_id, id, betrieb_id, monat, schluessel, datum, betrag, buchung_id, angelegt_am)
             values ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
        )
        .bind(ctx.target.id())
        .bind(id)
        .bind(b)
        .bind(m)
        .bind(&x.schluessel)
        .bind(p.datum)
        .bind(x.betrag)
        .bind(buchung_id)
        .bind(ctx.now)
        .execute(ctx.db())
        .await?;
        if let Some(f) = x.faellig.filter(|f| p.datum > *f) {
            let (en, de) = if x.gruppe == Gruppe::Lohnsteuer {
                (
                    " The Finanzamt charges a Säumniszuschlag of 1 % of the overdue tax rounded down to 50 euro (without Kirchensteuer) for every month begun.",
                    " Das Finanzamt erhebt einen Säumniszuschlag von 1 % des auf 50 Euro abgerundeten rückständigen Steuerbetrags (ohne Kirchensteuer) für jeden angefangenen Monat.",
                )
            } else {
                ("", "")
            };
            ctx.warn(
                "zahlung_nach_faelligkeit",
                &format!("The payment of {} lies after its due day {f}.{en}", x.empfaenger),
                &format!(
                    "Die Zahlung an {} liegt nach dem Fälligkeitstag {}.{de}",
                    x.empfaenger,
                    f.format("%d.%m.%Y")
                ),
            );
        }
        Ok(ZahlungVermerkt {
            lohn_zahlung_id: id,
            buchung_id,
        })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "LohnZahlungZuruecknehmenPayload")]
pub struct ZuruecknehmenPayload {
    pub lohn_zahlung_id: Uuid,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "LohnZahlungZurueckgenommen")]
pub struct ZahlungZurueckgenommen {
    pub storno_id: Uuid,
}

pub struct ZahlungZuruecknehmen;

impl Command for ZahlungZuruecknehmen {
    const NAME: &'static str = "lohn.zahlung_zuruecknehmen";
    const DESCRIPTION: &'static str =
        "Take back a payment recorded with lohn.zahlung_vermerken: Storno of its Buchung; the item is open again.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = ZuruecknehmenPayload;
    type Output = ZahlungZurueckgenommen;
    async fn handle(p: ZuruecknehmenPayload, ctx: &mut Ctx) -> Result<ZahlungZurueckgenommen, Error> {
        let b: Option<Uuid> = sqlx::query_scalar("select buchung_id from lohn_zahlung where id = $1")
            .bind(p.lohn_zahlung_id)
            .fetch_optional(ctx.db())
            .await?;
        let b = b.ok_or_else(|| Error::new(Code::NotFound, "no such payment").de("Diese Zahlung gibt es nicht."))?;
        Ok(ZahlungZurueckgenommen {
            storno_id: journal::stornieren(ctx, b).await?.storno_id,
        })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "LohnZahlungsdateiPayload")]
pub struct DateiPayload {
    #[serde(default)]
    pub betrieb_id: Option<Uuid>,
    /// YYYY-MM
    pub monat: String,
    pub gruppe: Gruppe,
    /// The requested execution day.
    pub ausfuehrung: NaiveDate,
    #[serde(default)]
    pub bankkonto_id: Option<Uuid>,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "LohnZahlungsdatei")]
pub struct Zahlungsdatei {
    pub dateiname: String,
    /// ISO 20022 pain.001.001.09, UTF-8.
    pub inhalt: String,
    pub anzahl: usize,
    pub summe: Decimal,
}

fn fehlt(en: String, de: String, next_de: &str) -> Error {
    Error::new(Code::Validation, en).de(de).next(next_de).next_de(next_de)
}

pub struct DateiLesen;

impl Command for DateiLesen {
    const NAME: &'static str = "lohn.zahlungsdatei";
    const DESCRIPTION: &'static str = "The SEPA credit transfer file (pain.001.001.09) of the open items of one group of a payroll month, from a Bankkonto of the Mandant, for upload at the bank: net wages to each person, or the Lohnsteuer to the Finanzamt. The product initiates no payment.";
    const KIND: Kind = Kind::Query;
    type Payload = DateiPayload;
    type Output = Zahlungsdatei;
    async fn handle(p: DateiPayload, ctx: &mut Ctx) -> Result<Zahlungsdatei, Error> {
        let b = betrieb(ctx, p.betrieb_id).await?;
        let m = monat_parse(&p.monat)?;
        if p.gruppe == Gruppe::Beitraege {
            return Err(Error::new(
                Code::Validation,
                "A transfer file for the Einzugsstellen is not supported yet.",
            )
            .de("Eine Überweisungsdatei an die Einzugsstellen wird noch nicht unterstützt.")
            .next("Copy the amounts from Zahlungen and enter the transfer in online banking.")
            .next_de("Beträge unter Zahlungen kopieren und die Überweisung im Online-Banking anlegen"));
        }
        let (_, _, alle) = posten(ctx, b, m).await?.ok_or_else(|| {
            Error::new(Code::Conflict, format!("{} is not settled", p.monat))
                .de(format!("{} ist nicht abgerechnet.", Sprache::De.monat(m)))
                .next_de("Zuerst den Monat abrechnen")
        })?;
        let offen: Vec<Posten> = alle
            .into_iter()
            .filter(|x| x.gruppe == p.gruppe && x.bezahlt.is_none())
            .collect();
        if offen.is_empty() {
            return Err(
                Error::new(Code::Validation, "nothing of this group is open").de("In dieser Gruppe ist nichts offen.")
            );
        }
        let konto: Vec<(String, String)> = sqlx::query_as(
            "select name, iban from bankkonto where betrieb_id = $1 and geschlossen_am is null and ($2::uuid is null or id = $2)",
        )
        .bind(b)
        .bind(p.bankkonto_id)
        .fetch_all(ctx.db())
        .await?;
        let schuldner_iban = match konto.as_slice() {
            [(_, i)] => i.clone(),
            [] => {
                return Err(fehlt(
                    "no open Bankkonto to pay from".into(),
                    "Es gibt kein offenes Bankkonto, von dem gezahlt wird.".into(),
                    "Bankkonto anlegen",
                ));
            }
            _ => {
                return Err(Error::new(Code::Validation, "give bankkonto_id")
                    .de("Dieser Betrieb hat mehrere Bankkonten; gib bankkonto_id an."));
            }
        };
        let auftraggeber: String = sqlx::query_scalar("select anzeigename from mandant")
            .fetch_one(ctx.db())
            .await?;
        let monat_de = Sprache::De.monat(m);
        let mut ue = Vec::new();
        for x in &offen {
            let (iban, zweck) = match x.gruppe {
                Gruppe::Nettolohn => {
                    let id: Uuid = x.schluessel["nettolohn-".len()..].parse().map_err(internal)?;
                    let s: Option<Value> = sqlx::query_scalar(
                        "select daten from arbeitnehmer_stand where arbeitnehmer_id = $1 order by gueltig_ab desc, angelegt_am desc limit 1",
                    )
                    .bind(id)
                    .fetch_optional(ctx.db())
                    .await?;
                    let iban = s.and_then(|s| s["iban"].as_str().map(String::from)).ok_or_else(|| {
                        fehlt(
                            format!("{}: no IBAN recorded", x.empfaenger),
                            format!("{}: Es ist keine IBAN eingetragen.", x.empfaenger),
                            "IBAN der Person eintragen",
                        )
                    })?;
                    (iban, format!("Lohn/Gehalt {monat_de}"))
                }
                _ => {
                    let e = einstellungen(ctx, b, monatsende(m)).await?;
                    let st: Option<String> = sqlx::query_scalar("select steuernummer from mandant")
                        .fetch_one(ctx.db())
                        .await?;
                    let stnr = e.as_ref().and_then(|e| e.lohnsteuer_steuernummer.clone()).or(st);
                    let iban = e.and_then(|e| e.finanzamt_iban).ok_or_else(|| {
                        fehlt(
                            "no IBAN of the Finanzamt recorded".into(),
                            "Es ist keine IBAN des Finanzamts eingetragen.".into(),
                            "IBAN des Finanzamts in den Einstellungen der Lohnabrechnung eintragen",
                        )
                    })?;
                    let stnr = stnr.ok_or_else(|| {
                        fehlt(
                            "no Steuernummer for the Lohnsteuer recorded".into(),
                            "Es ist keine Steuernummer für die Lohnsteuer eingetragen.".into(),
                            "Steuernummer in den Einstellungen der Lohnabrechnung eintragen",
                        )
                    })?;
                    // kb verwaltung/steuerzahlungen-und-vorauszahlungen.md: Steuernummer, Steuerart and
                    // Zeitraum in the purpose of every tax payment (§ 225 AO).
                    (iban, format!("StNr {stnr} Lohnsteuer {}", m.format("%m/%Y")))
                }
            };
            ue.push(crate::sepa::Ueberweisung {
                empfaenger: x.empfaenger.clone(),
                iban,
                betrag: x.betrag,
                zweck,
                referenz: format!("LOHN-{}-{}", m.format("%Y%m"), ue.len() + 1),
            });
        }
        let kuerzel = match p.gruppe {
            Gruppe::Nettolohn => "NETTO",
            _ => "LST",
        };
        let inhalt = crate::sepa::pain001(&crate::sepa::Sammler {
            kennung: format!("LOHN-{}-{kuerzel}", m.format("%Y-%m")),
            erstellt: ctx.now.naive_utc(),
            auftraggeber,
            iban: schuldner_iban,
            ausfuehrung: p.ausfuehrung,
            posten: ue,
        })?;
        Ok(Zahlungsdatei {
            dateiname: format!("sepa-lohn-{}-{}.xml", p.monat, kuerzel.to_lowercase()),
            anzahl: offen.len(),
            summe: offen.iter().map(|x| x.betrag).sum(),
            inhalt,
        })
    }
}
