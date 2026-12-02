//! Reports 1 (issue #129, ADR 0032): the Auswertungen computed from the Journal on every read
//! (Summen- und Saldenliste, GuV and Bilanz as trees of §§ 266, 275 HGB, BWA, Kostenstellen,
//! Liquidität, Übersicht), the Verlauf of the Command-Log and the search. Nothing here is stored.
//! Contract: `https://decuma.de/en/docs/developers/app-contract`, section "Reports 1".

use std::collections::BTreeMap;

use chrono::{Datelike, Duration, NaiveDate};
use decuma_buchhaltung::journal::{self, Plan, Seite};
use decuma_buchhaltung::regeln::{self, PositionRegel};
use decuma_commands::liste::{Format, Listenabfrage, csv_text};
use decuma_commands::{Code, Command, Ctx, Entry, Error, Kind, entry};
use decuma_core::{Betrag, Uuid};
use decuma_mandant::mandant::Gewinnermittlung;
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub mod pruefung;
pub mod seiten;
pub mod suche;
pub mod verlauf;
pub mod wissen;

pub fn commands() -> Vec<Entry> {
    vec![
        entry::<Susa>(),
        entry::<Guv>(),
        entry::<Bilanz>(),
        entry::<Bwa>(),
        entry::<Kostenstellen>(),
        entry::<Liquiditaet>(),
        entry::<Uebersicht>(),
        entry::<verlauf::VerlaufListe>(),
        entry::<verlauf::VerlaufLesen>(),
        entry::<suche::Suche>(),
        entry::<pruefung::VerfahrensdokumentationExportieren>(),
        entry::<pruefung::PruefungExportieren>(),
    ]
}

pub(crate) use decuma_commands::internal;

// ---------- the query shape ----------

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Form {
    /// Every level of the statutory layout.
    #[default]
    Gross,
    /// § 266 Abs. 1 Satz 3, § 276 HGB.
    Klein,
    /// § 266 Abs. 1 Satz 4, § 275 Abs. 5 HGB.
    Kleinst,
}

/// One query shape for every report.
#[derive(Clone, Debug, Default, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Berichtsabfrage {
    #[serde(default)]
    pub betrieb_id: Option<Uuid>,
    /// Default: the Voranmeldungszeitraum that contains today (else the running Wirtschaftsjahr).
    #[serde(default)]
    pub von: Option<NaiveDate>,
    /// Also the Stichtag of balance-sheet figures.
    #[serde(default)]
    pub bis: Option<NaiveDate>,
    /// The comparison (both or neither); default the same range one year earlier.
    #[serde(default)]
    pub vergleich_von: Option<NaiveDate>,
    #[serde(default)]
    pub vergleich_bis: Option<NaiveDate>,
    #[serde(default)]
    pub ohne_vergleich: bool,
    #[serde(default)]
    pub form: Form,
    #[serde(default)]
    #[serde(rename = "cost_center_id")]
    pub kostenstelle_id: Option<Uuid>,
    #[serde(default)]
    pub format: Format,
    /// The books before the Abschlussbuchungen of the year-end (and their Stornos).
    #[serde(default)]
    pub ohne_abschlussbuchungen: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, schemars::JsonSchema)]
#[schemars(rename = "AuswertungZeitraum")]
pub struct Zeitraum {
    pub von: NaiveDate,
    pub bis: NaiveDate,
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
#[schemars(rename = "AuswertungHinweis")]
pub struct Hinweis {
    pub code: String,
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(rename = "count")]
    pub anzahl: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(rename = "amount")]
    pub betrag: Option<Betrag>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(rename = "date")]
    pub datum: Option<NaiveDate>,
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct KontenrahmenKurz {
    pub kennung: String,
    #[serde(rename = "valid_from")]
    pub gueltig_ab: NaiveDate,
}

/// The fields every report result carries.
#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct Kopf {
    pub betrieb_id: Uuid,
    #[serde(rename = "period")]
    pub zeitraum: Zeitraum,
    pub vergleich: Option<Zeitraum>,
    pub kontenrahmen: KontenrahmenKurz,
    #[serde(rename = "notices")]
    pub hinweise: Vec<Hinweis>,
    pub letzte_buchung: Option<NaiveDate>,
    /// With format csv, xlsx or pdf: the rows as CSV (the command layer renders `datei` from it).
    pub csv: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(rename = "file")]
    pub datei: Option<decuma_commands::export::Datei>,
}

/// An amount with two places, as the CSV and the exports show it.
fn zwei(mut b: Betrag) -> String {
    b.rescale(2);
    b.to_string()
}

fn tx(ctx: &Ctx, en: impl Into<String>, de: impl Into<String>) -> String {
    match ctx.sprache {
        decuma_commands::Sprache::De => de.into(),
        decuma_commands::Sprache::En => en.into(),
    }
}

/// A line of the Journal as the reports need it.
#[derive(Clone, Debug)]
pub struct Zeile {
    pub datum: NaiveDate,
    pub konto: String,
    pub soll: Betrag,
    pub haben: Betrag,
    pub kostenstelle: Option<Uuid>,
    /// A line of an Eröffnungsbuchung (a Buchung with a line on a Saldenvortrag Konto).
    pub eb: bool,
    /// A line of the Saldenvortrag of a closed year (a Buchung marked `saldenvortrag`, or its Storno): from
    /// its day on the books start anew with these opening values, nothing before it counts again.
    pub sv: bool,
    /// The claim or debt the line belongs to on a Konto whose side is decided per claim
    /// (`seitenwechsel`): the Offener Posten, the Bankkonto, the Gesellschafter.
    pub posten: Option<String>,
}

impl Zeile {
    fn saldo(&self) -> Betrag {
        self.soll - self.haben
    }
}

/// Everything a report reads: the Kontenplan with positions, the Gliederung, the lines up to the
/// last day any column needs, the Wirtschaftsjahr.
pub struct Basis {
    pub betrieb: Uuid,
    pub plan: Plan,
    pub zeilen: Vec<Zeile>,
    pub wj_monat: u32,
    pub z: Zeitraum,
    pub v: Option<Zeitraum>,
    pub kostenstelle: Option<Uuid>,
    /// An Einzelunternehmen: its equity is one item (Anfangskapital, Einlagen, Entnahmen, result).
    pub einzelunternehmen: bool,
}

fn monatsende(j: i32, m: u32) -> NaiveDate {
    let (j2, m2) = if m == 12 { (j + 1, 1) } else { (j, m + 1) };
    NaiveDate::from_ymd_opt(j2, m2, 1).expect("date") - Duration::days(1)
}

fn ein_jahr_frueher(d: NaiveDate) -> NaiveDate {
    d.with_year(d.year() - 1)
        .unwrap_or_else(|| monatsende(d.year() - 1, d.month()))
}

async fn stammwert(ctx: &mut Ctx, feld: &str, tag: NaiveDate) -> Result<Option<Value>, Error> {
    Ok(sqlx::query_scalar(
        "select wert from stammdaten_stand where feld = $1 and gueltig_ab <= $2 order by gueltig_ab desc limit 1",
    )
    .bind(feld)
    .bind(tag)
    .fetch_optional(ctx.db())
    .await?)
}

impl Basis {
    /// The first day of the Wirtschaftsjahr that holds `d`.
    pub fn wj_beginn(&self, d: NaiveDate) -> NaiveDate {
        let b = NaiveDate::from_ymd_opt(d.year(), self.wj_monat, 1).expect("date");
        if b <= d {
            b
        } else {
            NaiveDate::from_ymd_opt(d.year() - 1, self.wj_monat, 1).expect("date")
        }
    }
    pub fn konto(&self, nr: &str) -> Option<&journal::Konto> {
        self.plan.konten.get(nr)
    }
    pub fn position(&self, nr: &str) -> Option<&str> {
        self.konto(nr).and_then(|k| k.position.as_deref())
    }
    /// An Erfolgskonto: anchored to a GuV position, or without position and of kind ertrag or aufwand.
    pub fn erfolg(&self, nr: &str) -> bool {
        match self.position(nr) {
            Some(p) => p.starts_with("guv."),
            None => self.konto(nr).is_some_and(|k| k.art == "ertrag" || k.art == "aufwand"),
        }
    }
    /// A Konto of the Ergebnisverwendung of a UG (art `ergebnisverwendung`): no Erfolgskonto, so the
    /// Jahresüberschuss stays what the GuV shows; the Bilanz shows it under Bilanzgewinn/Bilanzverlust
    /// and the Saldenvortrag adds it to the result carried forward.
    pub fn verwendung(&self, nr: &str) -> bool {
        self.konto(nr).is_some_and(|k| k.art == "ergebnisverwendung")
    }
    fn bezeichnung(&self, nr: &str) -> String {
        self.konto(nr).map(|k| k.bezeichnung.clone()).unwrap_or_default()
    }
    fn ks_ok(&self, z: &Zeile) -> bool {
        self.kostenstelle.is_none_or(|k| z.kostenstelle == Some(k))
    }
    /// Contribution to the result per Erfolgskonto over a range (Erträge positive).
    pub fn erfolg_werte(&self, r: Zeitraum) -> BTreeMap<String, Betrag> {
        let mut m = BTreeMap::new();
        for z in self
            .zeilen
            .iter()
            .filter(|z| z.datum >= r.von && z.datum <= r.bis && self.ks_ok(z))
        {
            if self.erfolg(&z.konto) {
                *m.entry(z.konto.clone()).or_insert(Betrag::ZERO) -= z.saldo();
            }
        }
        m
    }
    /// The lines that make the balances on a day: up to it, and from the latest Saldenvortrag of a closed
    /// year on (the opening values replace what they carry; § 252 Abs. 1 Nr. 1 HGB).
    pub fn bis(&self, bis: NaiveDate) -> impl Iterator<Item = &Zeile> {
        let ab = self.eroeffnung(bis);
        self.zeilen
            .iter()
            .filter(move |z| z.datum <= bis && ab.is_none_or(|a| z.datum >= a))
    }
    /// The day of the latest Saldenvortrag of a closed year up to `bis`.
    pub fn eroeffnung(&self, bis: NaiveDate) -> Option<NaiveDate> {
        self.zeilen
            .iter()
            .filter(|z| z.sv && z.datum <= bis)
            .map(|z| z.datum)
            .max()
    }
    /// The claim of each line of Konto `nr` that makes its balance on `stichtag`. The Saldenvortrag
    /// carries every claim open at the opening in one amount, so its line and every later line of a
    /// claim that existed before the opening are one item (`VORTRAG`); otherwise a receivable carried
    /// forward and its payment in January would stand as two items on both sides (scenario runs).
    fn ansprueche<'a>(&'a self, nr: &'a str, stichtag: NaiveDate) -> impl Iterator<Item = (Option<&'a str>, Betrag)> {
        let alt: std::collections::BTreeSet<&str> = self.eroeffnung(stichtag).map_or_else(Default::default, |a| {
            self.zeilen
                .iter()
                .filter(|z| z.konto == nr && z.datum < a)
                .filter_map(|z| z.posten.as_deref())
                .collect()
        });
        self.bis(stichtag).filter(move |z| z.konto == nr).map(move |z| {
            let p = z.posten.as_deref();
            let k = if z.sv || p.is_some_and(|p| alt.contains(p)) {
                Some(VORTRAG)
            } else {
                p
            };
            (k, z.saldo())
        })
    }
    /// Soll minus Haben per Konto of every line up to a day.
    pub fn salden_bis(&self, bis: NaiveDate) -> BTreeMap<String, Betrag> {
        let mut m = BTreeMap::new();
        for z in self.bis(bis) {
            *m.entry(z.konto.clone()).or_insert(Betrag::ZERO) += z.saldo();
        }
        m
    }
    fn kopf(&self) -> KontenrahmenKurz {
        KontenrahmenKurz {
            kennung: self.plan.version.kennung.clone(),
            gueltig_ab: self.plan.version.gueltig_ab,
        }
    }
}

/// Loads the Basis of a report: the period by the query or its default, the comparison, the lines.
pub async fn basis(ctx: &mut Ctx, q: &Berichtsabfrage, stichtag_vergleich: bool) -> Result<Basis, Error> {
    basis_mit(ctx, q, stichtag_vergleich, None).await
}

/// [`basis`] with the lines of one Buchung only (and its Storno), as the Eröffnungsbilanz reads it.
pub async fn basis_mit(
    ctx: &mut Ctx,
    q: &Berichtsabfrage,
    stichtag_vergleich: bool,
    nur_buchung: Option<Uuid>,
) -> Result<Basis, Error> {
    let betrieb = decuma_buchhaltung::betrieb(ctx, q.betrieb_id).await?;
    let heute = ctx.heute();
    let wj_monat = stammwert(ctx, "wirtschaftsjahr_beginn_monat", q.bis.unwrap_or(heute))
        .await?
        .and_then(|v| v.as_u64())
        .filter(|m| (1..=12).contains(m))
        .unwrap_or(1) as u32;
    let plan = journal::plan(ctx, betrieb, q.bis.unwrap_or(heute), false).await?;
    let mut b = Basis {
        betrieb,
        plan,
        zeilen: vec![],
        wj_monat,
        z: Zeitraum { von: heute, bis: heute },
        v: None,
        kostenstelle: q.kostenstelle_id,
        einzelunternehmen: sqlx::query_scalar::<_, String>("select mandantenart from mandant")
            .fetch_one(ctx.db())
            .await?
            == "natuerliche_person",
    };
    let z = match (q.von, q.bis) {
        (Some(von), Some(bis)) => Zeitraum { von, bis },
        (Some(von), None) => Zeitraum {
            von,
            bis: heute.max(von),
        },
        (None, bis) => {
            let tag = bis.unwrap_or(heute);
            let vaz = stammwert(ctx, "voranmeldungszeitraum", tag).await?;
            let von = match vaz.as_ref().and_then(Value::as_str) {
                Some("monat") => NaiveDate::from_ymd_opt(tag.year(), tag.month(), 1).expect("date"),
                Some("quartal") => NaiveDate::from_ymd_opt(tag.year(), (tag.month() - 1) / 3 * 3 + 1, 1).expect("date"),
                _ => b.wj_beginn(tag),
            };
            let bis = bis.unwrap_or_else(|| match vaz.as_ref().and_then(Value::as_str) {
                Some("monat") => monatsende(tag.year(), tag.month()),
                Some("quartal") => monatsende(tag.year(), (tag.month() - 1) / 3 * 3 + 3),
                _ => tag,
            });
            Zeitraum { von, bis }
        }
    };
    if z.von > z.bis {
        return Err(Error::new(
            Code::Validation,
            format!("the period starts on {} after it ends on {}", z.von, z.bis),
        )
        .de(format!(
            "Der Zeitraum beginnt am {} nach seinem Ende am {}.",
            decuma_commands::Sprache::De.tag(z.von),
            decuma_commands::Sprache::De.tag(z.bis)
        ))
        .next("Give von on or before bis.")
        .next_de("Gib von gleich oder vor bis an."));
    }
    let v = match (q.ohne_vergleich, q.vergleich_von, q.vergleich_bis) {
        (true, _, _) => None,
        (false, Some(von), Some(bis)) if von <= bis => Some(Zeitraum { von, bis }),
        (false, Some(_), Some(_)) | (false, Some(_), None) | (false, None, Some(_)) => {
            return Err(Error::new(
                Code::Validation,
                "give vergleich_von and vergleich_bis together, von on or before bis",
            )
            .de("Gib vergleich_von und vergleich_bis zusammen an, von gleich oder vor bis.")
            .next("Send both dates, or ohne_vergleich: true.")
            .next_de("Sende beide Daten oder ohne_vergleich: true."));
        }
        (false, None, None) if stichtag_vergleich => {
            let s = b.wj_beginn(z.bis) - Duration::days(1);
            Some(Zeitraum {
                von: b.wj_beginn(s),
                bis: s,
            })
        }
        (false, None, None) => Some(Zeitraum {
            von: ein_jahr_frueher(z.von),
            bis: ein_jahr_frueher(z.bis),
        }),
    };
    if let Some(k) = q.kostenstelle_id {
        let da: bool = sqlx::query_scalar("select exists(select 1 from kostenstelle where id = $1)")
            .bind(k)
            .fetch_one(ctx.db())
            .await?;
        if !da {
            return Err(Error::new(Code::NotFound, "no such Kostenstelle")
                .de("Diese Kostenstelle gibt es nicht.")
                .next("List the Kostenstellen first (cost_center.list).")
                .next_de("Lies zuerst die Kostenstellen."));
        }
    }
    let bis = z.bis.max(v.map_or(z.bis, |v| v.bis));
    let vortrag: Vec<String> = b
        .plan
        .konten
        .values()
        .filter(|k| k.position.as_deref() == Some("vortrag"))
        .map(|k| k.nummer.clone())
        .collect();
    // The claim of a line on a Konto whose side is decided per claim: on Forderungen and
    // Verbindlichkeiten the Offener Posten (its own Buchung, or the one a payment settles; a Storno
    // belongs to what it reverses), on a bank Konto the Bankkonto. No Gesellschafter is recorded on
    // a line, so such a Konto is placed by its balance.
    let wechsel = |art: &str| -> Vec<String> {
        b.plan
            .konten
            .values()
            .filter(|k| k.seitenwechsel.as_deref() == Some(art))
            .map(|k| k.nummer.clone())
            .collect()
    };
    let (je_posten, je_bank) = (wechsel("je_posten"), wechsel("je_bankkonto"));
    // The tax Konten of one Finanzamt: a line's claim is the year of the Meldezeitraum it is
    // declared in (its meldedatum); a payment without one is assigned to no year.
    let finanzamt = wechsel("saldiert_finanzamt");
    type Row = (
        NaiveDate,
        String,
        String,
        Betrag,
        Option<Uuid>,
        bool,
        Uuid,
        Option<Uuid>,
        bool,
        bool,
        bool,
        Option<Uuid>,
        Option<String>,
        bool,
        bool,
    );
    let rows: Vec<Row> = sqlx::query_as(
        "select b.datum, l.konto, l.seite, l.betrag, l.kostenstelle_id,
                exists(select 1 from buchungszeile v where v.buchung_id = b.id and v.konto = any($3)),
                o.id,
                case when l.konto = any($4) then (select z.posten_id from zahlung z
                  where z.buchung_id = o.id and abs(z.betrag) = l.betrag order by z.posten_id limit 1) end,
                l.konto = any($4) and exists(select 1 from zahlung z where z.buchung_id = o.id),
                l.konto = any($4) and exists(select 1 from buchungszeile x
                  where x.buchung_id = o.id and x.konto = l.konto and x.seite = 'soll'),
                l.konto = any($4) and exists(select 1 from buchungszeile x
                  where x.buchung_id = o.id and x.konto = l.konto and x.seite = 'haben'),
                case when l.konto = any($5) then coalesce(
                  (select z.bankkonto_id from zahlung z join bankkonto k on k.id = z.bankkonto_id
                    where z.buchung_id = o.id and k.konto = l.konto limit 1),
                  (select u.bankkonto_id from zuordnung zo join bankumsatz u on u.id = zo.umsatz_id
                    join bankkonto k on k.id = u.bankkonto_id where zo.buchung_id = o.id and k.konto = l.konto limit 1),
                  (select (array_agg(k.id))[1] from bankkonto k where k.konto = l.konto and k.betrieb_id = b.betrieb_id
                    having count(*) = 1)) end,
                case when l.konto = any($6) then extract(year from l.meldedatum)::int::text end,
                exists(select 1 from buchung_generalumkehr g where g.buchung_id = b.id),
                exists(select 1 from buchung sv where sv.id = o.id and sv.erfassung -> 'saldenvortrag' is not null)
         from buchungszeile l join buchung b on b.id = l.buchung_id
         cross join lateral (select coalesce(b.storno_von, b.id) as id) o
         where b.betrieb_id = $1 and b.datum <= $2
           and not ($7 and exists(select 1 from abschlussbuchung a where a.buchung_id = o.id))
           and ($8::uuid is null or o.id = $8)",
    )
    .bind(betrieb)
    .bind(bis)
    .bind(&vortrag)
    .bind(&je_posten)
    .bind(&je_bank)
    .bind(&finanzamt)
    .bind(q.ohne_abschlussbuchungen)
    .bind(nur_buchung)
    .fetch_all(ctx.db())
    .await?;
    let posten_seite = |konto: &str| match b.plan.konten.get(konto).and_then(|k| k.rolle.as_deref()) {
        Some("forderungen") => Some("soll"),
        Some("verbindlichkeiten") => Some("haben"),
        _ => None,
    };
    let zeilen = rows
        .into_iter()
        .map(
            |(
                datum,
                konto,
                seite,
                betrag,
                kostenstelle,
                eb,
                o,
                bezahlt,
                zahlung,
                o_soll,
                o_haben,
                bank,
                jahr,
                gu,
                sv,
            )| {
                let seite = if seite == "soll" { Seite::Soll } else { Seite::Haben };
                let (soll, haben) = journal::verkehr(seite, betrag, gu);
                // A Buchung is an Offener Posten when it is no payment and has the line of a
                // Posten on this Konto (Soll on Forderungen, Haben on Verbindlichkeiten).
                let eigen = !zahlung
                    && match posten_seite(&konto) {
                        Some("soll") => o_soll,
                        Some("haben") => o_haben,
                        _ => false,
                    };
                let posten = jahr.or(bezahlt.or(eigen.then_some(o)).or(bank).map(|u| u.to_string()));
                Zeile {
                    datum,
                    konto,
                    soll,
                    haben,
                    kostenstelle,
                    eb,
                    sv,
                    posten,
                }
            },
        )
        .collect();
    b.zeilen = zeilen;
    b.z = z;
    b.v = v;
    Ok(b)
}

/// The note of open Vorgänge of the period, and the day of the last Buchung.
pub async fn kopf(ctx: &mut Ctx, b: &Basis, format: Format, csv: Option<String>) -> Result<Kopf, Error> {
    // Every open case counts; the sum is of what the caller may see of them.
    let verborgen: Vec<Uuid> = decuma_mandant::richtlinie::lohn_verborgen(ctx)
        .await?
        .into_keys()
        .chain(decuma_mandant::richtlinie::auszuege_verborgen(ctx).await?)
        .collect();
    let (anzahl, betrag): (i64, Option<Betrag>) = sqlx::query_as(
        "select count(*), sum(case when not v.id = any($4) then
             (select (s.felder->'brutto'->>'wert')::numeric from beleg x join belegdaten s on s.beleg_id = x.id
              where x.vorgang_id = v.id and not x.id = any($4) order by s.erfasst_am desc limit 1) end)
         from vorgang v
         left join lateral (select d.felder from beleg x join belegdaten d on d.beleg_id = x.id
                            where x.vorgang_id = v.id order by d.erfasst_am desc limit 1) d on true
         where v.zustand not in ('gebucht', 'erledigt_ohne_buchung')
           and coalesce((d.felder->'belegdatum'->>'wert')::date, (v.erstellt_am at time zone $3)::date)
               between $1 and $2",
    )
    .bind(b.z.von)
    .bind(b.z.bis)
    .bind(ctx.zeitzone().0.name())
    .bind(&verborgen)
    .fetch_one(ctx.db())
    .await?;
    let mut hinweise = vec![];
    if anzahl > 0 {
        hinweise.push(Hinweis {
            code: "offene_vorgaenge".into(),
            text: tx(
                ctx,
                format!("{anzahl} open Vorgänge of the period are not booked yet; the figures are incomplete."),
                format!(
                    "{anzahl} offene Vorgänge des Zeitraums sind noch nicht gebucht; die Zahlen sind unvollständig."
                ),
            ),
            anzahl: Some(anzahl),
            betrag,
            datum: None,
        });
    }
    let letzte_buchung: Option<NaiveDate> =
        sqlx::query_scalar("select max(datum) from buchung where betrieb_id = $1 and datum <= $2")
            .bind(b.betrieb)
            .bind(b.z.bis)
            .fetch_one(ctx.db())
            .await?;
    Ok(Kopf {
        betrieb_id: b.betrieb,
        zeitraum: b.z,
        vergleich: b.v,
        kontenrahmen: b.kopf(),
        hinweise,
        letzte_buchung,
        csv: if format == Format::Json { None } else { csv },
        datei: None,
    })
}

fn vor_abschluss(ctx: &Ctx, bis: NaiveDate) -> Hinweis {
    Hinweis {
        code: "vor_abschlussbuchungen".into(),
        text: tx(
            ctx,
            format!(
                "State of the books on {bis}. Closing and accrual entries are missing or may change it. Not a Jahresabschluss."
            ),
            format!(
                "Stand der Buchführung zum {}. Abschluss- und Abgrenzungsbuchungen fehlen noch oder können es verändern. Kein Jahresabschluss.",
                bis.format("%d.%m.%Y")
            ),
        ),
        anzahl: None,
        betrag: None,
        datum: Some(bis),
    }
}

fn ohne_position(ctx: &Ctx, konten: &[String]) -> Option<Hinweis> {
    (!konten.is_empty()).then(|| Hinweis {
        code: "ohne_position".into(),
        text: tx(
            ctx,
            format!("Booked Konten without a position: {}", konten.join(", ")),
            format!("Bebuchte Konten ohne Posten: {}", konten.join(", ")),
        ),
        anzahl: Some(konten.len() as i64),
        betrag: None,
        datum: None,
    })
}

pub async fn mit_bilanz(ctx: &mut Ctx, tag: NaiveDate) -> Result<(), Error> {
    // A company without a stated Rechtsform is asked for it first, never treated as a GmbH.
    decuma_mandant::mandant::rechtsform(ctx).await?;
    match decuma_mandant::mandant::gewinnermittlung(ctx, tag).await? {
        Some(Gewinnermittlung::Bilanz) => Ok(()),
        // Unset is asked with the proposal, never read as either way.
        None => Err(decuma_mandant::mandant::gewinnermittlung_fehlt(ctx).await?),
        Some(Gewinnermittlung::Einnahmenueberschuss) => Err(Error::new(
            Code::NotAllowed,
            "this Mandant determines its profit without a balance sheet: there is no Bilanz and no GuV",
        )
        .de("Hier wird der Gewinn ohne Bilanz ermittelt: Bilanz und GuV gibt es hier nicht.")
        .next("Use the Übersicht, SuSa, BWA, Offene Posten, Kostenstellen and Liquidität.")
        .next_de("Nutze Übersicht, SuSa, BWA, Offene Posten, Kostenstellen und Liquidität.")),
    }
}

/// The Bilanz exists for a Kapitalgesellschaft (GmbH, UG: § 266 HGB) and a natürliche Person
/// that keeps one. A Personengesellschaft's equity per Gesellschafter (§§ 120, 169, 264c HGB) does
/// not follow from the mapping yet (kb jahresabschluss/gliederung-bilanz-und-guv.md, table "Was das
/// Produkt zeigen kann"), and eG and eingetragener Verein have no rule here: refused, neutrally; the
/// GuV and the other reports remain.
pub async fn bilanz_fuer_rechtsform(ctx: &mut Ctx) -> Result<(), Error> {
    match decuma_mandant::mandant::rechtsform(ctx).await? {
        Some(rf) if !rf.kapitalgesellschaft() => {
            Err(decuma_mandant::mandant::nicht_fuer(rf, "the Bilanz", "Die Bilanz")
                .next("Use the GuV, SuSa, BWA, Offene Posten, Kostenstellen and Liquidität.")
                .next_de("Nutze GuV, SuSa, BWA, Offene Posten, Kostenstellen und Liquidität."))
        }
        _ => Ok(()),
    }
}

// ---------- trees ----------

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct KontoWert {
    pub konto: Option<String>,
    #[serde(rename = "name")]
    pub bezeichnung: String,
    pub wert: Betrag,
    pub vergleich: Betrag,
    /// null, "vortrag" (result of earlier Wirtschaftsjahre not carried forward), "ergebnis", or for
    /// an Einzelunternehmen "anfangskapital", "einlagen", "entnahmen".
    pub virtuell: Option<String>,
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct Knoten {
    pub position: String,
    #[serde(rename = "name")]
    pub bezeichnung: String,
    pub norm: String,
    #[serde(rename = "level")]
    pub ebene: u8,
    pub wert: Betrag,
    pub vergleich: Betrag,
    #[serde(rename = "total")]
    pub summe: bool,
    pub kinder: Vec<Knoten>,
    pub konten: Vec<KontoWert>,
    // Internal: § 268 Abs. 1 Satz 2 HGB; kb abschlussbuchungen.md, section 10
    /// The Gewinn- or Verlustvortrag included in the Bilanzgewinn, stated under it (§ 268 Abs. 1
    /// Satz 2 HGB): "davon Gewinnvortrag" or "davon Verlustvortrag" with the amount; under the
    /// Kapitalrücklage the called-up Nachschusskapital (§ 42 Abs. 2 Satz 3 GmbHG); not in the
    /// Kleinst form.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub davon: Option<KontoWert>,
}

/// Builds the tree of `wurzeln` (positions in file order) with the Konten placed at positions.
fn baum(alle: &[&PositionRegel], eltern: Option<&str>, konten: &mut BTreeMap<String, Vec<KontoWert>>) -> Vec<Knoten> {
    let mut out = vec![];
    for p in alle.iter().filter(|p| p.eltern.as_deref() == eltern) {
        let kinder = baum(alle, Some(&p.schluessel), konten);
        let mut eigene = konten.remove(&p.schluessel).unwrap_or_default();
        eigene.retain(|k| !k.wert.is_zero() || !k.vergleich.is_zero());
        eigene.sort_by(|a, b| (a.virtuell.is_some(), &a.konto).cmp(&(b.virtuell.is_some(), &b.konto)));
        let wert = kinder.iter().map(|k| k.wert).chain(eigene.iter().map(|k| k.wert)).sum();
        let vergleich = kinder
            .iter()
            .map(|k| k.vergleich)
            .chain(eigene.iter().map(|k| k.vergleich))
            .sum();
        out.push(Knoten {
            position: p.schluessel.clone(),
            bezeichnung: p.bezeichnung.clone(),
            norm: p.norm.clone(),
            ebene: p.ebene,
            wert,
            vergleich,
            summe: p.summe,
            kinder,
            konten: eigene,
            davon: None,
        });
    }
    out
}

/// Leaves out positions without a value in both columns (§ 265 Abs. 8 HGB), except sum lines.
fn leerposten_weg(k: &mut Vec<Knoten>) {
    k.retain(|n| n.summe || !n.wert.is_zero() || !n.vergleich.is_zero());
    for n in k {
        leerposten_weg(&mut n.kinder);
    }
}

/// The position shown for `pos` in a form that shows levels up to `max`.
fn sichtbar(g: &[PositionRegel], pos: &str, max: u8) -> String {
    let mut p = pos.to_string();
    loop {
        let Some(e) = g.iter().find(|x| x.schluessel == p) else {
            return p;
        };
        match (&e.eltern, e.ebene > max) {
            (Some(el), true) => p = el.clone(),
            _ => return p,
        }
    }
}

fn add(m: &mut BTreeMap<String, Vec<KontoWert>>, pos: String, k: KontoWert) {
    let v = m.entry(pos).or_default();
    match v.iter_mut().find(|x| x.konto == k.konto && x.virtuell == k.virtuell) {
        Some(x) => {
            x.wert += k.wert;
            x.vergleich += k.vergleich;
        }
        None => v.push(k),
    }
}

fn top(g: &[PositionRegel], pos: &str) -> String {
    sichtbar(g, pos, 1)
}

/// The rows of a tree for the CSV: the level as indentation of the label.
fn baum_csv(knoten: &[Knoten], tiefe: usize, seite: &str, out: &mut Vec<Vec<String>>) {
    for k in knoten {
        out.push(vec![
            seite.into(),
            k.position.clone(),
            format!("{}{}", "  ".repeat(tiefe), k.bezeichnung),
            String::new(),
            zwei(k.wert),
            zwei(k.vergleich),
        ]);
        baum_csv(&k.kinder, tiefe + 1, seite, out);
        for kw in &k.konten {
            out.push(vec![
                seite.into(),
                k.position.clone(),
                format!("{}{}", "  ".repeat(tiefe + 1), kw.bezeichnung),
                kw.konto.clone().unwrap_or_default(),
                zwei(kw.wert),
                zwei(kw.vergleich),
            ]);
        }
    }
}

/// The total row under a tree, as on the screen.
fn summe_csv(seite: &str, label: String, wert: Betrag, vergleich: Betrag) -> Vec<String> {
    vec![
        seite.into(),
        String::new(),
        label,
        String::new(),
        zwei(wert),
        zwei(vergleich),
    ]
}

const BAUM_CSV: &[&str] = &["seite", "position", "bezeichnung", "konto", "wert", "vergleich"];

// ---------- SuSa ----------

#[derive(Serialize, schemars::JsonSchema)]
pub struct SusaZeile {
    pub konto: String,
    #[serde(rename = "name")]
    pub bezeichnung: String,
    pub position: Option<String>,
    pub anfangswert: Betrag,
    pub soll: Betrag,
    pub haben: Betrag,
    pub saldo: Betrag,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct SusaSumme {
    pub anfangswert: Betrag,
    pub soll: Betrag,
    pub haben: Betrag,
    pub saldo: Betrag,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct SusaAusgabe {
    #[serde(flatten)]
    pub kopf: Kopf,
    #[serde(rename = "rows")]
    pub zeilen: Vec<SusaZeile>,
    #[serde(rename = "total")]
    pub summe: SusaSumme,
    /// Soll minus Haben of the Erfolgskonten of earlier Wirtschaftsjahre that no Buchung carried
    /// forward (no SuSa row); with it the opening values add up to zero.
    pub vortrag: Betrag,
}

/// The rows of the Summen- und Saldenliste, their sums and the result of earlier Wirtschaftsjahre.
pub fn susa(b: &Basis) -> (Vec<SusaZeile>, SusaSumme, Betrag) {
    let wj = b.wj_beginn(b.z.von);
    let mut m: BTreeMap<String, [Betrag; 3]> = BTreeMap::new();
    let mut vortrag = Betrag::ZERO;
    for z in b.bis(b.z.bis).filter(|z| b.ks_ok(z)) {
        let e = m.entry(z.konto.clone()).or_default();
        let im = z.datum >= b.z.von;
        if b.erfolg(&z.konto) || b.verwendung(&z.konto) {
            if z.datum < wj {
                vortrag += z.saldo();
            } else if im {
                e[1] += z.soll;
                e[2] += z.haben;
            } else {
                e[0] += z.saldo();
            }
        } else if !im || z.eb {
            e[0] += z.saldo();
        } else {
            e[1] += z.soll;
            e[2] += z.haben;
        }
    }
    let zeilen: Vec<SusaZeile> = m
        .into_iter()
        .filter(|(_, w)| w.iter().any(|x| !x.is_zero()))
        .map(|(konto, [a, s, h])| SusaZeile {
            bezeichnung: b.bezeichnung(&konto),
            position: b.position(&konto).map(str::to_string),
            konto,
            anfangswert: a,
            soll: s,
            haben: h,
            saldo: a + s - h,
        })
        .collect();
    let summe = SusaSumme {
        anfangswert: zeilen.iter().map(|z| z.anfangswert).sum(),
        soll: zeilen.iter().map(|z| z.soll).sum(),
        haben: zeilen.iter().map(|z| z.haben).sum(),
        saldo: zeilen.iter().map(|z| z.saldo).sum(),
    };
    (zeilen, summe, vortrag)
}

pub struct Susa;

impl Command for Susa {
    const NAME: &'static str = "report.trial_balance";
    const DESCRIPTION: &'static str =
        "Summen- und Saldenliste: opening value, Soll, Haben and balance per Konto of a period, with sums.";
    const KIND: Kind = Kind::Query;
    type Payload = Berichtsabfrage;
    type Output = SusaAusgabe;
    async fn handle(q: Berichtsabfrage, ctx: &mut Ctx) -> Result<SusaAusgabe, Error> {
        let b = basis(ctx, &q, false).await?;
        let (zeilen, summe, vortrag) = susa(&b);
        let mut rows: Vec<Vec<String>> = zeilen
            .iter()
            .map(|z| {
                vec![
                    z.konto.clone(),
                    z.bezeichnung.clone(),
                    z.position.clone().unwrap_or_default(),
                    zwei(z.anfangswert),
                    zwei(z.soll),
                    zwei(z.haben),
                    zwei(z.saldo),
                ]
            })
            .collect();
        rows.push(vec![
            String::new(),
            tx(ctx, "Sum", "Summe"),
            String::new(),
            zwei(summe.anfangswert),
            zwei(summe.soll),
            zwei(summe.haben),
            zwei(summe.saldo),
        ]);
        if !vortrag.is_zero() {
            rows.push(vec![
                String::new(),
                tx(
                    ctx,
                    "Result of earlier years, not carried forward yet",
                    "Ergebnis früherer Jahre, noch nicht vorgetragen",
                ),
                String::new(),
                String::new(),
                String::new(),
                String::new(),
                zwei(vortrag),
            ]);
        }
        let csv = csv_text(
            &[
                "konto",
                "bezeichnung",
                "position",
                "anfangswert",
                "soll",
                "haben",
                "saldo",
            ],
            &rows,
        );
        let kopf = kopf(ctx, &b, q.format, Some(csv)).await?;
        Ok(SusaAusgabe {
            kopf,
            zeilen,
            summe,
            vortrag,
        })
    }
}

// ---------- GuV ----------

#[derive(Serialize, schemars::JsonSchema)]
pub struct GuvAusgabe {
    #[serde(flatten)]
    pub kopf: Kopf,
    pub form: Form,
    pub knoten: Vec<Knoten>,
    #[serde(rename = "result")]
    pub ergebnis: Betrag,
    pub ergebnis_vergleich: Betrag,
    /// Booked Erfolgskonten without a position (also in `hinweise`).
    pub nicht_zugeordnet: Vec<KontoWert>,
}

/// The GuV tree of the Basis in a form.
pub fn guv_baum(b: &Basis, form: Form) -> (Vec<Knoten>, Betrag, Betrag, Vec<KontoWert>) {
    let g = &b.plan.gliederung;
    let a = b.erfolg_werte(b.z);
    let v = b.v.map(|v| b.erfolg_werte(v)).unwrap_or_default();
    let mut konten: BTreeMap<String, Vec<KontoWert>> = BTreeMap::new();
    let mut ohne = vec![];
    for nr in a.keys().chain(v.keys()).collect::<std::collections::BTreeSet<_>>() {
        let (wa, wv) = (
            a.get(nr).copied().unwrap_or_default(),
            v.get(nr).copied().unwrap_or_default(),
        );
        let kw = |w: Betrag, x: Betrag| KontoWert {
            konto: Some(nr.clone()),
            bezeichnung: b.bezeichnung(nr),
            wert: w,
            vergleich: x,
            virtuell: None,
        };
        let Some(pos) = b.position(nr).filter(|p| p.starts_with("guv.")) else {
            ohne.push(kw(wa, wv));
            continue;
        };
        match form {
            Form::Gross => add(&mut konten, pos.to_string(), kw(wa, wv)),
            Form::Klein => {
                let t = top(g, pos);
                let klein = g.iter().find(|p| p.schluessel == t).and_then(|p| p.klein.clone());
                add(&mut konten, klein.unwrap_or_else(|| pos.to_string()), kw(wa, wv));
            }
            Form::Kleinst => {
                let t = top(g, pos);
                let e = g.iter().find(|p| p.schluessel == t);
                // The short form by the sign of each column (Bestandsveränderung: Erhöhung or Verminderung).
                for (w, x, wert_spalte) in [(wa, Betrag::ZERO, true), (Betrag::ZERO, wv, false)] {
                    let s = if wert_spalte { w } else { x };
                    let ziel = e.and_then(|e| {
                        if s < Betrag::ZERO {
                            e.kleinst_gegenseite.clone().or(e.kleinst.clone())
                        } else {
                            e.kleinst.clone()
                        }
                    });
                    add(&mut konten, ziel.unwrap_or_else(|| t.clone()), kw(w, x));
                }
            }
        }
    }
    let positionen: Vec<&PositionRegel> = g
        .iter()
        .filter(|p| p.schluessel.starts_with("guv."))
        .filter(|p| match form {
            Form::Gross => p.nur_form.is_none(),
            Form::Klein => (p.nur_form.is_none() && p.klein.is_none()) || p.nur_form.as_deref() == Some("klein"),
            Form::Kleinst => p.nur_form.as_deref() == Some("kleinst"),
        })
        .filter(|p| {
            form != Form::Klein
                || p.eltern
                    .as_ref()
                    .is_none_or(|e| !g.iter().any(|x| &x.schluessel == e && x.klein.is_some()))
        })
        .collect();
    let mut knoten = baum(&positionen, None, &mut konten);
    for k in &mut knoten {
        if k.position == "guv.rohergebnis" {
            k.summe = false;
        }
    }
    // Sum lines (15, 17; § 275 Abs. 5 Nr. 8) carry the running total of the lines above them.
    let (mut w, mut x) = (Betrag::ZERO, Betrag::ZERO);
    for k in &mut knoten {
        if k.summe {
            k.wert = w;
            k.vergleich = x;
        } else {
            w += k.wert;
            x += k.vergleich;
        }
    }
    leerposten_weg(&mut knoten);
    let ergebnis = a.values().copied().sum();
    let ergebnis_v = v.values().copied().sum();
    (knoten, ergebnis, ergebnis_v, ohne)
}

pub struct Guv;

impl Command for Guv {
    const NAME: &'static str = "report.profit_and_loss";
    const DESCRIPTION: &'static str = "Gewinn- und Verlustrechnung of a period as a tree in the layout of § 275 Abs. 2 HGB (or § 276, § 275 Abs. 5), positions open to their Konten, with the comparison.";
    const KIND: Kind = Kind::Query;
    type Payload = Berichtsabfrage;
    type Output = GuvAusgabe;
    async fn handle(q: Berichtsabfrage, ctx: &mut Ctx) -> Result<GuvAusgabe, Error> {
        let b = basis(ctx, &q, false).await?;
        mit_bilanz(ctx, b.z.bis).await?;
        let (knoten, ergebnis, ergebnis_vergleich, ohne) = guv_baum(&b, q.form);
        let mut rows = vec![];
        baum_csv(&knoten, 0, "guv", &mut rows);
        if !ohne.is_empty() {
            let label = tx(ctx, "Without a position", "Ohne Position");
            rows.push(vec![
                "guv".into(),
                String::new(),
                label,
                String::new(),
                String::new(),
                String::new(),
            ]);
        }
        for k in &ohne {
            rows.push(vec![
                "guv".into(),
                String::new(),
                format!("  {}", k.bezeichnung),
                k.konto.clone().unwrap_or_default(),
                zwei(k.wert),
                zwei(k.vergleich),
            ]);
        }
        let csv = csv_text(BAUM_CSV, &rows);
        let mut kopf = kopf(ctx, &b, q.format, Some(csv)).await?;
        kopf.hinweise.push(vor_abschluss(ctx, b.z.bis));
        let nr: Vec<String> = ohne.iter().filter_map(|k| k.konto.clone()).collect();
        kopf.hinweise.extend(ohne_position(ctx, &nr));
        Ok(GuvAusgabe {
            kopf,
            form: q.form,
            knoten,
            ergebnis,
            ergebnis_vergleich,
            nicht_zugeordnet: ohne,
        })
    }
}

// ---------- Bilanz ----------

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "AuswertungErgebnis")]
pub struct Ergebnis {
    pub wert: Betrag,
    pub vergleich: Betrag,
    /// The GuV of the range that makes the result of the year: the link to report.profit_and_loss.
    pub guv: Zeitraum,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct BilanzAusgabe {
    #[serde(flatten)]
    pub kopf: Kopf,
    pub form: Form,
    pub stichtag: NaiveDate,
    pub vergleich_stichtag: Option<NaiveDate>,
    pub aktiva: Vec<Knoten>,
    pub passiva: Vec<Knoten>,
    pub summe_aktiva: Betrag,
    pub summe_passiva: Betrag,
    pub summe_aktiva_vergleich: Betrag,
    pub summe_passiva_vergleich: Betrag,
    /// Aktiva equal Passiva to the cent.
    #[serde(rename = "checked")]
    pub geprueft: bool,
    #[serde(rename = "difference")]
    pub differenz: Betrag,
    #[serde(rename = "result")]
    pub ergebnis: Ergebnis,
}

/// The claim key of the lines carried in one amount by the Saldenvortrag.
const VORTRAG: &str = "vortrag";

/// The balance per claim or debt of a Konto whose side is decided per claim (kb
/// jahresabschluss/gliederung-bilanz-und-guv.md, "Konten mit wechselnder Bilanzseite", Regel Nr. 1;
/// § 246 Abs. 2 Satz 1, § 252 Abs. 1 Nr. 3 HGB), each deciding its own side. None when a line up to
/// the Stichtag belongs to no claim: then the balance of the Konto decides.
fn je_posten(b: &Basis, nr: &str, stichtag: NaiveDate) -> Option<Vec<(Betrag, Betrag)>> {
    let mut m: BTreeMap<&str, Betrag> = BTreeMap::new();
    for (p, s) in b.ansprueche(nr, stichtag) {
        *m.entry(p?).or_insert(Betrag::ZERO) += s;
    }
    let teile: Vec<_> = m.into_values().filter(|s| !s.is_zero()).map(|s| (s, s)).collect();
    (!teile.is_empty()).then_some(teile)
}

/// Places the balance-sheet Konten as of `stichtag` (`spalte` 0: wert, 1: vergleich).
fn bilanz_spalte(
    b: &Basis,
    stichtag: NaiveDate,
    spalte: usize,
    konten: &mut BTreeMap<String, Vec<KontoWert>>,
    ohne: &mut Vec<String>,
) -> Betrag {
    let wj = b.wj_beginn(stichtag);
    let wert = |w: Betrag| {
        if spalte == 0 {
            (w, Betrag::ZERO)
        } else {
            (Betrag::ZERO, w)
        }
    };
    let (mut ergebnis, mut vortrag) = (Betrag::ZERO, Betrag::ZERO);
    let salden = b.salden_bis(stichtag);
    let wechsel = |nr: &str| b.konto(nr).and_then(|k| k.seitenwechsel.as_deref());
    // The tax of one Finanzamt and Besteuerungszeitraum is one amount (§ 16 Abs. 2, § 18 Abs. 3
    // and 4 UStG): a line belongs to the year of the Meldung that declares it or that it settles
    // (its claim key); different years stay apart. A line without one is never assigned by its
    // date: it stands by the balance of its own Konto.
    let mut jahre: BTreeMap<&str, Betrag> = BTreeMap::new();
    for z in b
        .zeilen
        .iter()
        .filter(|z| z.datum <= stichtag && wechsel(&z.konto) == Some("saldiert_finanzamt"))
    {
        if let Some(j) = z.posten.as_deref() {
            *jahre.entry(j).or_insert(Betrag::ZERO) += z.saldo();
        }
    }
    let finanzamt = |nr: &str| -> Vec<(Betrag, Betrag)> {
        let mut m: BTreeMap<Option<&str>, Betrag> = BTreeMap::new();
        for (j, s) in b.ansprueche(nr, stichtag) {
            *m.entry(j).or_insert(Betrag::ZERO) += s;
        }
        m.into_iter()
            .filter(|(_, s)| !s.is_zero())
            .map(|(j, s)| (s, j.filter(|j| *j != VORTRAG).map_or(s, |j| jahre[j])))
            .collect()
    };
    for (nr, saldo) in salden {
        if b.erfolg(&nr) || b.verwendung(&nr) {
            continue;
        }
        let k = b.konto(&nr);
        // A Konto reserved to a Personengesellschaft has no place in the Bilanz of an
        // Einzelunternehmen (verdict 11; journal::konto_nur_fuer).
        let fremd = b.einzelunternehmen
            && decuma_buchhaltung::journal::konto_nur_fuer(&b.plan, &nr) == Some("personengesellschaft");
        let Some(pos) = k.and_then(|k| k.position.clone()).filter(|_| !fremd) else {
            if !saldo.is_zero() {
                ohne.push(nr);
            }
            continue;
        };
        if pos == "vortrag" {
            continue;
        }
        let gegen = k.and_then(|k| k.position_gegenseite.clone());
        let aktiv = pos.starts_with("aktiva.");
        // (amount, the balance that decides its side)
        let teile: Vec<(Betrag, Betrag)> = match wechsel(&nr) {
            Some("saldiert_finanzamt") => finanzamt(&nr),
            Some(_) => je_posten(b, &nr, stichtag).unwrap_or_else(|| vec![(saldo, saldo)]),
            None => vec![(saldo, saldo)],
        };
        for (s, d) in teile {
            let (ziel, w) = match (aktiv, &gegen) {
                (true, Some(g)) if d < Betrag::ZERO => (g.clone(), -s),
                (true, _) => (pos.clone(), s),
                (false, Some(g)) if d > Betrag::ZERO => (g.clone(), s),
                (false, _) => (pos.clone(), -s),
            };
            let (a, v) = wert(w);
            add(
                konten,
                ziel,
                KontoWert {
                    konto: Some(nr.clone()),
                    bezeichnung: b.bezeichnung(&nr),
                    wert: a,
                    vergleich: v,
                    virtuell: None,
                },
            );
        }
    }
    for z in b.bis(stichtag).filter(|z| b.erfolg(&z.konto)) {
        if z.datum >= wj {
            ergebnis -= z.saldo()
        } else {
            vortrag -= z.saldo()
        }
    }
    // The Konten of the Ergebnisverwendung: this year's balance under Bilanzgewinn/Bilanzverlust; what
    // lies before the Wirtschaftsjahr goes into the result not carried forward, like an Erfolgskonto.
    let mut verw: BTreeMap<&str, Betrag> = BTreeMap::new();
    for z in b.bis(stichtag).filter(|z| b.verwendung(&z.konto)) {
        if z.datum >= wj {
            *verw.entry(z.konto.as_str()).or_insert(Betrag::ZERO) -= z.saldo();
        } else {
            vortrag -= z.saldo();
        }
    }
    for (nr, w) in verw {
        let (a, v) = wert(w);
        add(
            konten,
            b.position(nr).unwrap_or("passiva.A.VI").to_string(),
            KontoWert {
                konto: Some(nr.to_string()),
                bezeichnung: b.bezeichnung(nr),
                wert: a,
                vergleich: v,
                virtuell: None,
            },
        );
    }
    let (a, v) = wert(vortrag);
    add(
        konten,
        "passiva.A.IV".into(),
        KontoWert {
            konto: None,
            bezeichnung: "Ergebnis früherer Wirtschaftsjahre, nicht vorgetragen".into(),
            wert: a,
            vergleich: v,
            virtuell: Some("vortrag".into()),
        },
    );
    let (a, v) = wert(ergebnis);
    add(
        konten,
        "passiva.A.V".into(),
        KontoWert {
            konto: None,
            bezeichnung: "Ergebnis des Wirtschaftsjahres laut GuV".into(),
            wert: a,
            vergleich: v,
            virtuell: Some("ergebnis".into()),
        },
    );
    ergebnis
}

/// The parts of a Bilanz: both sides as trees, the result of the year in both columns, the booked
/// Konten without a position.
pub struct BilanzTeile {
    pub aktiva: Vec<Knoten>,
    pub passiva: Vec<Knoten>,
    pub ergebnis: Betrag,
    pub ergebnis_v: Betrag,
    pub ohne: Vec<String>,
}

/// The computed lines of the equity in the caller's language.
fn virtuell_benennen(ctx: &Ctx, knoten: &mut [Knoten]) {
    for n in knoten {
        for k in &mut n.konten {
            match k.virtuell.as_deref() {
                Some("vortrag") => {
                    k.bezeichnung = tx(
                        ctx,
                        "Result of earlier Wirtschaftsjahre, not carried forward",
                        "Ergebnis früherer Wirtschaftsjahre, nicht vorgetragen",
                    )
                }
                Some("ergebnis") => {
                    k.bezeichnung = tx(
                        ctx,
                        "Result of the Wirtschaftsjahr according to the GuV",
                        "Ergebnis des Wirtschaftsjahres laut GuV",
                    )
                }
                Some("anfangskapital") => k.bezeichnung = tx(ctx, "Opening capital", "Anfangskapital"),
                Some("einlagen") => k.bezeichnung = tx(ctx, "Einlagen of the owner", "Einlagen des Inhabers"),
                Some("entnahmen") => k.bezeichnung = tx(ctx, "Entnahmen of the owner", "Entnahmen des Inhabers"),
                _ => {}
            }
        }
        if let Some(d) = &mut n.davon {
            d.bezeichnung = match d.virtuell.as_deref() {
                Some("davon_gewinnvortrag") => tx(ctx, "of which Gewinnvortrag", "davon Gewinnvortrag"),
                Some("davon_nachschusskapital") => tx(
                    ctx,
                    "of which called-up Nachschusskapital",
                    "davon eingefordertes Nachschusskapital",
                ),
                _ => tx(ctx, "of which Verlustvortrag", "davon Verlustvortrag"),
            };
        }
        virtuell_benennen(ctx, &mut n.kinder);
    }
}

/// The equity of an Einzelunternehmen as one item (§ 247 Abs. 1 HGB; kb jahresabschluss/
/// gliederung-bilanz-und-guv.md, "Eigenkapital des Einzelunternehmens rechnen"): Anfangskapital
/// (the capital Konten and any other equity Konto, with a result of earlier years not carried
/// forward), Einlagen, Entnahmen and the result of the year, each a computed line.
fn eigenkapital_ein_posten(b: &Basis, passiva: &mut [Knoten]) {
    let Some(ek) = passiva.iter_mut().find(|n| n.position == "passiva.A") else {
        return;
    };
    fn alle(n: &Knoten, out: &mut Vec<KontoWert>) {
        out.extend(n.konten.iter().cloned());
        for c in &n.kinder {
            alle(c, out);
        }
    }
    let mut konten = vec![];
    alle(ek, &mut konten);
    let teile = ["anfangskapital", "einlagen", "entnahmen", "ergebnis"];
    let mut summe = [(Betrag::ZERO, Betrag::ZERO); 4];
    for k in &konten {
        let teil = match (
            k.virtuell.as_deref(),
            k.konto
                .as_deref()
                .and_then(|nr| b.konto(nr))
                .and_then(|x| x.eigenkapital.as_deref()),
        ) {
            (Some("ergebnis"), _) => 3,
            (_, Some("einlage")) => 1,
            (_, Some("entnahme")) => 2,
            _ => 0,
        };
        summe[teil].0 += k.wert;
        summe[teil].1 += k.vergleich;
    }
    ek.kinder.clear();
    ek.konten = teile
        .iter()
        .zip(summe)
        .map(|(t, (wert, vergleich))| KontoWert {
            konto: None,
            bezeichnung: (*t).into(),
            wert,
            vergleich,
            virtuell: Some((*t).into()),
        })
        .collect();
}

/// A balance on a Konto without a position is never left out of a Bilanz: the Bilanz is refused,
/// naming the Konto and, where the block of a Konto ending in 0 has a Konto ending in 1 with a
/// position (the Einzelunternehmen counterpart, kb jahresabschluss/gliederung-bilanz-und-guv.md,
/// Einzelunternehmen und Personengesellschaften), that Konto.
pub fn ohne_position_pruefen(b: &Basis, ohne: &[String]) -> Result<(), Error> {
    if ohne.is_empty() {
        return Ok(());
    }
    let mit_position = |nr: &str| {
        b.konto(nr).is_some_and(|k| k.position.is_some())
            || decuma_buchhaltung::regeln::position_der_nummer(&b.plan.gliederung, &b.plan.version.kennung, nr)
                .is_some()
    };
    let wege: Vec<String> = ohne
        .iter()
        .filter_map(|nr| {
            let eins = format!("{}1", nr.strip_suffix('0')?);
            mit_position(&eins).then(|| format!("{nr} -> {eins}"))
        })
        .collect();
    let liste = ohne.join(", ");
    let (next, next_de) = if wege.is_empty() {
        (
            format!(
                "Rebook them by Storno and a new Buchung on a Konto with a position (chart_of_accounts.get shows the positions): {liste}."
            ),
            format!(
                "Buche sie per Storno und neuer Buchung auf ein Konto mit Posten um (chart_of_accounts.get zeigt die Posten): {liste}."
            ),
        )
    } else {
        (
            format!(
                "Rebook them by Storno and a new Buchung on the Konto of the Einzelunternehmen: {}.",
                wege.join(", ")
            ),
            format!(
                "Buche sie per Storno und neuer Buchung auf das Konto des Einzelunternehmens um: {}.",
                wege.join(", ")
            ),
        )
    };
    Err(Error::new(
        Code::Conflict,
        format!("the Bilanz cannot show the balance of Konto {liste}: it belongs to no position"),
    )
    .de(format!(
        "Die Bilanz kann den Saldo von Konto {liste} nicht zeigen: Es gehört zu keinem Posten."
    ))
    .next(next)
    .next_de(next_de))
}

/// The Bilanz on `b.z.bis` (comparison `b.v.bis`) in a form.
pub fn bilanz(b: &Basis, form: Form) -> BilanzTeile {
    let (mut konten, mut ohne) = (BTreeMap::new(), vec![]);
    let ergebnis = bilanz_spalte(b, b.z.bis, 0, &mut konten, &mut ohne);
    let ergebnis_v = match b.v {
        Some(v) => bilanz_spalte(b, v.bis, 1, &mut konten, &mut ohne),
        None => Betrag::ZERO,
    };
    // Partial use of the result (§ 268 Abs. 1 Satz 2 HGB): Bilanzgewinn/Bilanzverlust stands in place of A.IV and A.V.
    let mut vortrag: Option<(Betrag, Betrag)> = None;
    if konten
        .get("passiva.A.VI")
        .is_some_and(|v| v.iter().any(|k| !k.wert.is_zero() || !k.vergleich.is_zero()))
    {
        let ist_vortrag = |k: &KontoWert| {
            k.konto
                .as_deref()
                .and_then(|nr| b.konto(nr))
                .is_some_and(|x| x.eigenkapital.as_deref() == Some("vortrag"))
        };
        let mut v = konten["passiva.A.VI"]
            .iter()
            .filter(|k| ist_vortrag(k))
            .fold((Betrag::ZERO, Betrag::ZERO), |a, k| (a.0 + k.wert, a.1 + k.vergleich));
        for k in konten.get("passiva.A.IV").into_iter().flatten() {
            v = (v.0 + k.wert, v.1 + k.vergleich);
        }
        vortrag = Some(v);
        for p in ["passiva.A.IV", "passiva.A.V"] {
            if let Some(v) = konten.remove(p) {
                konten.entry("passiva.A.VI".into()).or_default().extend(v);
            }
        }
    }
    // § 42 Abs. 2 Satz 3 GmbHG: the amount of the claim on called-up Nachschüsse stands in the
    // Kapitalrücklage separately (kb jahresabschluss/gliederung-bilanz-und-guv.md, "Kapitalrücklage
    // und eingeforderte Nachschüsse in beiden Kontenrahmen"; ja-bilanz-028).
    let nachschuss = konten
        .get("aktiva.B.II.eingeforderte_nachschuesse")
        .into_iter()
        .flatten()
        .fold((Betrag::ZERO, Betrag::ZERO), |a, k: &KontoWert| {
            (a.0 + k.wert, a.1 + k.vergleich)
        });
    let g = &b.plan.gliederung;
    let max = match form {
        Form::Gross => 3,
        Form::Klein => 2,
        Form::Kleinst => 1,
    };
    let mut sichtbar_konten: BTreeMap<String, Vec<KontoWert>> = BTreeMap::new();
    for (pos, ks) in konten {
        for k in ks {
            add(&mut sichtbar_konten, sichtbar(g, &pos, max), k);
        }
    }
    let seite = |s: &str| -> Vec<&PositionRegel> {
        g.iter()
            .filter(|p| p.schluessel.starts_with(s) && p.ebene <= max)
            .collect()
    };
    let mut aktiva = baum(&seite("aktiva."), None, &mut sichtbar_konten);
    let mut passiva = baum(&seite("passiva."), None, &mut sichtbar_konten);
    leerposten_weg(&mut aktiva);
    leerposten_weg(&mut passiva);
    if let (Some((w, v)), true) = (vortrag, max > 1)
        && (!w.is_zero() || !v.is_zero())
        && let Some(n) = passiva
            .iter_mut()
            .flat_map(|n| n.kinder.iter_mut())
            .find(|n| n.position == "passiva.A.VI")
    {
        let gewinn = if w.is_zero() {
            v > Betrag::ZERO
        } else {
            w > Betrag::ZERO
        };
        n.davon = Some(KontoWert {
            konto: None,
            bezeichnung: if gewinn {
                "davon Gewinnvortrag"
            } else {
                "davon Verlustvortrag"
            }
            .into(),
            wert: w.abs(),
            vergleich: v.abs(),
            virtuell: Some(
                if gewinn {
                    "davon_gewinnvortrag"
                } else {
                    "davon_verlustvortrag"
                }
                .into(),
            ),
        });
    }
    if nachschuss != (Betrag::ZERO, Betrag::ZERO)
        && let Some(n) = passiva
            .iter_mut()
            .flat_map(|n| n.kinder.iter_mut())
            .find(|n| n.position == "passiva.A.II")
    {
        n.davon = Some(KontoWert {
            konto: None,
            bezeichnung: "davon eingefordertes Nachschusskapital".into(),
            wert: nachschuss.0,
            vergleich: nachschuss.1,
            virtuell: Some("davon_nachschusskapital".into()),
        });
    }
    if b.einzelunternehmen {
        eigenkapital_ein_posten(b, &mut passiva);
    }
    BilanzTeile {
        aktiva,
        passiva,
        ergebnis,
        ergebnis_v,
        ohne,
    }
}

pub struct Bilanz;

impl Command for Bilanz {
    const NAME: &'static str = "report.balance_sheet";
    const DESCRIPTION: &'static str = "Bilanz on a Stichtag (bis) as a tree in the layout of § 266 HGB, positions open to their Konten, with the comparison Stichtag and the check Aktiva = Passiva.";
    const KIND: Kind = Kind::Query;
    type Payload = Berichtsabfrage;
    type Output = BilanzAusgabe;
    async fn handle(q: Berichtsabfrage, ctx: &mut Ctx) -> Result<BilanzAusgabe, Error> {
        bilanz_fuer_rechtsform(ctx).await?;
        let b = basis(ctx, &q, true).await?;
        mit_bilanz(ctx, b.z.bis).await?;
        bilanz_ausgabe(ctx, &b, &q).await
    }
}

/// The Bilanz of a Basis as `report.balance_sheet` answers it (tree, totals, check, notes, CSV).
pub async fn bilanz_ausgabe(ctx: &mut Ctx, b: &Basis, q: &Berichtsabfrage) -> Result<BilanzAusgabe, Error> {
    let BilanzTeile {
        aktiva,
        mut passiva,
        ergebnis,
        ergebnis_v,
        mut ohne,
    } = bilanz(b, q.form);
    virtuell_benennen(ctx, &mut passiva);
    {
        let mut o = ohne.clone();
        o.sort();
        o.dedup();
        ohne_position_pruefen(b, &o)?;
    }
    let s =
        |k: &[Knoten]| -> (Betrag, Betrag) { (k.iter().map(|n| n.wert).sum(), k.iter().map(|n| n.vergleich).sum()) };
    let ((sa, sav), (sp, spv)) = (s(&aktiva), s(&passiva));
    let mut rows = vec![];
    baum_csv(&aktiva, 0, "aktiva", &mut rows);
    rows.push(summe_csv("aktiva", tx(ctx, "Total Aktiva", "Summe Aktiva"), sa, sav));
    baum_csv(&passiva, 0, "passiva", &mut rows);
    rows.push(summe_csv("passiva", tx(ctx, "Total Passiva", "Summe Passiva"), sp, spv));
    let csv = csv_text(BAUM_CSV, &rows);
    let mut kopf = kopf(ctx, b, q.format, Some(csv)).await?;
    kopf.hinweise.push(vor_abschluss(ctx, b.z.bis));
    ohne.sort();
    ohne.dedup();
    kopf.hinweise.extend(ohne_position(ctx, &ohne));
    // A payment to or from the Finanzamt that no Meldung is assigned to is never placed in a
    // year by its date; the report says so (the assignment is a Rückfrage of the payment).
    let n = b
        .zeilen
        .iter()
        .filter(|z| {
            z.datum <= b.z.bis
                && z.posten.is_none()
                && b.konto(&z.konto).and_then(|k| k.seitenwechsel.as_deref()) == Some("saldiert_finanzamt")
        })
        .count();
    if n > 0 {
        kopf.hinweise.push(Hinweis {
                code: "steuerzahlung_ohne_meldung".into(),
                text: tx(
                    ctx,
                    format!("{n} lines on the Umsatzsteuer Konten belong to no Meldung (a payment or refund without reference, a collective payment, a refund the Finanzamt offset, or a tax line in no Voranmeldung). Which Meldung do they belong to? Until then they stand by their own balance and count in no year."),
                    format!("{n} Zeilen auf den Umsatzsteuerkonten gehören zu keiner Meldung (Zahlung oder Erstattung ohne Bezug, Sammelzahlung, vom Finanzamt verrechnete Erstattung oder Steuerzeile in keiner Voranmeldung). Zu welcher Meldung gehören sie? Bis dahin stehen sie mit ihrem eigenen Saldo da und zählen in kein Jahr."),
                ),
                anzahl: Some(n as i64),
                betrag: None,
                datum: None,
            });
    }
    let ek: Betrag = passiva
        .iter()
        .filter(|n| n.position == "passiva.A")
        .map(|n| n.wert)
        .sum();
    if ek < Betrag::ZERO {
        kopf.hinweise.push(Hinweis {
                code: "fehlbetrag".into(),
                text: tx(
                    ctx,
                    "Equity is negative; in a Jahresabschluss it is shown as a deficit not covered by equity (§ 268 Abs. 3 HGB).",
                    "Das Eigenkapital ist negativ; im Jahresabschluss steht es als nicht durch Eigenkapital gedeckter Fehlbetrag (§ 268 Abs. 3 HGB).",
                ),
                anzahl: None,
                betrag: Some(-ek),
                datum: None,
            });
    }
    let wj = b.wj_beginn(b.z.bis);
    Ok(BilanzAusgabe {
        kopf,
        form: q.form,
        stichtag: b.z.bis,
        vergleich_stichtag: b.v.map(|v| v.bis),
        aktiva,
        passiva,
        summe_aktiva: sa,
        summe_passiva: sp,
        summe_aktiva_vergleich: sav,
        summe_passiva_vergleich: spv,
        geprueft: sa == sp,
        differenz: sa - sp,
        ergebnis: Ergebnis {
            wert: ergebnis,
            vergleich: ergebnis_v,
            guv: Zeitraum { von: wj, bis: b.z.bis },
        },
    })
}

// ---------- BWA ----------

#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BwaRegel {
    pub schluessel: String,
    pub bezeichnung: String,
    /// konten, summe, ueberschrift, nicht_zugeordnet.
    pub art: String,
    #[serde(default)]
    pub bereiche: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    pub summe: Vec<String>,
    #[serde(default, skip_serializing)]
    pub quelle: Option<regeln::Quelle>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct BwaZeile {
    pub zeile: String,
    #[serde(rename = "name")]
    pub bezeichnung: String,
    #[serde(rename = "kind")]
    pub art: String,
    pub wert: Betrag,
    pub kumuliert: Betrag,
    pub vergleich: Betrag,
    /// Percent of the first interim sum (Gesamtleistung), null when it is zero.
    pub anteil: Option<Betrag>,
    pub konten: Vec<KontoWert>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct BwaAusgabe {
    #[serde(flatten)]
    pub kopf: Kopf,
    pub schema: KontenrahmenKurz,
    #[serde(rename = "rows")]
    pub zeilen: Vec<BwaZeile>,
    /// The last row.
    #[serde(rename = "result")]
    pub ergebnis: Betrag,
    /// The result of the GuV of the same period: equal to `ergebnis` to the cent.
    pub ergebnis_guv: Betrag,
}

/// The row of a Konto with a contribution `c` (Erträge positive): a range that holds its number,
/// with ":soll" only for a Soll balance and ":haben" only for a Haben balance; else row 22.
pub fn bwa_zeile<'a>(schema: &'a [BwaRegel], kennung: &str, nr: &str, c: Betrag) -> Option<&'a BwaRegel> {
    schema.iter().filter(|r| r.art == "konten").find(|r| {
        r.bereiche.get(kennung).is_some_and(|b| {
            b.iter().any(|x| {
                regeln::im_bereich(x, nr)
                    && match x.split_once(':').map(|(_, s)| s) {
                        Some("soll") => c < Betrag::ZERO,
                        Some("haben") => c > Betrag::ZERO,
                        _ => true,
                    }
            })
        })
    })
}

/// The BWA rows of the scheme for the Basis: the period, cumulated from the start of the
/// Wirtschaftsjahr, the comparison; the last row and the GuV result of the period.
pub fn bwa(b: &Basis, schema: &[BwaRegel]) -> (Vec<BwaZeile>, Betrag, Betrag) {
    let kennung = b.plan.version.kennung.clone();
    let kum = Zeitraum {
        von: b.wj_beginn(b.z.bis),
        bis: b.z.bis,
    };
    let spalten = [Some(b.z), Some(kum), b.v].map(|r| r.map(|r| b.erfolg_werte(r)).unwrap_or_default());
    let mut werte: BTreeMap<String, [Betrag; 3]> = BTreeMap::new();
    let mut konten: BTreeMap<String, Vec<KontoWert>> = BTreeMap::new();
    let fang = schema
        .iter()
        .find(|r| r.art == "nicht_zugeordnet")
        .map(|r| r.schluessel.clone())
        .unwrap_or_default();
    for (i, s) in spalten.iter().enumerate() {
        for (nr, c) in s {
            let zeile = bwa_zeile(schema, &kennung, nr, *c).map_or(fang.clone(), |r| r.schluessel.clone());
            werte.entry(zeile.clone()).or_default()[i] += *c;
            if i != 1 {
                let (w, x) = if i == 0 { (*c, Betrag::ZERO) } else { (Betrag::ZERO, *c) };
                add(
                    &mut konten,
                    zeile,
                    KontoWert {
                        konto: Some(nr.clone()),
                        bezeichnung: b.bezeichnung(nr),
                        wert: w,
                        vergleich: x,
                        virtuell: None,
                    },
                );
            }
        }
    }
    // Rows of kind konten and the catch-all from the Konten; sums from the rows they name.
    let mut zeilen: Vec<BwaZeile> = vec![];
    for r in schema {
        let w = match r.art.as_str() {
            "summe" => {
                let mut s = [Betrag::ZERO; 3];
                for n in &r.summe {
                    if let Some(z) = zeilen.iter().find(|z| &z.zeile == n) {
                        s[0] += z.wert;
                        s[1] += z.kumuliert;
                        s[2] += z.vergleich;
                    }
                }
                s
            }
            "ueberschrift" => [Betrag::ZERO; 3],
            _ => werte.get(&r.schluessel).copied().unwrap_or_default(),
        };
        if r.art == "nicht_zugeordnet" && w.iter().all(|x| x.is_zero()) {
            continue;
        }
        let mut ks = konten.remove(&r.schluessel).unwrap_or_default();
        ks.retain(|k| !k.wert.is_zero() || !k.vergleich.is_zero());
        zeilen.push(BwaZeile {
            zeile: r.schluessel.clone(),
            bezeichnung: r.bezeichnung.clone(),
            art: r.art.clone(),
            wert: w[0],
            kumuliert: w[1],
            vergleich: w[2],
            anteil: None,
            konten: ks,
        });
    }
    let basis_wert = zeilen
        .iter()
        .find(|z| z.art == "summe")
        .map(|z| z.wert)
        .unwrap_or_default();
    for z in &mut zeilen {
        if !basis_wert.is_zero() && z.art != "ueberschrift" {
            z.anteil = Some((z.wert * Betrag::ONE_HUNDRED / basis_wert).round_dp(2));
        }
    }
    let ergebnis = zeilen.last().map(|z| z.wert).unwrap_or_default();
    let ergebnis_guv = spalten[0].values().copied().sum();
    (zeilen, ergebnis, ergebnis_guv)
}

pub struct Bwa;

impl Command for Bwa {
    const NAME: &'static str = "report.bwa";
    const DESCRIPTION: &'static str = "The short-term result statement (BWA) of a period, cumulated from the start of the Wirtschaftsjahr, with the comparison: rows of the product's own scheme (rule data), each open to its Konten.";
    const KIND: Kind = Kind::Query;
    type Payload = Berichtsabfrage;
    type Output = BwaAusgabe;
    async fn handle(q: Berichtsabfrage, ctx: &mut Ctx) -> Result<BwaAusgabe, Error> {
        let b = basis(ctx, &q, false).await?;
        let v = regeln::version(ctx, "bwa", "standard", b.z.bis).await?;
        let schema: Vec<BwaRegel> = v.eintraege()?;
        let (zeilen, ergebnis, ergebnis_guv) = bwa(&b, &schema);
        let rows: Vec<Vec<String>> = zeilen
            .iter()
            .map(|z| {
                vec![
                    z.zeile.clone(),
                    z.bezeichnung.clone(),
                    zwei(z.wert),
                    zwei(z.kumuliert),
                    zwei(z.vergleich),
                ]
            })
            .collect();
        let csv = csv_text(&["zeile", "bezeichnung", "wert", "kumuliert", "vergleich"], &rows);
        let mut kopf = kopf(ctx, &b, q.format, Some(csv)).await?;
        kopf.hinweise.push(vor_abschluss(ctx, b.z.bis));
        Ok(BwaAusgabe {
            kopf,
            schema: KontenrahmenKurz {
                kennung: v.kennung.clone(),
                gueltig_ab: v.gueltig_ab,
            },
            zeilen,
            ergebnis,
            ergebnis_guv,
        })
    }
}

// ---------- Kostenstellen ----------

#[derive(Serialize, schemars::JsonSchema)]
pub struct KostenstellenZeile {
    #[serde(rename = "cost_center_id")]
    pub kostenstelle_id: Option<Uuid>,
    #[serde(rename = "number")]
    pub nummer: Option<String>,
    #[serde(rename = "name")]
    pub bezeichnung: String,
    #[serde(rename = "archived")]
    pub archiviert: bool,
    /// Signed as they enter the result: revenue positive, cost negative.
    pub ertrag: Betrag,
    pub aufwand: Betrag,
    #[serde(rename = "result")]
    pub ergebnis: Betrag,
    pub ergebnis_vergleich: Betrag,
    pub konten: Vec<KontoWert>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct KostenstellenAusgabe {
    #[serde(flatten)]
    pub kopf: Kopf,
    #[serde(rename = "cost_centers")]
    pub kostenstellen: Vec<KostenstellenZeile>,
    /// The sums over every row (the CSV's last line).
    pub totals: CostCenterTotals,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct CostCenterTotals {
    pub income: Betrag,
    pub expense: Betrag,
    pub result: Betrag,
    pub result_comparison: Betrag,
}

pub struct Kostenstellen;

impl Command for Kostenstellen {
    const NAME: &'static str = "report.cost_centers";
    const DESCRIPTION: &'static str =
        "Revenue and cost of a period per Kostenstelle (the lines without Kostenstelle last), each open to its Konten.";
    const KIND: Kind = Kind::Query;
    type Payload = Berichtsabfrage;
    type Output = KostenstellenAusgabe;
    async fn handle(mut q: Berichtsabfrage, ctx: &mut Ctx) -> Result<KostenstellenAusgabe, Error> {
        q.kostenstelle_id = None;
        let b = basis(ctx, &q, false).await?;
        let alle = decuma_buchhaltung::kostenstelle::alle(ctx).await?;
        let mut ids: Vec<Option<Uuid>> = alle.iter().map(|k| Some(k.kostenstelle_id)).collect();
        ids.push(None);
        let mut out = vec![];
        for id in ids {
            let werte = |r: Zeitraum| {
                let mut m: BTreeMap<String, Betrag> = BTreeMap::new();
                for z in b
                    .zeilen
                    .iter()
                    .filter(|z| z.datum >= r.von && z.datum <= r.bis && z.kostenstelle == id && b.erfolg(&z.konto))
                {
                    *m.entry(z.konto.clone()).or_default() -= z.saldo();
                }
                m
            };
            let (a, v) = (werte(b.z), b.v.map(werte).unwrap_or_default());
            let mut konten: Vec<KontoWert> = a
                .keys()
                .chain(v.keys())
                .collect::<std::collections::BTreeSet<_>>()
                .into_iter()
                .map(|nr| KontoWert {
                    konto: Some(nr.clone()),
                    bezeichnung: b.bezeichnung(nr),
                    wert: a.get(nr).copied().unwrap_or_default(),
                    vergleich: v.get(nr).copied().unwrap_or_default(),
                    virtuell: None,
                })
                .collect();
            konten.retain(|k| !k.wert.is_zero() || !k.vergleich.is_zero());
            let ist_ertrag = |nr: &str| b.konto(nr).is_some_and(|k| k.art == "ertrag");
            let k = id.and_then(|i| alle.iter().find(|k| k.kostenstelle_id == i));
            if k.is_none() && konten.is_empty() {
                continue;
            }
            out.push(KostenstellenZeile {
                kostenstelle_id: id,
                nummer: k.map(|k| k.nummer.clone()),
                bezeichnung: k.map_or_else(
                    || tx(ctx, "without Kostenstelle", "ohne Kostenstelle"),
                    |k| k.bezeichnung.clone(),
                ),
                archiviert: k.is_some_and(|k| k.archiviert_am.is_some()),
                ertrag: a.iter().filter(|(n, _)| ist_ertrag(n)).map(|(_, w)| *w).sum(),
                aufwand: a.iter().filter(|(n, _)| !ist_ertrag(n)).map(|(_, w)| *w).sum(),
                ergebnis: a.values().copied().sum(),
                ergebnis_vergleich: v.values().copied().sum(),
                konten,
            });
        }
        let mut rows: Vec<Vec<String>> = out
            .iter()
            .map(|k| {
                vec![
                    k.nummer.clone().unwrap_or_default(),
                    k.bezeichnung.clone(),
                    zwei(k.ertrag),
                    zwei(k.aufwand),
                    zwei(k.ergebnis),
                    zwei(k.ergebnis_vergleich),
                ]
            })
            .collect();
        let summe = |f: fn(&KostenstellenZeile) -> Betrag| out.iter().map(f).sum();
        let totals = CostCenterTotals {
            income: summe(|k| k.ertrag),
            expense: summe(|k| k.aufwand),
            result: summe(|k| k.ergebnis),
            result_comparison: summe(|k| k.ergebnis_vergleich),
        };
        rows.push(vec![
            String::new(),
            tx(ctx, "Result", "Ergebnis"),
            zwei(totals.income),
            zwei(totals.expense),
            zwei(totals.result),
            zwei(totals.result_comparison),
        ]);
        let csv = csv_text(
            &["nummer", "bezeichnung", "ertrag", "aufwand", "ergebnis", "vergleich"],
            &rows,
        );
        let kopf = kopf(ctx, &b, q.format, Some(csv)).await?;
        Ok(KostenstellenAusgabe {
            kopf,
            kostenstellen: out,
            totals,
        })
    }
}

// ---------- Liquidität ----------

#[derive(Serialize, schemars::JsonSchema)]
pub struct Bestandskonto {
    pub konto: String,
    #[serde(rename = "name")]
    pub bezeichnung: String,
    #[serde(rename = "bank_account_id")]
    pub bankkonto_id: Option<Uuid>,
    pub saldo: Betrag,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Bestand {
    #[serde(rename = "amount")]
    pub betrag: Betrag,
    pub konten: Vec<Bestandskonto>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Woche {
    pub von: NaiveDate,
    pub bis: NaiveDate,
    pub eingaenge: Betrag,
    pub ausgaenge: Betrag,
    pub steuern: Betrag,
    /// The balance at the end of the week.
    pub bestand: Betrag,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Zahlungsposten {
    /// forderung, verbindlichkeit or meldung.
    #[serde(rename = "kind")]
    pub art: String,
    #[serde(rename = "date")]
    pub datum: NaiveDate,
    #[serde(rename = "amount")]
    pub betrag: Betrag,
    pub text: String,
    #[serde(rename = "open_item_id", alias = "posten_id")]
    pub posten_id: Option<Uuid>,
    pub meldung: Option<String>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct LiquiditaetAusgabe {
    #[serde(flatten)]
    pub kopf: Kopf,
    #[serde(rename = "today")]
    pub heute: NaiveDate,
    pub letzte_bankdaten: Option<NaiveDate>,
    pub bestand: Bestand,
    pub wochen: Vec<Woche>,
    pub posten: Vec<Zahlungsposten>,
}

/// The unpaid tax payments as Liquidität items.
fn steuerposten(z: &[decuma_meldung::befehle::Steuerzahlung]) -> Vec<Zahlungsposten> {
    z.iter()
        .filter(|s| !s.bezahlt)
        .map(|s| Zahlungsposten {
            art: "meldung".into(),
            datum: s.faellig_am,
            betrag: s.betrag,
            text: s.bezeichnung.clone(),
            posten_id: None,
            meldung: Some(s.meldung.clone()),
        })
        .collect()
}

/// The balance of the cash Konten (position Aktiva B. IV., also with a credit balance) on a day.
fn liquide(b: &Basis, tag: NaiveDate) -> Betrag {
    b.salden_bis(tag)
        .into_iter()
        .filter(|(nr, _)| b.position(nr) == Some("aktiva.B.IV"))
        .map(|(_, s)| s)
        .sum()
}

pub struct Liquiditaet;

impl Command for Liquiditaet {
    const NAME: &'static str = "report.liquidity";
    const DESCRIPTION: &'static str = "Liquidität: the balance of Bankkonten and Kasse today and eight weeks ahead from Offene Posten, the tax due from Meldungen and the unpaid payroll items (net wages, contributions, Lohnsteuer), with the day of the last bank data.";
    const KIND: Kind = Kind::Query;
    type Payload = Berichtsabfrage;
    type Output = LiquiditaetAusgabe;
    async fn handle(mut q: Berichtsabfrage, ctx: &mut Ctx) -> Result<LiquiditaetAusgabe, Error> {
        let heute = ctx.heute();
        let start = heute - Duration::days(heute.weekday().num_days_from_monday() as i64);
        let ende = start + Duration::days(8 * 7 - 1);
        q.von = Some(start);
        q.bis = Some(heute);
        q.ohne_vergleich = true;
        q.kostenstelle_id = None;
        let b = basis(ctx, &q, false).await?;
        let banken: Vec<(Uuid, String)> = sqlx::query_as("select id, konto from bankkonto where betrieb_id = $1")
            .bind(b.betrieb)
            .fetch_all(ctx.db())
            .await?;
        let konten: Vec<Bestandskonto> = b
            .salden_bis(heute)
            .into_iter()
            .filter(|(nr, _)| b.position(nr) == Some("aktiva.B.IV"))
            .map(|(nr, saldo)| Bestandskonto {
                bezeichnung: b.bezeichnung(&nr),
                bankkonto_id: banken.iter().find(|(_, k)| *k == nr).map(|(i, _)| *i),
                konto: nr,
                saldo,
            })
            .collect();
        let bestand = Bestand {
            betrag: konten.iter().map(|k| k.saldo).sum(),
            konten,
        };
        let letzte_bankdaten: Option<NaiveDate> = sqlx::query_scalar(
            "select greatest((select max(u.buchungstag) from bankumsatz u join bankkonto k on k.id = u.bankkonto_id where k.betrieb_id = $1),
                             (select max(z.datum) from zahlung z join buchung x on x.id = z.buchung_id where z.weg = 'bank' and x.betrieb_id = $1))",
        )
        .bind(b.betrieb)
        .fetch_one(ctx.db())
        .await?;
        let mut posten = vec![];
        // Every open Posten of this Betrieb, page by page (the list holds those of the Mandant).
        let eigene: std::collections::HashSet<Uuid> =
            sqlx::query_scalar::<_, Uuid>("select id from buchung where betrieb_id = $1")
                .bind(b.betrieb)
                .fetch_all(ctx.db())
                .await?
                .into_iter()
                .collect();
        let mut offen = vec![];
        for seite in 1.. {
            let l = decuma_buchhaltung::zahlung::posten_liste(
                serde_json::from_value(serde_json::json!({
                    "bis": heute, "filter": {"state": ["offen"]}, "per_page": 500, "page": seite
                }))
                .map_err(internal)?,
                ctx,
                &Default::default(),
            )
            .await?;
            let n = l.liste.zeilen.len();
            offen.extend(l.liste.zeilen);
            if n < 500 {
                break;
            }
        }
        // The forecast stays complete: payroll without "Sieht Lohn" as a neutral line.
        let verborgen = decuma_mandant::richtlinie::lohn_verborgen(ctx).await?;
        for p in offen.into_iter().filter(|p| eigene.contains(&p.buchung_id)) {
            let v = serde_json::to_value(&p).map_err(internal)?;
            let art = v["kind"].as_str().unwrap_or_default().to_string();
            let rest: Betrag = serde_json::from_value(v["remainder"].clone()).map_err(internal)?;
            let datum: NaiveDate = serde_json::from_value(v["date"].clone()).map_err(internal)?;
            posten.push(Zahlungsposten {
                art,
                datum: datum.max(start),
                betrag: rest,
                text: match verborgen.get(&p.buchung_id) {
                    Some(l) => format!("Lohn {}", l.monat.format("%Y-%m")),
                    None => v["text"].as_str().unwrap_or_default().to_string(),
                },
                posten_id: serde_json::from_value(v["posten_id"].clone())
                    .ok()
                    .filter(|_| !verborgen.contains_key(&p.buchung_id)),
                meldung: None,
            });
        }
        // The unpaid tax of Meldungen whose payment day lies from today to the end of the eighth week.
        if let Ok(z) = decuma_meldung::befehle::steuerzahlungen(ctx, heute, ende).await {
            posten.extend(steuerposten(&z));
        }
        // Payroll: every item of a settled month not recorded or matched as paid (net wages and
        // contributions as Verbindlichkeiten, the Lohnsteuer with the taxes), overdue ones today.
        // Without "Sieht Lohn" one neutral line per payroll month and kind with the sum and the
        // earliest due day of the kind (the forecast keeps when the money goes), no recipient.
        let lohn = decuma_mandant::richtlinie::sieht_lohn(ctx).await?;
        if let Ok(z) = decuma_lohn::zahlung::offene_posten(ctx, b.betrieb, ende).await {
            let mut neutral: BTreeMap<(NaiveDate, String), Zahlungsposten> = BTreeMap::new();
            for (monat, x) in z {
                let p = Zahlungsposten {
                    art: if x.gruppe == decuma_lohn::zahlung::Gruppe::Lohnsteuer {
                        "meldung"
                    } else {
                        "verbindlichkeit"
                    }
                    .into(),
                    datum: x.faellig.unwrap_or(ende).max(start),
                    betrag: x.betrag,
                    text: x.empfaenger,
                    posten_id: None,
                    meldung: None,
                };
                if lohn {
                    posten.push(p);
                    continue;
                }
                let art = x.schluessel.split('-').next().unwrap_or_default().to_string();
                let n = neutral.entry((monat, art)).or_insert(Zahlungsposten {
                    text: format!("Lohn {}", monat.format("%Y-%m")),
                    betrag: Betrag::ZERO,
                    ..p
                });
                n.betrag += x.betrag;
                n.datum = n.datum.min(x.faellig.unwrap_or(ende).max(start));
            }
            posten.extend(neutral.into_values());
        }
        posten.sort_by_key(|p| p.datum);
        let mut stand = bestand.betrag;
        let mut wochen = vec![];
        for w in 0..8 {
            let (von, bis) = (start + Duration::days(w * 7), start + Duration::days(w * 7 + 6));
            let im = |p: &&Zahlungsposten| p.datum >= von && p.datum <= bis;
            let summe = |art: &str| {
                posten
                    .iter()
                    .filter(im)
                    .filter(|p| p.art == art)
                    .map(|p| p.betrag)
                    .sum::<Betrag>()
            };
            let (e, a, s) = (summe("forderung"), summe("verbindlichkeit"), summe("meldung"));
            stand += e - a - s;
            wochen.push(Woche {
                von,
                bis,
                eingaenge: e,
                ausgaenge: a,
                steuern: s,
                bestand: stand,
            });
        }
        let rows: Vec<Vec<String>> = wochen
            .iter()
            .map(|w| {
                vec![
                    w.von.to_string(),
                    w.bis.to_string(),
                    zwei(w.eingaenge),
                    zwei(w.ausgaenge),
                    zwei(w.steuern),
                    zwei(w.bestand),
                ]
            })
            .collect();
        let csv = csv_text(&["von", "bis", "eingaenge", "ausgaenge", "steuern", "bestand"], &rows);
        let mut kopf = kopf(ctx, &b, q.format, Some(csv)).await?;
        kopf.hinweise.retain(|h| h.code != "offene_vorgaenge");
        kopf.hinweise.push(Hinweis {
            code: "letzte_bankdaten".into(),
            text: match letzte_bankdaten {
                Some(d) => tx(
                    ctx,
                    format!("The figure is as fresh as the last bank data: {d}."),
                    format!(
                        "Die Zahl ist so aktuell wie die letzten Bankdaten: {}.",
                        d.format("%d.%m.%Y")
                    ),
                ),
                None => tx(
                    ctx,
                    "No bank data yet: the balance comes from the Buchungen alone.",
                    "Noch keine Bankdaten: der Bestand kommt nur aus den Buchungen.",
                ),
            },
            anzahl: None,
            betrag: None,
            datum: letzte_bankdaten,
        });
        Ok(LiquiditaetAusgabe {
            kopf,
            heute,
            letzte_bankdaten,
            bestand,
            wochen,
            posten,
        })
    }
}

// ---------- Übersicht ----------

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "AuswertungKennzahl")]
pub struct Kennzahl {
    pub wert: Betrag,
    pub vergleich: Betrag,
    pub veraenderung: Betrag,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Kennzahlen {
    pub umsatz: Kennzahl,
    #[serde(rename = "result")]
    pub ergebnis: Kennzahl,
    pub liquiditaet: Kennzahl,
    pub offene_forderungen: Kennzahl,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "AuswertungMonat")]
pub struct Monat {
    #[serde(rename = "month")]
    pub monat: String,
    pub ertrag: Betrag,
    pub aufwand: Betrag,
    #[serde(rename = "result")]
    pub ergebnis: Betrag,
    pub liquiditaet: Betrag,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Groesste {
    pub konto: String,
    #[serde(rename = "name")]
    pub bezeichnung: String,
    #[serde(rename = "category")]
    pub kategorie: Option<String>,
    pub wert: Betrag,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct OffenePostenKurz {
    pub summe_forderungen: Betrag,
    pub summe_verbindlichkeiten: Betrag,
    pub altersklassen: Value,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct UmsatzsteuerZeitraum {
    pub meldung: String,
    pub von: NaiveDate,
    pub bis: NaiveDate,
    pub zahllast: Betrag,
    #[serde(rename = "state")]
    pub zustand: String,
    /// The running Voranmeldungszeitraum: "Stand heute".
    pub stand_heute: bool,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct UebersichtAusgabe {
    #[serde(flatten)]
    pub kopf: Kopf,
    pub kennzahlen: Kennzahlen,
    #[serde(rename = "months")]
    pub monate: Vec<Monat>,
    pub groesste_ertraege: Vec<Groesste>,
    pub groesste_aufwendungen: Vec<Groesste>,
    pub offene_posten: OffenePostenKurz,
    pub umsatzsteuer: Vec<UmsatzsteuerZeitraum>,
}

pub async fn forderungen(ctx: &mut Ctx, tag: NaiveDate) -> Result<decuma_buchhaltung::zahlung::PostenListe, Error> {
    // Only its sums are shown.
    decuma_buchhaltung::zahlung::posten_liste(
        serde_json::from_value(serde_json::json!({"bis": tag, "filter": {"state": ["offen", "guthaben"]}}))
            .map_err(internal)?,
        ctx,
        &Default::default(),
    )
    .await
}

fn kennzahl(wert: Betrag, vergleich: Betrag) -> Kennzahl {
    Kennzahl {
        wert,
        vergleich,
        veraenderung: wert - vergleich,
    }
}

pub struct Uebersicht;

impl Command for Uebersicht {
    const NAME: &'static str = "report.overview";
    const DESCRIPTION: &'static str = "Übersicht of a period: revenue, result, liquidity and open receivables with the change against the comparison, revenue and cost per month, the largest Konten, Offene Posten by age and the Umsatzsteuer per Voranmeldungszeitraum.";
    const KIND: Kind = Kind::Query;
    type Payload = Berichtsabfrage;
    type Output = UebersichtAusgabe;
    async fn handle(mut q: Berichtsabfrage, ctx: &mut Ctx) -> Result<UebersichtAusgabe, Error> {
        q.kostenstelle_id = None;
        let mut b = basis(ctx, &q, false).await?;
        // At least the last twelve months up to bis, for the charts.
        let m0 = {
            let e = b.z.bis;
            let zwoelf = NaiveDate::from_ymd_opt(
                if e.month() == 12 { e.year() } else { e.year() - 1 },
                if e.month() == 12 { 1 } else { e.month() + 1 },
                1,
            )
            .expect("date");
            zwoelf.min(NaiveDate::from_ymd_opt(b.z.von.year(), b.z.von.month(), 1).expect("date"))
        };
        let umsatz = |b: &Basis, r: Zeitraum| -> Betrag {
            b.erfolg_werte(r)
                .into_iter()
                .filter(|(nr, _)| b.position(nr) == Some("guv.1"))
                .map(|(_, w)| w)
                .sum()
        };
        let ergebnis = |b: &Basis, r: Zeitraum| -> Betrag { b.erfolg_werte(r).values().copied().sum() };
        let v = b.v;
        let ov = forderungen(ctx, b.z.bis).await?;
        let ov_v = match v {
            Some(v) => forderungen(ctx, v.bis).await?.summe_forderungen,
            None => Betrag::ZERO,
        };
        let kennzahlen = Kennzahlen {
            umsatz: kennzahl(umsatz(&b, b.z), v.map_or(Betrag::ZERO, |v| umsatz(&b, v))),
            ergebnis: kennzahl(ergebnis(&b, b.z), v.map_or(Betrag::ZERO, |v| ergebnis(&b, v))),
            liquiditaet: kennzahl(liquide(&b, b.z.bis), v.map_or(Betrag::ZERO, |v| liquide(&b, v.bis))),
            offene_forderungen: kennzahl(ov.summe_forderungen, ov_v),
        };
        let mut monate = vec![];
        let mut m = m0;
        while m <= b.z.bis {
            let e = monatsende(m.year(), m.month());
            let w = b.erfolg_werte(Zeitraum { von: m, bis: e });
            let ist_ertrag = |nr: &str| b.konto(nr).is_some_and(|k| k.art == "ertrag");
            monate.push(Monat {
                monat: format!("{:04}-{:02}", m.year(), m.month()),
                ertrag: w.iter().filter(|(n, _)| ist_ertrag(n)).map(|(_, x)| *x).sum(),
                aufwand: w.iter().filter(|(n, _)| !ist_ertrag(n)).map(|(_, x)| *x).sum(),
                ergebnis: w.values().copied().sum(),
                liquiditaet: liquide(&b, e),
            });
            m = e + Duration::days(1);
        }
        let heute = ctx.heute();
        let (_, kategorien) = regeln::kategorien(
            ctx,
            b.z.bis
                .min(heute)
                .max(NaiveDate::from_ymd_opt(2026, 1, 1).expect("date")),
        )
        .await
        .unwrap_or_else(|_| {
            (
                regeln::Version {
                    kennung: String::new(),
                    gueltig_ab: heute,
                    quelle_url: String::new(),
                    abgerufen_am: heute,
                    verifikation: Value::Null,
                    inhalt: vec![],
                },
                vec![],
            )
        });
        let werte = b.erfolg_werte(b.z);
        let groesste = |ertrag: bool| -> Vec<Groesste> {
            let mut l: Vec<(&String, &Betrag)> = werte
                .iter()
                .filter(|(nr, w)| (b.konto(nr).is_some_and(|k| k.art == "ertrag") == ertrag) && !w.is_zero())
                .collect();
            l.sort_by(|a, c| c.1.abs().cmp(&a.1.abs()).then(a.0.cmp(c.0)));
            l.into_iter()
                .take(5)
                .map(|(nr, w)| Groesste {
                    konto: nr.clone(),
                    bezeichnung: b.bezeichnung(nr),
                    kategorie: kategorien
                        .iter()
                        .find(|k| b.plan.konto_der_regel(&k.konto).as_ref() == Ok(nr))
                        .map(|k| k.satz.clone()),
                    wert: *w,
                })
                .collect()
        };
        let (groesste_ertraege, groesste_aufwendungen) = (groesste(true), groesste(false));
        let mut umsatzsteuer = vec![];
        if let Ok(ml) = <decuma_meldung::befehle::Liste as Command>::handle(Listenabfrage::default(), ctx).await {
            for m in ml.liste.zeilen.iter().filter(|m| m.bis >= b.z.von && m.von <= b.z.bis) {
                umsatzsteuer.push(UmsatzsteuerZeitraum {
                    meldung: m.meldung.clone(),
                    von: m.von,
                    bis: m.bis,
                    zahllast: m.betrag,
                    zustand: m.zustand.clone(),
                    stand_heute: m.von <= heute && heute <= m.bis,
                });
            }
        }
        umsatzsteuer.sort_by_key(|u| u.von);
        let offene_posten = OffenePostenKurz {
            summe_forderungen: ov.summe_forderungen,
            summe_verbindlichkeiten: ov.summe_verbindlichkeiten,
            altersklassen: serde_json::to_value(&ov.altersklassen).map_err(internal)?,
        };
        let rows: Vec<Vec<String>> = monate
            .iter()
            .map(|m| {
                vec![
                    m.monat.clone(),
                    zwei(m.ertrag),
                    zwei(m.aufwand),
                    zwei(m.ergebnis),
                    zwei(m.liquiditaet),
                ]
            })
            .collect();
        let csv = csv_text(&["monat", "ertrag", "aufwand", "ergebnis", "liquiditaet"], &rows);
        b.kostenstelle = None;
        let kopf = kopf(ctx, &b, q.format, Some(csv)).await?;
        Ok(UebersichtAusgabe {
            kopf,
            kennzahlen,
            monate,
            groesste_ertraege,
            groesste_aufwendungen,
            offene_posten,
            umsatzsteuer,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_range_with_a_side_takes_only_that_balance() {
        let schema: Vec<BwaRegel> = serde_json::from_value(serde_json::json!([
            {"schluessel": "17", "bezeichnung": "Zins", "art": "konten", "bereiche": {"skr04": ["7144-7189:soll"]}},
            {"schluessel": "19", "bezeichnung": "Ertrag", "art": "konten", "bereiche": {"skr04": ["7144-7189:haben"]}}
        ]))
        .unwrap();
        let z = |c: i64| bwa_zeile(&schema, "skr04", "7150", Betrag::from(c)).map(|r| r.schluessel.as_str());
        assert_eq!((z(-5), z(5)), (Some("17"), Some("19")));
    }
    /// Liquidität counts the tax a Meldung makes due only while it is unpaid (issue #134 records
    /// the payments behind the same seam).
    #[test]
    fn liquiditaet_counts_only_unpaid_tax() {
        let tag = NaiveDate::from_ymd_opt(2026, 7, 10).unwrap();
        let z = |meldung: &str, bezahlt| decuma_meldung::befehle::Steuerzahlung {
            meldung: meldung.into(),
            bezeichnung: meldung.into(),
            faellig_am: tag,
            betrag: Betrag::from(100),
            bezahlt,
        };
        let p = steuerposten(&[z("2026-05", true), z("2026-06", false)]);
        assert_eq!(p.len(), 1);
        assert_eq!((p[0].meldung.as_deref(), p[0].datum), (Some("2026-06"), tag));
    }
}
