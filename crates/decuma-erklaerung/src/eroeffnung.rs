//! The Eröffnungsbilanz of a founded company (§ 242 Abs. 1 HGB) as a statement and as an E-Bilanz
//! (§ 5b Abs. 1 Satz 4 EStG; kb jahresabschluss/e-bilanz-xbrl-instanz.md, "Eröffnungsbilanz"). Both
//! read only the Buchung posted by `eroeffnungsbilanz.buchen`: the statement is the Bilanz of that
//! Buchung on its day, the file is written by the one E-Bilanz writer with the Bilanzart
//! Eröffnungsbilanz. Transmission stays with the person (a program with the official interface).

use chrono::{Datelike, Duration, NaiveDate};
use decuma_auswertung::{Berichtsabfrage, BilanzAusgabe, Form};
use decuma_buchhaltung::regeln;
use decuma_commands::liste::Format;
use decuma_commands::{Code, Command, Ctx, Error, Kind};
use decuma_core::Uuid;
use serde::{Deserialize, Serialize};

use crate::ebilanz::{self as eb, Saldo};
use crate::ebilanz_befehle::{Datei, lauf_fehler, mandant_daten};
use crate::ebilanz_teile::{Anlagenspiegel, Bvv};
use crate::ebilanz_xbrl::{self as xbrl, Bilanzart, Instanz};

fn conflict(en: impl Into<String>, de: impl Into<String>, next: &str, next_de: &str) -> Error {
    Error::new(Code::Conflict, en).de(de).next(next).next_de(next_de)
}

/// A refusal that sends the person to another program for the file.
fn anderes_programm(en: &str, de: &str) -> Error {
    conflict(
        en,
        de,
        "Transmit the E-Bilanz of the Eröffnungsbilanz with another program or through a tax adviser; the Eröffnungsbilanz and its Buchungen stay.",
        "E-Bilanz der Eröffnungsbilanz mit einem anderen Programm oder durch die Steuerberatung übermitteln; die Eröffnungsbilanz und ihre Buchungen bleiben",
    )
}

/// The opening Buchung of the Betrieb that is not reversed: its id and day.
async fn buchung(ctx: &mut Ctx, betrieb_id: Option<Uuid>) -> Result<(Uuid, Uuid, NaiveDate), Error> {
    let betrieb = decuma_buchhaltung::betrieb(ctx, betrieb_id).await?;
    let b: Option<(Uuid, NaiveDate)> = sqlx::query_as(
        "select b.id, b.datum from buchung b where b.betrieb_id = $1 and b.erfassung ? 'eroeffnungsbilanz'
           and b.storno_von is null and not exists (select 1 from buchung s where s.storno_von = b.id)",
    )
    .bind(betrieb)
    .fetch_optional(ctx.db())
    .await?;
    let (id, tag) = b.ok_or_else(|| {
        Error::new(Code::NotFound, "no Eröffnungsbilanz is booked for this Betrieb")
            .de("Für diesen Betrieb ist keine Eröffnungsbilanz gebucht.")
            .next("Book it first with eroeffnungsbilanz.buchen.")
            .next_de("Zuerst die Eröffnungsbilanz buchen")
    })?;
    Ok((betrieb, id, tag))
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct OpeningBalanceSheetPayload {
    /// The layout: klein (§ 266 Abs. 1 Satz 3 HGB) or kleinst (Satz 4); default klein.
    #[serde(default = "klein")]
    pub form: Form,
    /// csv, xlsx or pdf adds the file of the statement as `datei`.
    #[serde(default)]
    pub format: Format,
    /// The Betrieb; default the only one.
    #[serde(default)]
    pub betrieb_id: Option<Uuid>,
}

fn klein() -> Form {
    Form::Klein
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct OpeningBalanceSheet {
    /// The opening Buchung the statement shows.
    pub buchung_id: Uuid,
    #[serde(flatten)]
    pub bilanz: BilanzAusgabe,
}

async fn bilanz(ctx: &mut Ctx, p: &OpeningBalanceSheetPayload) -> Result<OpeningBalanceSheet, Error> {
    decuma_auswertung::bilanz_fuer_rechtsform(ctx).await?;
    let (betrieb, id, tag) = buchung(ctx, p.betrieb_id).await?;
    let q = Berichtsabfrage {
        betrieb_id: Some(betrieb),
        von: Some(tag),
        bis: Some(tag),
        ohne_vergleich: true,
        form: p.form,
        format: p.format,
        ..Default::default()
    };
    let b = decuma_auswertung::basis_mit(ctx, &q, true, Some(id)).await?;
    decuma_auswertung::mit_bilanz(ctx, tag).await?;
    let mut bilanz = decuma_auswertung::bilanz_ausgabe(ctx, &b, &q).await?;
    // The statement is the opening Buchung itself, not the state of the books on that day.
    bilanz
        .kopf
        .hinweise
        .retain(|h| h.code != "vor_abschlussbuchungen" && h.code != "offene_vorgaenge");
    Ok(OpeningBalanceSheet { buchung_id: id, bilanz })
}

/// The Eröffnungsbilanz as a statement.
pub struct OpeningBalanceSheetGet;

impl Command for OpeningBalanceSheetGet {
    const NAME: &'static str = "opening_balance_sheet.get";
    const DESCRIPTION: &'static str = "The Eröffnungsbilanz of the Betrieb (§ 242 Abs. 1 HGB) as a statement: the Bilanz of the opening Buchung on its day in the layout of the kleine (klein) or Kleinstkapitalgesellschaft (kleinst), with format pdf as a file to download.";
    const KIND: Kind = Kind::Query;
    type Payload = OpeningBalanceSheetPayload;
    type Output = OpeningBalanceSheet;
    async fn handle(p: OpeningBalanceSheetPayload, ctx: &mut Ctx) -> Result<OpeningBalanceSheet, Error> {
        bilanz(ctx, &p).await
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct OpeningEbilanzPayload {
    /// The Betrieb; default the only one.
    #[serde(default)]
    pub betrieb_id: Option<Uuid>,
}

/// The E-Bilanz of the Eröffnungsbilanz.
pub struct OpeningBalanceSheetExportEbilanz;

impl Command for OpeningBalanceSheetExportEbilanz {
    const NAME: &'static str = "opening_balance_sheet.export_ebilanz";
    const DESCRIPTION: &'static str = "The data file of the E-Bilanz of the Eröffnungsbilanz (XBRL, taxonomy 6.9, Bilanzart Eröffnungsbilanz: Bilanz and Kontennachweis, no GuV) for a program with the official interface. Refused for an opening Buchung with Erfolgskonten or fixed assets, without a Steuernummer (transmit after receiving it), a taxonomy version that does not fit the first Wirtschaftsjahr, before the day after the Eröffnungsbilanz, or with incomplete master data.";
    const KIND: Kind = Kind::Query;
    type Payload = OpeningEbilanzPayload;
    type Output = Datei;
    async fn handle(p: OpeningEbilanzPayload, ctx: &mut Ctx) -> Result<Datei, Error> {
        let statement = bilanz(
            ctx,
            &OpeningBalanceSheetPayload {
                form: Form::Gross,
                format: Format::default(),
                betrieb_id: p.betrieb_id,
            },
        )
        .await?;
        let tag = statement.bilanz.stichtag;
        // The first Wirtschaftsjahr ends the day before the next one begins.
        let beginn = statement.bilanz.ergebnis.guv.von;
        let ende = beginn.with_year(beginn.year() + 1).expect("date") - Duration::days(1);
        // The rule data of the day, else (a founding after their last year) those of the year
        // before: an Eröffnungsbilanz may use the version before the one of its first
        // Wirtschaftsjahr (Leitfaden B.18); the version check below decides.
        let r = match regeln::version(ctx, "abschluss", "ebilanz", tag).await {
            Ok(r) => r,
            Err(_) => regeln::version(ctx, "abschluss", "ebilanz", beginn - Duration::days(1))
                .await
                .map_err(|_| decuma_abschluss::regeln::ohne_regeln(tag.year(), "ebilanz"))?,
        };
        let plan = decuma_buchhaltung::journal::plan(ctx, statement.bilanz.kopf.betrieb_id, tag, false).await?;
        let rd = eb::regeldaten(&r.inhalt, &plan.version.kennung)
            .ok_or_else(|| Error::new(Code::Internal, "rule data abschluss ebilanz"))?;
        if !eb::versionen_eroeffnung(&rd.versionen, tag, ende)
            .iter()
            .any(|v| v == xbrl::VERSION)
        {
            return Err(anderes_programm(
                "the taxonomy version of this file does not fit the first Wirtschaftsjahr",
                "Die Taxonomieversion dieser Datei passt nicht zum ersten Wirtschaftsjahr.",
            ));
        }
        // The Sachkonten of the opening Buchung, each on the side the statement placed it.
        let mut salden = vec![];
        for (n, aktiv) in [(&statement.bilanz.aktiva, true), (&statement.bilanz.passiva, false)] {
            let mut stapel: Vec<&decuma_auswertung::Knoten> = n.iter().collect();
            while let Some(k) = stapel.pop() {
                stapel.extend(&k.kinder);
                for w in k.konten.iter().filter(|w| !w.wert.is_zero()) {
                    let Some(konto) = &w.konto else { continue };
                    salden.push(Saldo {
                        konto: konto.clone(),
                        bezeichnung: w.bezeichnung.clone(),
                        saldo: if aktiv { w.wert } else { -w.wert },
                        steuerschluessel: None,
                        aktiv: Some(aktiv),
                    });
                }
            }
        }
        let lauf = eb::lauf(&salden, &rd.zuordnung, &rd.positionen, rd.vorzeichen).map_err(lauf_fehler)?;
        let w = |k: &str| lauf.werte.get(k).copied().unwrap_or_default();
        if lauf.bilanzgewinn || lauf.werte.keys().any(|k| k.starts_with("is.")) {
            return Err(conflict(
                "the opening Buchung has Erfolgskonten; an Eröffnungsbilanz shows only assets and debts",
                "Die Eröffnungsbuchung enthält Erfolgskonten; eine Eröffnungsbilanz zeigt nur Vermögen und Schulden.",
                "Reverse the opening Buchung and book it again with balance-sheet Konten only.",
                "Eröffnungsbuchung stornieren und nur mit Bestandskonten neu buchen",
            ));
        }
        if !w("bs.ass.fixAss").is_zero() {
            return Err(anderes_programm(
                "the data file of the E-Bilanz is not made for an Eröffnungsbilanz with fixed assets",
                "Die Datei der E-Bilanz erstellt Decuma nicht für eine Eröffnungsbilanz mit Anlagevermögen.",
            ));
        }
        // The file shows the statement: the same total.
        if w("bs.ass") != statement.bilanz.summe_aktiva || w("bs.ass") != w("bs.eqLiab") {
            return Err(conflict(
                "the E-Bilanz differs from the Eröffnungsbilanz",
                "Die E-Bilanz weicht von der Eröffnungsbilanz ab.",
                "Check the mapping of the Konten.",
                "Zuordnung der Konten prüfen",
            ));
        }
        let m = mandant_daten(ctx, tag, true).await?;
        let i = Instanz {
            art: Bilanzart::Eroeffnungsbilanz,
            stammdaten: m.stammdaten(),
            beginn: tag,
            ende,
            stichtag: tag,
            am: ctx.heute(),
            lauf: &lauf,
            positionen: &rd.positionen,
            bvv: &Bvv::default(),
            anlagen: &Anlagenspiegel::default(),
        };
        let xml = xbrl::instanz(&i).map_err(|h| {
            conflict(
                "the data file of the Eröffnungsbilanz cannot be made yet: master data or dates are incomplete",
                h.join(" "),
                "Complete the master data of the Mandant (Steuernummer, address) and ask again from the day after the Eröffnungsbilanz.",
                "Stammdaten vervollständigen (Steuernummer, Anschrift) und ab dem Tag nach der Eröffnungsbilanz erneut anfordern",
            )
        })?;
        let befunde = xbrl::vorabpruefung(&xml);
        if !befunde.is_empty() {
            return Err(Error::new(
                Code::Internal,
                format!("E-Bilanz pre-check: {}", befunde.join("; ")),
            ));
        }
        Ok(Datei {
            dateiname: format!("ebilanz-eroeffnungsbilanz-{tag}.xml"),
            medientyp: "application/xml".into(),
            inhalt: xml,
        })
    }
}
