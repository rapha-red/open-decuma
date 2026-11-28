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

/// Who collects the contributions of a Beitragsnachweis.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kreis {
    Krankenkasse,
    /// The Minijob-Zentrale for the Minijobs.
    Minijob,
    /// The Knappschaft as Krankenkasse of employees subject to insurance; paid to the account of
    /// the Minijob-Zentrale.
    Knappschaft,
}

/// An Einzugsstelle with what its payment needs (kb lohn/sozialversicherung-beitraege.md,
/// "Zahlung an die Einzugsstelle: Weg, Bankverbindung, Verwendungszweck").
pub struct Einzugsstelle {
    pub name: String,
    /// Land of the seat of its Hauptverwaltung (Bankarbeitstage).
    pub sitz: Option<fristen::Land>,
    pub kreis: Kreis,
    /// Entered by the person for a Krankenkasse; rule data for the Minijob-Zentrale.
    pub iban: Option<String>,
    pub lastschriftmandat: bool,
}

/// The purpose of the transfer of the net wage.
pub fn zweck_nettolohn(m: NaiveDate) -> String {
    format!("Lohn/Gehalt {}", Sprache::De.monat(m))
}

/// The purpose of a tax payment: Steuernummer, Steuerart and Zeitraum (§ 225 AO; kb
/// verwaltung/steuerzahlungen-und-vorauszahlungen.md).
pub fn zweck_lohnsteuer(steuernummer: &str, m: NaiveDate) -> String {
    format!("StNr {steuernummer} Lohnsteuer {}", m.format("%m/%Y"))
}

/// The purpose proposed for the contributions of a month: "<Betriebsnummer> <Monat Jahr>", at the
/// account of the Minijob-Zentrale marked FKMJ or FKAG when both groups are paid there.
pub fn zweck_beitraege(betriebsnummer: &str, kreis: Kreis, beide: bool, m: NaiveDate) -> String {
    let k = match (beide, kreis) {
        (true, Kreis::Minijob) => "FKMJ ",
        (true, Kreis::Knappschaft) => "FKAG ",
        _ => "",
    };
    format!("{betriebsnummer} {k}{}", Sprache::De.monat(m))
}

pub enum Weg {
    Ueberweisung {
        empfaenger: String,
        iban: String,
    },
    /// Collected by mandate on the due day: nothing is transferred.
    Lastschrift,
}

/// How the contributions reach an Einzugsstelle. Without an account and without a mandate the
/// transfer to this Einzugsstelle is refused with what the person needs to pay it by hand; no
/// account is estimated.
pub fn weg(
    w: &crate::werte::Werte,
    e: &Einzugsstelle,
    betrag: Decimal,
    faellig: Option<NaiveDate>,
    zweck: Option<&str>,
) -> Result<Weg, Error> {
    if e.lastschriftmandat {
        return Ok(Weg::Lastschrift);
    }
    if e.kreis != Kreis::Krankenkasse {
        return Ok(Weg::Ueberweisung {
            empfaenger: format!("{} (Minijob-Zentrale)", w.s("sv.minijob_zentrale.kontoinhaber")?),
            iban: w.s("sv.minijob_zentrale.iban")?,
        });
    }
    match &e.iban {
        Some(i) => Ok(Weg::Ueberweisung {
            empfaenger: e.name.clone(),
            iban: i.clone(),
        }),
        None => {
            let tag = faellig.map(|f| f.format("%d.%m.%Y").to_string());
            Err(Error::new(
                Code::Validation,
                format!(
                    "For {} neither a bank account nor a direct debit mandate is recorded: no transfer to it is created (amount {betrag}, due {}{}).",
                    e.name,
                    faellig.map(|f| f.to_string()).unwrap_or("-".into()),
                    zweck.map(|z| format!(", purpose {z}")).unwrap_or_default()
                ),
            )
            .de(format!(
                "Für {} ist weder eine Bankverbindung noch ein Lastschriftmandat eingetragen. Die Überweisung an diese Kasse wird nicht erzeugt; Betrag {}, fällig {}{}.",
                e.name,
                Sprache::De.eur(betrag),
                tag.as_deref().unwrap_or("laut Veröffentlichung der Kasse"),
                zweck.map(|z| format!(", Verwendungszweck „{z}“")).unwrap_or_default()
            ))
            .next("Enter the bank account the Kasse publishes for contributions, or record its direct debit mandate (krankenkasse.create).")
            .next_de("Bankverbindung aus der Veröffentlichung der Kasse eintragen oder das Lastschriftmandat vermerken"))
        }
    }
}

#[derive(Clone, Serialize, schemars::JsonSchema)]
#[schemars(rename = "LohnBezahlt")]
pub struct Bezahlt {
    pub lohn_zahlung_id: Uuid,
    #[serde(rename = "date")]
    pub datum: NaiveDate,
    #[serde(rename = "amount")]
    pub betrag: Decimal,
    pub buchung_id: Uuid,
    /// The Bankumsatz linked to the payment Buchung.
    #[serde(rename = "bank_transaction_id")]
    pub bankumsatz_id: Option<Uuid>,
}

#[derive(Clone, Serialize, schemars::JsonSchema)]
#[schemars(rename = "LohnZahlungKandidat")]
pub struct Kandidat {
    #[serde(rename = "bank_transaction_id")]
    pub bankumsatz_id: Uuid,
    #[serde(rename = "posting_date", alias = "buchungstag")]
    pub buchungstag: NaiveDate,
}

#[derive(Clone, Serialize, schemars::JsonSchema)]
#[schemars(rename = "LohnZahlungsposten")]
pub struct Posten {
    /// Stable key of the item within the month: `nettolohn-<arbeitnehmer_id>`, `lohnsteuer`,
    /// `beitraege-<Einzugsstelle>`.
    pub schluessel: String,
    #[serde(rename = "group")]
    pub gruppe: Gruppe,
    pub empfaenger: String,
    #[serde(rename = "amount")]
    pub betrag: Decimal,
    /// None when the day cannot be computed (`regel` says why).
    #[serde(rename = "due")]
    pub faellig: Option<NaiveDate>,
    /// The rule behind the day, in words with its norm.
    #[serde(rename = "rule")]
    pub regel: String,
    /// The account the transfer goes to, when known.
    pub iban: Option<String>,
    /// The proposed purpose; the transfer file takes another one per item.
    #[serde(rename = "remittance_info", alias = "verwendungszweck")]
    pub verwendungszweck: Option<String>,
    /// Collected by mandate on the due day: no transfer; open until the debit is matched.
    pub lastschrift: bool,
    /// Why no transfer can be created for this item, with the next step.
    #[serde(rename = "notice")]
    pub hinweis: Option<String>,
    /// The one open Bankumsatz that pays this item (same amount, outgoing), to match.
    #[serde(rename = "candidate")]
    pub kandidat: Option<Kandidat>,
    #[serde(rename = "paid")]
    pub bezahlt: Option<Bezahlt>,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "LohnZahlungen")]
pub struct Zahlungen {
    #[serde(rename = "month")]
    pub monat: String,
    /// False while the month is not settled: nothing is owed yet.
    pub abgerechnet: bool,
    pub lohnzahlung: Option<NaiveDate>,
    pub posten: Vec<Posten>,
    /// The sum of `posten`.
    pub total: Decimal,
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

/// An Einzugsstelle by its key in the Beitragsnachweise (Betriebsnummer, or the Minijob-Zentrale
/// with its seat and account from rule data), in its state on `tag`.
pub(crate) async fn einzugsstelle(
    ctx: &mut Ctx,
    key: &str,
    w: &crate::werte::Werte,
    tag: NaiveDate,
    minijob_lastschrift: bool,
) -> Result<Einzugsstelle, Error> {
    let land = |s: String| serde_json::from_value::<fristen::Land>(Value::String(s)).ok();
    if key == "Minijob-Zentrale" {
        return Ok(Einzugsstelle {
            name: key.into(),
            sitz: w.s("sv.sitz_minijob_zentrale").ok().and_then(land),
            kreis: Kreis::Minijob,
            iban: None,
            lastschriftmandat: minijob_lastschrift,
        });
    }
    let r: Option<(String, String, Option<String>, bool, bool)> = sqlx::query_as(
        "select name, sitz_land, iban, lastschriftmandat, knappschaft from krankenkasse where betriebsnummer = $1
          order by gueltig_ab <= $2 desc, gueltig_ab desc, angelegt_am desc limit 1",
    )
    .bind(key)
    .bind(tag)
    .fetch_optional(ctx.db())
    .await?;
    Ok(match r {
        Some((name, l, iban, lastschriftmandat, kn)) => Einzugsstelle {
            name,
            sitz: land(l),
            kreis: if kn { Kreis::Knappschaft } else { Kreis::Krankenkasse },
            iban,
            lastschriftmandat,
        },
        None => Einzugsstelle {
            name: key.into(),
            sitz: None,
            kreis: Kreis::Krankenkasse,
            iban: None,
            lastschriftmandat: false,
        },
    })
}

/// The IBAN in the newest state of an Arbeitnehmer.
pub(crate) async fn iban_person(ctx: &mut Ctx, id: Uuid) -> Result<Option<String>, Error> {
    // Set by employee.set_bank_details; a state from before it may still carry one.
    let gesetzt: Option<Option<String>> = sqlx::query_scalar(
        "select iban from arbeitnehmer_bankverbindung where arbeitnehmer_id = $1 order by nr desc limit 1",
    )
    .bind(id)
    .fetch_optional(ctx.db())
    .await?;
    if let Some(i) = gesetzt {
        return Ok(i);
    }
    let s: Option<Value> = sqlx::query_scalar(
        "select daten from arbeitnehmer_stand where arbeitnehmer_id = $1 order by gueltig_ab desc, nr desc limit 1",
    )
    .bind(id)
    .fetch_optional(ctx.db())
    .await?;
    Ok(s.and_then(|s| s["iban"].as_str().map(String::from)))
}

fn text(sp: Sprache, e: &Error) -> String {
    match sp {
        Sprache::De => e.message_de.clone().unwrap_or_else(|| e.message.clone()),
        _ => e.message.clone(),
    }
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
    let es = einstellungen(ctx, b, ende).await?;
    let neu = |schluessel: String, gruppe, empfaenger: String, betrag, faellig, regel: &str| Posten {
        schluessel,
        gruppe,
        empfaenger,
        betrag,
        faellig,
        regel: regel.into(),
        iban: None,
        verwendungszweck: None,
        lastschrift: false,
        hinweis: None,
        kandidat: None,
        bezahlt: None,
    };
    let mut out = Vec::new();
    let personen: Vec<(Uuid, i32, String)> =
        sqlx::query_as("select id, personalnummer, name from arbeitnehmer where betrieb_id = $1")
            .bind(b)
            .fetch_all(ctx.db())
            .await?;
    for a in e["abrechnungen"].as_array().into_iter().flatten() {
        // The Auszahlungsbetrag (net pay plus a Zuschuss paid out); runs stored before it: the net pay.
        let netto = d(if a["auszahlung"].is_null() {
            &a["nettolohn"]
        } else {
            &a["auszahlung"]
        });
        let Some((id, _, name)) = personen.iter().find(|p| Some(p.1 as i64) == a["nr"].as_i64()) else {
            continue;
        };
        if netto > Decimal::ZERO {
            let mut x = neu(
                format!("nettolohn-{id}"),
                Gruppe::Nettolohn,
                name.clone(),
                netto,
                Some(lohnzahlung),
                sp.pick(
                    "the day of the Lohnzahlung given when the month was settled",
                    "der Tag der Lohnzahlung, den du beim Abrechnen angegeben hast",
                ),
            );
            x.iban = iban_person(ctx, *id).await?;
            x.verwendungszweck = Some(zweck_nettolohn(m));
            out.push(x);
        }
    }
    // Firmenzahler: one item per Versorgungswerk with the whole contributions (kb lohnkonten-skr03-
    // skr04.md, case lohn-konten-004); its due day is in the Satzung of the Versorgungswerk.
    let mut werke: std::collections::BTreeMap<String, Decimal> = Default::default();
    for a in e["abrechnungen"].as_array().into_iter().flatten() {
        if let Some(n) = a["versorgungswerk"]["name"].as_str() {
            *werke.entry(n.into()).or_default() += d(&a["versorgungswerk"]["amount"]);
        }
    }
    for (name, betrag) in werke {
        out.push(neu(
            format!("versorgungswerk-{name}"),
            Gruppe::Beitraege,
            name,
            betrag,
            None,
            sp.pick(
                "the day the Satzung of the Versorgungswerk sets",
                "der Tag, den die Satzung des Versorgungswerks bestimmt",
            ),
        ));
    }
    let lst = e["lohnsteuer_anmeldung"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|k| k[0] == "83")
        .map(|k| d(&k[1]))
        .unwrap_or_default();
    if lst > Decimal::ZERO {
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
        let st: Option<String> = sqlx::query_scalar("select steuernummer from mandant")
            .fetch_one(ctx.db())
            .await?;
        let stnr = es.as_ref().and_then(|e| e.lohnsteuer_steuernummer.clone()).or(st);
        let mut x = neu(
            "lohnsteuer".into(),
            Gruppe::Lohnsteuer,
            es.as_ref()
                .and_then(|e| e.lohnsteuer_finanzamt.clone())
                .unwrap_or_else(|| "Finanzamt".into()),
            lst,
            faellig,
            regel,
        );
        x.iban = es.as_ref().and_then(|e| e.finanzamt_iban.clone());
        x.verwendungszweck = stnr.map(|n| zweck_lohnsteuer(&n, m));
        out.push(x);
    }
    let kalender = fristen::kalender(ctx).await?;
    let minijob_lastschrift = es.as_ref().is_some_and(|e| e.minijob_lastschriftmandat);
    let mut stellen = vec![];
    // Under a Beitragsschätzung the month owes its estimate plus the Restbeitrag of the previous one.
    let schaetzung = crate::schaetzung::schaetzung(ctx, b, m).await?;
    for (key, felder) in e["beitragsnachweise"].as_object().into_iter().flatten() {
        let summe = felder
            .as_array()
            .into_iter()
            .flatten()
            .find(|f| f[0] == "Gesamtsumme")
            .map(|f| d(&f[1]))
            .unwrap_or_default();
        let summe = schaetzung
            .lines
            .iter()
            .find(|l| l.einzugsstelle == *key)
            .and_then(|l| l.estimate.map(|x| x + l.restbeitrag_previous_month))
            .unwrap_or(summe);
        if summe > Decimal::ZERO {
            stellen.push((
                key.clone(),
                summe,
                einzugsstelle(ctx, key, &w, ende, minijob_lastschrift).await?,
            ));
        }
    }
    // Minijob and Knappschaft contributions paid to the same account are told apart (FKMJ, FKAG).
    let beide = [Kreis::Minijob, Kreis::Knappschaft]
        .iter()
        .all(|k| stellen.iter().any(|s| s.2.kreis == *k));
    let bnr = es.as_ref().and_then(|e| e.betriebsnummer.clone());
    for (key, summe, st) in stellen {
        let faellig = st
            .sitz
            .and_then(|l| fristen::sv_termine(m, &kalender, l).ok().map(|t| t.faellig));
        let zweck = bnr.as_deref().map(|n| zweck_beitraege(n, st.kreis, beide, m));
        let mut x = neu(
            format!("beitraege-{key}"),
            Gruppe::Beitraege,
            st.name.clone(),
            summe,
            faellig,
            match faellig {
                Some(_) => sp.pick(
                    "the third-last Bankarbeitstag of the month at the seat of the Einzugsstelle (§ 23 Abs. 1 Satz 2 SGB IV)",
                    "drittletzter Bankarbeitstag des Monats am Sitz der Einzugsstelle (§ 23 Abs. 1 Satz 2 SGB IV)",
                ),
                None => sp.pick(
                    "the third-last Bankarbeitstag of the month at the seat of the Einzugsstelle; take the day from the published dates of the Einzugsstelle",
                    "drittletzter Bankarbeitstag des Monats am Sitz der Einzugsstelle; den Tag aus den veröffentlichten Terminen der Einzugsstelle übernehmen",
                ),
            },
        );
        match weg(&w, &st, summe, faellig, zweck.as_deref()) {
            Ok(Weg::Lastschrift) => x.lastschrift = true,
            Ok(Weg::Ueberweisung { empfaenger, iban }) => {
                x.empfaenger = empfaenger;
                x.iban = Some(iban);
            }
            Err(f) => x.hinweis = Some(text(sp, &f)),
        }
        if zweck.is_none() && !x.lastschrift && x.hinweis.is_none() {
            x.hinweis = Some(
                sp.pick(
                    "The purpose names the Betriebsnummer of the Betrieb: enter it in the payroll settings.",
                    "Der Verwendungszweck nennt die Betriebsnummer des Betriebs: trag sie in den Lohneinstellungen ein.",
                )
                .into(),
            );
        }
        x.verwendungszweck = zweck;
        if schaetzung.procedure.is_some() {
            x.regel.push_str(sp.pick(
                "; the amount is the Beitragsschätzung of the month plus the Restbeitrag of the previous month (contribution_estimate.get)",
                "; der Betrag ist die Beitragsschätzung des Monats zuzüglich des Restbeitrags aus dem Vormonat",
            ));
        }
        out.push(x);
    }
    let bezahlt: Vec<(Uuid, String, NaiveDate, Decimal, Uuid, Option<Uuid>)> = sqlx::query_as(
        "select z.id, z.schluessel, z.datum, z.betrag, z.buchung_id,
                (select o.umsatz_id from zuordnung o where o.buchung_id = z.buchung_id
                   and not exists (select 1 from zuordnung_loesung l where l.zuordnung_id = o.id) limit 1)
           from lohn_zahlung z
          where z.betrieb_id = $1 and z.monat = $2
            and not exists (select 1 from buchung s where s.storno_von = z.buchung_id)",
    )
    .bind(b)
    .bind(m)
    .fetch_all(ctx.db())
    .await?;
    let offen = decuma_buchhaltung::abgleich::offene(ctx).await?;
    for p in &mut out {
        p.bezahlt = bezahlt.iter().find(|z| z.1 == p.schluessel).map(|z| Bezahlt {
            lohn_zahlung_id: z.0,
            datum: z.2,
            betrag: z.3,
            buchung_id: z.4,
            bankumsatz_id: z.5,
        });
        if p.bezahlt.is_some() {
            continue;
        }
        // The one outgoing Bankumsatz of this amount (a transfer or the debit of a mandate); with
        // several, the one whose purpose names the item's purpose.
        let gleich: Vec<_> = offen.iter().filter(|u| -u.betrag == p.betrag).collect();
        let norm = |s: &str| {
            s.chars()
                .filter(|c| c.is_alphanumeric())
                .collect::<String>()
                .to_lowercase()
        };
        let passend: Vec<_> = match gleich.as_slice() {
            [_] => gleich,
            _ => gleich
                .into_iter()
                .filter(|u| {
                    p.verwendungszweck
                        .as_deref()
                        .is_some_and(|z| norm(&u.verwendungszweck).contains(&norm(z)))
                })
                .collect(),
        };
        if let [u] = passend.as_slice() {
            p.kandidat = Some(Kandidat {
                bankumsatz_id: u.umsatz_id,
                buchungstag: u.buchungstag,
            });
        }
    }
    Ok(Some((lohnzahlung, beleg, out)))
}

/// The open payment items of every settled month of a Betrieb due up to `bis` (Liquidität: an item
/// counts as an outflow until its payment is recorded or matched).
// ponytail: reads every settled month and the open Bankumsätze per month; a stored item table if
// Liquidität gets slow for many years of payroll.
pub async fn offene_posten(ctx: &mut Ctx, b: Uuid, bis: NaiveDate) -> Result<Vec<(NaiveDate, Posten)>, Error> {
    let monate: Vec<NaiveDate> = sqlx::query_scalar(
        "select distinct l.monat from lohnlauf l where l.betrieb_id = $1
           and not exists (select 1 from lohnlauf_korrektur k where k.lohnlauf_id = l.id) order by 1",
    )
    .bind(b)
    .fetch_all(ctx.db())
    .await?;
    let mut out = vec![];
    for m in monate {
        if let Some((_, _, p)) = posten(ctx, b, m).await? {
            out.extend(
                p.into_iter()
                    .filter(|x| x.bezahlt.is_none() && x.faellig.is_some_and(|f| f <= bis))
                    .map(|x| (m, x)),
            );
        }
    }
    Ok(out)
}

pub struct ZahlungenLesen;

impl Command for ZahlungenLesen {
    const NAME: &'static str = "payroll.payments";
    const DESCRIPTION: &'static str = "What the settled payroll month owes: the net wage per person, the Lohnsteuer with Solidaritätszuschlag and Kirchensteuer to the Finanzamt, the contributions and Umlagen per Einzugsstelle; each with amount, due day, the rule behind the day and whether it is recorded as paid.";
    const KIND: Kind = Kind::Query;
    type Payload = MonatPayload;
    type Output = Zahlungen;
    async fn handle(p: MonatPayload, ctx: &mut Ctx) -> Result<Zahlungen, Error> {
        let b = betrieb(ctx, p.betrieb_id).await?;
        let m = monat_parse(&p.monat)?;
        let r = posten(ctx, b, m).await?;
        let (lohnzahlung, posten) = r.map_or((None, vec![]), |r| (Some(r.0), r.2));
        Ok(Zahlungen {
            monat: p.monat,
            abgerechnet: lohnzahlung.is_some(),
            lohnzahlung,
            total: posten.iter().map(|p| p.betrag).sum(),
            posten,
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
    #[serde(rename = "month")]
    pub monat: String,
    /// The `schluessel` of the item (payroll.payments).
    pub posten: String,
    /// The day of the payment (value date); never assumed. Without it, `bankumsatz_id` gives it.
    #[serde(default)]
    #[serde(rename = "date")]
    pub datum: Option<NaiveDate>,
    #[serde(default)]
    #[serde(rename = "bank_account_id")]
    pub bankkonto_id: Option<Uuid>,
    /// The Bankumsatz that pays the item (a transfer or the debit of a mandate): the payment is
    /// posted on its booking day from its Bankkonto and linked to it, like an Offener Posten.
    #[serde(default)]
    #[serde(rename = "bank_transaction_id")]
    pub bankumsatz_id: Option<Uuid>,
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
            .next("Settle the month first (payroll_run.finalize).")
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
    const NAME: &'static str = "payroll.record_payment";
    const DESCRIPTION: &'static str = "Record that an item of a payroll month was paid, with the day of the payment or the Bankumsatz that paid it (same amount, outgoing; also the debit of a mandate): posts the payment Buchung (liability against the Bankkonto) with the Lohnjournal as Beleg and links the Bankumsatz. A payment dated before the run is valid. Warns zahlung_nach_faelligkeit after the due day.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = VermerkenPayload;
    type Output = ZahlungVermerkt;
    async fn handle(p: VermerkenPayload, ctx: &mut Ctx) -> Result<ZahlungVermerkt, Error> {
        let b = betrieb(ctx, p.betrieb_id).await?;
        let (m, beleg, x) = finden(ctx, b, &p.monat, &p.posten).await?;
        if x.bezahlt.is_some() {
            return Err(Error::new(Code::Conflict, "this item is recorded as paid already")
                .de("Diese Zahlung ist schon vermerkt.")
                .next("Take the recorded payment back first (payroll.roll_back_payment).")
                .next_de("Zuerst die vermerkte Zahlung zurücknehmen"));
        }
        let umsatz = match p.bankumsatz_id {
            Some(u) => Some(
                decuma_buchhaltung::abgleich::offene(ctx)
                    .await?
                    .into_iter()
                    .find(|x| x.umsatz_id == u)
                    .ok_or_else(|| {
                        Error::new(Code::Conflict, "this Bankumsatz is linked already or does not exist")
                            .de("Dieser Bankumsatz ist schon zugeordnet oder existiert nicht.")
                            .next("Undo the link first (bank_transaction.unassign).")
                            .next_de("Zuordnung lösen")
                    })?,
            ),
            None => None,
        };
        if let Some(u) = &umsatz
            && -u.betrag != x.betrag
        {
            return Err(Error::new(
                Code::Validation,
                format!(
                    "the Bankumsatz {} is not the payment {} of {}",
                    u.betrag, x.betrag, x.empfaenger
                ),
            )
            .de(format!(
                "Der Bankumsatz über {} ist nicht die Zahlung über {} an {}.",
                Sprache::De.eur(u.betrag),
                Sprache::De.eur(x.betrag),
                x.empfaenger
            )));
        }
        let datum = match (&umsatz, p.datum) {
            (Some(u), _) => u.buchungstag,
            (None, Some(d)) => d,
            (None, None) => {
                return Err(Error::new(
                    Code::Validation,
                    "give the day of the payment (datum) or the Bankumsatz",
                )
                .de("Gib den Tag der Zahlung oder den Bankumsatz an."));
            }
        };
        let w = crate::befehle::werte(ctx, monatsende(m)).await?;
        let plan = journal::plan(ctx, b, datum, true).await?;
        let schuld = crate::befehle::konten(&w, &plan, &[x.gruppe.funktion()])?.remove(0).1;
        let (bank, _) =
            decuma_buchhaltung::zahlung::bank_konto(ctx, umsatz.as_ref().map(|u| u.bankkonto_id).or(p.bankkonto_id))
                .await?;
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
                datum,
                text: format!("Zahlung {} {}", x.empfaenger, p.monat),
                zeilen: vec![zeile(schuld, Seite::Soll), zeile(bank, Seite::Haben)],
                belege: std::iter::once(beleg)
                    .chain(umsatz.as_ref().map(|u| u.beleg_id))
                    .collect(),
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
        .bind(datum)
        .bind(x.betrag)
        .bind(buchung_id)
        .bind(ctx.now)
        .execute(ctx.db())
        .await?;
        if let Some(u) = &umsatz {
            decuma_buchhaltung::abgleich::an_buchung(ctx, u.umsatz_id, buchung_id).await?;
        }
        if let Some(f) = x.faellig.filter(|f| datum > *f) {
            let (en, de) = if x.gruppe == Gruppe::Lohnsteuer {
                (
                    " The Finanzamt charges a Säumniszuschlag of 1 % of the overdue tax rounded down to 50 euro (without Kirchensteuer) for every month begun.",
                    " Das Finanzamt erhebt einen Säumniszuschlag von 1 % des auf 50 Euro abgerundeten rückständigen Steuerbetrags (ohne Kirchensteuer) für jeden angefangenen Monat.",
                )
            } else {
                ("", "")
            };
            ctx.warn(
                "payment_after_due_date",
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
    const NAME: &'static str = "payroll.roll_back_payment";
    const DESCRIPTION: &'static str =
        "Take back a payment recorded with payroll.record_payment: Storno of its Buchung; the item is open again.";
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
    #[serde(rename = "month")]
    pub monat: String,
    #[serde(rename = "group")]
    pub gruppe: Gruppe,
    /// The requested execution day.
    pub ausfuehrung: NaiveDate,
    #[serde(default)]
    #[serde(rename = "bank_account_id")]
    pub bankkonto_id: Option<Uuid>,
    /// Another purpose per item (`schluessel` of payroll.payments) instead of the proposed one.
    #[serde(default)]
    pub verwendungszwecke: std::collections::BTreeMap<String, String>,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "LohnNichtUeberwiesen")]
pub struct NichtErzeugt {
    pub schluessel: String,
    pub empfaenger: String,
    #[serde(rename = "amount")]
    pub betrag: Decimal,
    #[serde(rename = "due")]
    pub faellig: Option<NaiveDate>,
    #[serde(rename = "remittance_info", alias = "verwendungszweck")]
    pub verwendungszweck: Option<String>,
    /// Why, with the next step.
    #[serde(rename = "reason")]
    pub grund: String,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "LohnZahlungsdatei")]
pub struct Zahlungsdatei {
    #[serde(rename = "file_name")]
    pub dateiname: String,
    /// ISO 20022 pain.001.001.09, UTF-8.
    #[serde(rename = "content")]
    pub inhalt: String,
    #[serde(rename = "count")]
    pub anzahl: usize,
    #[serde(rename = "total")]
    pub summe: Decimal,
    /// Contributions of an Einzugsstelle without account and without mandate: not in the file.
    pub nicht_erzeugt: Vec<NichtErzeugt>,
}

fn fehlt(en: String, de: String, next_de: &str) -> Error {
    Error::new(Code::Validation, en).de(de).next(next_de).next_de(next_de)
}

pub struct DateiLesen;

impl Command for DateiLesen {
    const NAME: &'static str = "payroll.payment_file";
    const DESCRIPTION: &'static str = "The SEPA credit transfer file (pain.001.001.09) of the open items of one group of a payroll month, from a Bankkonto of the Mandant, for upload at the bank: net wages to each person, the Lohnsteuer to the Finanzamt, or the contributions to each Einzugsstelle without a direct debit mandate (purpose \"<Betriebsnummer> <Monat Jahr>\", changeable per item). An Einzugsstelle without account is left out and listed with amount, due day and purpose. The product initiates no payment.";
    const KIND: Kind = Kind::Query;
    type Payload = DateiPayload;
    type Output = Zahlungsdatei;
    async fn handle(p: DateiPayload, ctx: &mut Ctx) -> Result<Zahlungsdatei, Error> {
        let b = betrieb(ctx, p.betrieb_id).await?;
        let m = monat_parse(&p.monat)?;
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
        let mut ue = Vec::new();
        let mut nicht_erzeugt = Vec::new();
        let mut lastschrift = 0;
        for x in &offen {
            let zweck = p
                .verwendungszwecke
                .get(&x.schluessel)
                .cloned()
                .or(x.verwendungszweck.clone());
            let fehler = match (x.gruppe, &x.iban, &zweck) {
                (Gruppe::Beitraege, _, _) if x.lastschrift => {
                    lastschrift += 1;
                    continue;
                }
                (_, Some(_), Some(_)) => None,
                (Gruppe::Nettolohn, None, _) => {
                    return Err(fehlt(
                        format!("{}: no IBAN recorded", x.empfaenger),
                        format!("{}: Es ist keine IBAN eingetragen.", x.empfaenger),
                        "IBAN der Person eintragen",
                    ));
                }
                (Gruppe::Lohnsteuer, None, _) => {
                    return Err(fehlt(
                        "no IBAN of the Finanzamt recorded".into(),
                        "Es ist keine IBAN des Finanzamts eingetragen.".into(),
                        "IBAN des Finanzamts in den Einstellungen der Lohnabrechnung eintragen",
                    ));
                }
                (Gruppe::Lohnsteuer, _, None) => {
                    return Err(fehlt(
                        "no Steuernummer for the Lohnsteuer recorded".into(),
                        "Es ist keine Steuernummer für die Lohnsteuer eingetragen.".into(),
                        "Steuernummer in den Einstellungen der Lohnabrechnung eintragen",
                    ));
                }
                (Gruppe::Beitraege, _, _) => x.hinweis.clone(),
                (Gruppe::Nettolohn, _, None) => None,
            };
            if let Some(grund) = fehler {
                nicht_erzeugt.push(NichtErzeugt {
                    schluessel: x.schluessel.clone(),
                    empfaenger: x.empfaenger.clone(),
                    betrag: x.betrag,
                    faellig: x.faellig,
                    verwendungszweck: zweck,
                    grund,
                });
                continue;
            }
            ue.push(crate::sepa::Ueberweisung {
                ausfuehrung: p.ausfuehrung,
                empfaenger: x.empfaenger.clone(),
                iban: x.iban.clone().unwrap_or_default(),
                betrag: x.betrag,
                zweck: zweck.unwrap_or_default(),
                referenz: format!("LOHN-{}-{}", m.format("%Y%m"), ue.len() + 1),
            });
        }
        if ue.is_empty() {
            return Err(match nicht_erzeugt.first() {
                Some(n) if p.gruppe == Gruppe::Beitraege => Error::new(Code::Validation, n.grund.clone())
                    .de(n.grund.clone())
                    .next("Enter the bank account the Kasse publishes for contributions, or record its direct debit mandate (krankenkasse.create).")
                    .next_de("Bankverbindung aus der Veröffentlichung der Kasse eintragen oder das Lastschriftmandat vermerken"),
                Some(n) => Error::new(Code::Validation, n.grund.clone()).de(n.grund.clone()),
                None if lastschrift > 0 => Error::new(
                    Code::Validation,
                    "every open contribution is collected by direct debit; there is nothing to transfer",
                )
                .de("Jeder offene Beitrag wird per Lastschrift eingezogen; es gibt nichts zu überweisen."),
                None => Error::new(Code::Validation, "nothing to transfer").de("Es gibt nichts zu überweisen."),
            });
        }
        let kuerzel = match p.gruppe {
            Gruppe::Nettolohn => "NETTO",
            Gruppe::Lohnsteuer => "LST",
            Gruppe::Beitraege => "SV",
        };
        let summe = ue.iter().map(|x| x.betrag).sum();
        let anzahl = ue.len();
        // A new MsgId for every file (the bank may refuse a file it has seen).
        let inhalt = crate::sepa::pain001(&crate::sepa::Datei {
            kennung: format!("LOHN-{}-{kuerzel}-{}", m.format("%Y%m"), ctx.now.format("%Y%m%d%H%M%S")),
            erstellt: ctx.now.naive_utc(),
            auftraggeber,
            iban: schuldner_iban,
            posten: ue,
        })?;
        if !nicht_erzeugt.is_empty() {
            ctx.warn(
                "bank_transfer_not_generated",
                &format!("{} item(s) are not in the file; see nicht_erzeugt.", nicht_erzeugt.len()),
                &format!(
                    "{} Zahlung(en) sind nicht in der Datei; Betrag, Fälligkeit und Verwendungszweck stehen in der Liste.",
                    nicht_erzeugt.len()
                ),
            );
        }
        Ok(Zahlungsdatei {
            dateiname: format!("sepa-lohn-{}-{}.xml", p.monat, kuerzel.to_lowercase()),
            anzahl,
            summe,
            inhalt,
            nicht_erzeugt,
        })
    }
}
