//! The monthly Buchung of the private use of a car under the 1 percent rule (#230; case est-kfz-017;
//! Abschnitt 15.23 Abs. 5 Satz 4 Nr. 1 Buchst. a UStAE; kb umsatzsteuer/gemischte-nutzung-und-
//! unentgeltliche-wertabgabe.md, "Fahrzeug des Einzelunternehmers mit 1-Prozent-Regel: Monatsbuchung"):
//! the car's Angaben of the Einnahmenüberschussrechnung give the amounts (euer_abzug, report
//! `car_booking`); one Buchung per month on its last day, Privatkonto against the Konto of the vehicle
//! use with 19 percent and the Konto without Umsatzsteuer, with the calculation as Eigenbeleg. A month
//! already booked with the same amounts is left alone; a changed basis is a Storno and a new Buchung.

use chrono::{Months, NaiveDate};
use decuma_buchhaltung::journal::{self, EigenbelegEingabe, Neu, Seite, Zeile};
use decuma_buchhaltung::regeln::Tage;
use decuma_commands::{Code, Command, Ctx, Error, Freigabeklasse, Sprache};
use decuma_core::{Betrag, Uuid};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// The key of the capture data that marks such a Buchung (the EÜR counts it on its day).
pub const MARKER: &str = "car_private_use";

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PostPrivateUse {
    pub year: i32,
    /// Book every month of the year that ended up to this day (default today).
    #[serde(default)]
    pub until: Option<NaiveDate>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct PrivateUsePosted {
    /// Months booked now (YYYY-MM) with their Buchung.
    pub posted: Vec<(String, Uuid)>,
    /// Months whose earlier Buchung was cancelled because the amounts changed.
    pub cancelled: Vec<(String, Uuid)>,
    /// Months already booked with the same amounts.
    pub unchanged: Vec<String>,
}

fn betrag(v: &Value) -> Result<Betrag, Error> {
    v.as_str()
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| Error::new(Code::Internal, "car_booking amount"))
}

fn monatsende(m: NaiveDate) -> NaiveDate {
    m.checked_add_months(Months::new(1))
        .and_then(|d| d.pred_opt())
        .unwrap_or(m)
}

pub struct CarPostPrivateUse;

impl Command for CarPostPrivateUse {
    const NAME: &'static str = "car.post_private_use";
    const DESCRIPTION: &'static str = "Books the private use of the car under the 1 percent rule for every month of the year that ended up to until (default today): one Buchung per month on its last day, Privatkonto against the Konto of the vehicle use at 19 percent with its Umsatzsteuer (80 percent of the value) and the Konto without Umsatzsteuer (20 percent), with the calculation as Eigenbeleg. Reads the car Angaben of the Einnahmenüberschussrechnung (filing.set_input car.*, also car.acquired_with_vorsteuer). Idempotent per month: a month booked with the same amounts stays, a changed basis cancels its Buchung (Storno) and books anew. Refused with the open question where the simplification does not hold (fraction of the list price, Kostendeckelung, acquired without Vorsteuer, Fahrtenbuch, business use up to 50 percent).";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = PostPrivateUse;
    type Output = PrivateUsePosted;
    async fn handle(p: PostPrivateUse, ctx: &mut Ctx) -> Result<PrivateUsePosted, Error> {
        let art: String = sqlx::query_scalar("select mandantenart from mandant where mandant_id = $1")
            .bind(ctx.target.id())
            .fetch_one(ctx.db())
            .await?;
        if art != "natuerliche_person" {
            return Err(Error::new(
                Code::NotAllowed,
                "the private use is booked this way only for an Einzelunternehmen",
            )
            .de("Die private Nutzung wird so nur für ein Einzelunternehmen gebucht.")
            .next("Book the private use of a partner or a Gesellschafter-Geschäftsführer by hand after deciding its treatment.")
            .next_de("Die private Nutzung eines Gesellschafters selbst buchen, nachdem ihre Behandlung entschieden ist"));
        }
        let x = crate::euer_befehle::rechnen(ctx, p.year, None).await?;
        let offen: Vec<&crate::jahr_meldung::Frage> = x
            .rueckfragen
            .iter()
            .filter(|f| f.schluessel.starts_with("car."))
            .collect();
        let bericht = x.abzug.get("car_booking").cloned();
        let frage = |k: &str, q: &str| {
            Error::new(
                Code::Validation,
                format!("the car's private use cannot be booked yet: {q}"),
            )
            .de(format!(
                "Die private Nutzung des Fahrzeugs kann noch nicht gebucht werden: {q}"
            ))
            .next(format!(
                "Answer {k} with filing.set_input (einnahmenueberschussrechnung)."
            ))
            .next_de("Die Frage zum Fahrzeug in der Einnahmenüberschussrechnung beantworten")
        };
        if let Some(f) = offen.first() {
            return Err(frage(&f.schluessel, &f.frage));
        }
        let Some(b) = bericht else {
            return Err(Error::new(Code::NotFound, "no car with the 1 percent rule in the year")
                .de("Für das Jahr ist kein Fahrzeug mit der 1-Prozent-Regel angegeben.")
                .next("State the car with filing.set_input (car.method one_percent and the other car.* Angaben).")
                .next_de("Das Fahrzeug in der Einnahmenüberschussrechnung angeben"));
        };
        if let Some(q) = b["question"].as_str() {
            return Err(frage(b["key"].as_str().unwrap_or("car.method"), q));
        }
        let (mit, ohne) = (
            betrag(&b["booking"]["with_vat"])?,
            betrag(&b["booking"]["without_vat"])?,
        );
        let bis = p.until.unwrap_or_else(|| ctx.heute());
        let betrieb = decuma_buchhaltung::betrieb(ctx, None).await?;
        let mut out = PrivateUsePosted {
            posted: vec![],
            cancelled: vec![],
            unchanged: vec![],
        };
        for m in b["months"].as_array().into_iter().flatten().filter_map(Value::as_str) {
            let erster: NaiveDate = format!("{m}-01")
                .parse()
                .map_err(|_| Error::new(Code::Internal, "month"))?;
            let tag = monatsende(erster);
            if tag > bis {
                continue;
            }
            let soll = json!({ "month": m, "with_vat": mit.to_string(), "without_vat": ohne.to_string() });
            let frueher: Vec<(Uuid, Value)> = sqlx::query_as(
                "select b.id, b.erfassung->$3 from buchung b where b.betrieb_id = $1 and b.erfassung->$3->>'month' = $2
                    and b.storno_von is null and not exists(select 1 from buchung s where s.storno_von = b.id)",
            )
            .bind(betrieb)
            .bind(m)
            .bind(MARKER)
            .fetch_all(ctx.db())
            .await?;
            if frueher.iter().any(|(_, e)| *e == soll) {
                out.unchanged.push(m.into());
                continue;
            }
            for (id, _) in frueher {
                // On the day of the month it reverses, so the year of the EÜR and the Voranmeldung see it.
                journal::stornieren_zum(ctx, id, tag).await?;
                out.cancelled.push((m.into(), id));
            }
            let plan = journal::plan(ctx, betrieb, tag, false).await?;
            let a = journal::ableiten(
                &plan,
                &journal::Basis {
                    konto: plan.konto_der_regel("4645")?,
                    seite: Seite::Haben,
                    betrag: mit,
                    ist_brutto: false,
                    steuer: None,
                    schluessel: "UST_19_WERTABGABE".into(),
                    vorsteuer_abziehbar: false,
                    kostenstelle_id: None,
                },
                &Tage {
                    leistung: Some(tag),
                    rechnung: None,
                    erhalten: None,
                    eingang: None,
                },
            )?;
            let brutto = a.netto + a.steuer + ohne;
            let zeile = |konto: String, seite: Seite, betrag: Betrag| Zeile {
                konto,
                seite,
                betrag,
                steuerschluessel: None,
                steuerschluessel_ab: None,
                rolle: None,
                meldedatum: None,
                bei_zahlung: false,
                leistung_meldedatum: None,
                kostenstelle_id: None,
            };
            let mut zeilen = vec![zeile(plan.konto_der_regel("2131")?, Seite::Soll, brutto)];
            zeilen.extend(a.zeilen);
            zeilen.push(zeile(plan.konto_der_regel("4639")?, Seite::Haben, ohne));
            let monat = Sprache::De.monat(erster);
            let beleg = journal::eigenbeleg_anlegen(
                ctx,
                &EigenbelegEingabe {
                    begruendung: format!("Private Nutzung des Fahrzeugs nach der 1-Prozent-Regel, {monat}"),
                    empfaenger: "-".into(),
                    zweck: format!(
                        "1 % des Listenpreises = {}; davon 80 % mit 19 % Umsatzsteuer {} zuzüglich {} Umsatzsteuer, 20 % ohne Umsatzsteuer {} (§ 6 Abs. 1 Nr. 4 Satz 2 EStG; Abschnitt 15.23 Abs. 5 Satz 4 Nr. 1 Buchst. a UStAE)",
                        Sprache::De.eur(mit + ohne),
                        Sprache::De.eur(a.netto),
                        Sprache::De.eur(a.steuer),
                        Sprache::De.eur(ohne)
                    ),
                },
                tag,
                brutto,
                None,
            )
            .await?;
            let (id, _) = journal::buchen(
                ctx,
                &plan,
                Neu {
                    betrieb,
                    datum: tag,
                    text: format!("Private Kfz-Nutzung {monat}"),
                    zeilen,
                    belege: vec![beleg],
                    vorgang: None,
                    storno_von: None,
                    korrektur_von: None,
                    erfassung: Some(json!({ "car_private_use": soll })),
                },
            )
            .await?;
            out.posted.push((m.into(), id));
        }
        Ok(out)
    }
}
