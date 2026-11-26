//! The check of an incoming invoice before Vorsteuer is taken from it (Books 4, #124, ADR 0031;
//! kb umsatzsteuer/rechnungsanforderungen-vorsteuer.md, sections "Rechtsgrundlagen" and
//! "Kleinbetragsrechnung und Fahrausweis"): § 14 Abs. 4 Satz 1 UStG above 250 euro, § 33 Satz 1
//! UStDV up to it. A missing datum is a warning naming it; whether Vorsteuer is taken is the
//! person's decision (the product books none on its own: a Vorschlag waits for "Passt, buchen").

use decuma_commands::{Code, Command, Ctx, Error, Freigabeklasse, Kind};
use decuma_core::{Betrag, Uuid};
use serde::{Deserialize, Serialize};

use crate::eingang::{Belegart, Felder};

/// The limit of a small-amount invoice: gross total at most 250 euro (§ 33 Satz 1 UStDV, "nicht
/// übersteigt": 250.00 is one, 250.01 is not).
pub const KLEINBETRAG: Betrag = Betrag::from_parts(25000, 0, 0, false, 2);

/// One requirement and whether the Belegdaten state it.
#[derive(Clone, Debug, PartialEq, Serialize, schemars::JsonSchema)]
#[schemars(rename = "RechnungspruefungPruefung")]
pub struct Pruefung {
    pub code: &'static str,
    pub ok: bool,
    pub norm: &'static str,
    /// The datum in words, for the warning.
    pub angabe: &'static str,
}

/// The result for one invoice.
#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
#[schemars(rename = "RechnungspruefungErgebnis")]
pub struct Ergebnis {
    pub kleinbetrag: bool,
    pub pruefungen: Vec<Pruefung>,
}

impl Ergebnis {
    pub fn fehlend(&self) -> Vec<&Pruefung> {
        self.pruefungen.iter().filter(|p| !p.ok).collect()
    }
}

fn da(f: &Option<crate::eingang::Feld<String>>) -> bool {
    f.as_ref().is_some_and(|x| !x.wert.trim().is_empty())
}

/// The requirements of the Belegdaten `f` of an invoice of `brutto` euro in total.
pub fn pruefen(f: &Felder, brutto: Betrag) -> Ergebnis {
    let klein = brutto <= KLEINBETRAG;
    let mut p = vec![];
    let mut pr = |code, ok, norm, angabe| p.push(Pruefung { code, ok, norm, angabe });
    if klein {
        pr(
            "name_anschrift_leistender",
            da(&f.aussteller) && da(&f.aussteller_anschrift),
            "§ 33 Satz 1 Nr. 1 UStDV",
            "Name und Anschrift des leistenden Unternehmers",
        );
        pr(
            "ausstellungsdatum",
            f.belegdatum.is_some(),
            "§ 33 Satz 1 Nr. 2 UStDV",
            "Ausstellungsdatum",
        );
        pr(
            "menge_art",
            da(&f.leistung),
            "§ 33 Satz 1 Nr. 3 UStDV",
            "Menge und Art der Leistung",
        );
        pr(
            "entgelt_und_steuer",
            !f.zeilen.is_empty()
                && f.zeilen
                    .iter()
                    .all(|z| z.steuersatz.is_some() && (z.brutto.is_some() || z.netto.is_some())),
            "§ 33 Satz 1 Nr. 4 UStDV",
            "Entgelt und Steuerbetrag in einer Summe und der Steuersatz",
        );
    } else {
        pr(
            "name_anschrift_leistender",
            da(&f.aussteller) && da(&f.aussteller_anschrift),
            "§ 14 Abs. 4 Satz 1 Nr. 1 UStG",
            "Name und Anschrift des leistenden Unternehmers",
        );
        pr(
            "name_anschrift_empfaenger",
            da(&f.empfaenger) && da(&f.empfaenger_anschrift),
            "§ 14 Abs. 4 Satz 1 Nr. 1 UStG",
            "Name und Anschrift des Leistungsempfängers",
        );
        pr(
            "steuernummer_leistender",
            da(&f.aussteller_steuernummer),
            "§ 14 Abs. 4 Satz 1 Nr. 2 UStG",
            "Steuernummer oder USt-IdNr. des leistenden Unternehmers",
        );
        pr(
            "ausstellungsdatum",
            f.belegdatum.is_some(),
            "§ 14 Abs. 4 Satz 1 Nr. 3 UStG",
            "Ausstellungsdatum",
        );
        pr(
            "rechnungsnummer",
            da(&f.rechnungsnummer),
            "§ 14 Abs. 4 Satz 1 Nr. 4 UStG",
            "Rechnungsnummer",
        );
        pr(
            "menge_art",
            da(&f.leistung),
            "§ 14 Abs. 4 Satz 1 Nr. 5 UStG",
            "Menge und Art der Leistung",
        );
        pr(
            "leistungszeitpunkt",
            f.leistungsdatum.is_some(),
            "§ 14 Abs. 4 Satz 1 Nr. 6 UStG",
            "Zeitpunkt der Leistung",
        );
        pr(
            "entgelt",
            !f.zeilen.is_empty() && f.zeilen.iter().all(|z| z.netto.is_some()),
            "§ 14 Abs. 4 Satz 1 Nr. 7 UStG",
            "nach Steuersätzen aufgeschlüsseltes Entgelt",
        );
        pr(
            "steuersatz_und_betrag",
            !f.zeilen.is_empty() && f.zeilen.iter().all(|z| z.steuersatz.is_some() && z.steuer.is_some()),
            "§ 14 Abs. 4 Satz 1 Nr. 8 UStG",
            "Steuersatz und Steuerbetrag",
        );
    }
    Ergebnis {
        kleinbetrag: klein,
        pruefungen: p,
    }
}

/// The warning text of the missing data.
pub fn warnung(e: &Ergebnis) -> Option<(String, String)> {
    let f = e.fehlend();
    if f.is_empty() {
        return None;
    }
    let de: Vec<String> = f.iter().map(|p| format!("{} ({})", p.angabe, p.norm)).collect();
    Some((
        format!(
            "The invoice lacks: {}. Vorsteuer is taken only as you decide: request a corrected invoice, or book without Vorsteuer.",
            de.join("; ")
        ),
        format!(
            "Auf der Rechnung fehlt: {}. Ob du Vorsteuer abziehst, entscheidest du: korrigierte Rechnung anfordern oder ohne Vorsteuer buchen.",
            de.join("; ")
        ),
    ))
}

/// The Rückfrage when an incoming invoice names someone other than the Mandant as recipient
/// (verdict 7a; kb umsatzsteuer/rechnungsanforderungen-vorsteuer.md, "Falscher oder ungenauer
/// Rechnungsempfänger"). Whether the Mandant is still clearly identifiable is the person's
/// judgement; the product asks and never decides.
pub const EMPFAENGER_RUECKFRAGE: &str = "empfaenger_weicht_ab";

/// The answers to `empfaenger_weicht_ab`, as their codes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum EmpfaengerAntwort {
    /// We are meant; only the spelling or the address differs (Abschnitt 15.2a Abs. 3 UStAE).
    WirSindGemeint,
    /// The performance was for us, the invoice is made out to someone else.
    FuerUnsAndererEmpfaenger,
    /// The performance was not for us.
    NichtFuerUns,
}

impl EmpfaengerAntwort {
    pub const CODES: [&'static str; 3] = ["wir_sind_gemeint", "fuer_uns_anderer_empfaenger", "nicht_fuer_uns"];
    pub fn aus(code: &str) -> Option<Self> {
        serde_json::from_value(serde_json::Value::String(code.into())).ok()
    }
}

/// What an answer does to the capture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EmpfaengerWirkung {
    /// Booked with Vorsteuer (Kennzahl 66); the warning stays.
    MitVorsteuer,
    /// The gross amount is the expense, nothing in Kennzahl 66; the task is to request a corrected
    /// invoice from the issuer.
    OhneVorsteuer,
    /// No Beleg of the business: not booked.
    KeinBetriebsaufwand,
}

pub fn empfaenger_wirkung(a: EmpfaengerAntwort) -> EmpfaengerWirkung {
    match a {
        EmpfaengerAntwort::WirSindGemeint => EmpfaengerWirkung::MitVorsteuer,
        EmpfaengerAntwort::FuerUnsAndererEmpfaenger => EmpfaengerWirkung::OhneVorsteuer,
        EmpfaengerAntwort::NichtFuerUns => EmpfaengerWirkung::KeinBetriebsaufwand,
    }
}

/// The recipient of an incoming invoice against the Mandant.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EmpfaengerBefund {
    Passt,
    /// The Mandant's name with another address: Vorsteuer with a warning.
    AnschriftWeichtAb,
    /// A shortened name (for example without the Rechtsform) at the Mandant's address: Vorsteuer
    /// with a warning.
    NameUngenau,
    /// Another person: the Rückfrage `empfaenger_weicht_ab`.
    AndererEmpfaenger,
}

/// Compares name and address, letters and digits only and without case (an inaccurate name or
/// address that still identifies the Mandant is never refused, Abschnitt 15.2a Abs. 3 UStAE). An
/// address is compared only when both are known.
pub fn empfaenger_befund(
    name: &str,
    anschrift: Option<&str>,
    namen: &[&str],
    mandant_anschrift: Option<&str>,
) -> EmpfaengerBefund {
    let n = |s: &str| {
        s.chars()
            .filter(|c| c.is_alphanumeric())
            .flat_map(char::to_lowercase)
            .collect::<String>()
    };
    let name = n(name);
    let namen: Vec<String> = namen.iter().map(|x| n(x)).filter(|x| !x.is_empty()).collect();
    let adresse = match (
        anschrift.map(n).filter(|x| !x.is_empty()),
        mandant_anschrift.map(n).filter(|x| !x.is_empty()),
    ) {
        (Some(a), Some(b)) => Some(a == b),
        _ => None,
    };
    if namen.contains(&name) {
        return if adresse == Some(false) {
            EmpfaengerBefund::AnschriftWeichtAb
        } else {
            EmpfaengerBefund::Passt
        };
    }
    let teil = !name.is_empty() && namen.iter().any(|x| x.contains(&name) || name.contains(x.as_str()));
    if teil && adresse == Some(true) {
        EmpfaengerBefund::NameUngenau
    } else {
        EmpfaengerBefund::AndererEmpfaenger
    }
}

/// After a corrected invoice from the same issuer referring to the original: the period of the
/// Vorsteuer is open at the source (re-eingang-019). Both months are offered, the month of the
/// original invoice (with a corrected Voranmeldung) and the month the correction arrived; the
/// person chooses, the product never does.
pub fn zeitraeume_nach_berichtigung(rechnung: chrono::NaiveDate, zugang: chrono::NaiveDate) -> [chrono::NaiveDate; 2] {
    use chrono::Datelike;
    [rechnung.with_day(1).unwrap(), zugang.with_day(1).unwrap()]
}

/// Whether a corrected invoice works back (kb buchfuehrung/belegfunktion-und-aufbewahrung.md,
/// "Warten auf eine berichtigte Eingangsrechnung", Regel 3; Abschnitt 15.2a Abs. 7 Satz 8 bis 10
/// UStAE): the original showed the issuer, the recipient, the description of the service, the
/// Entgelt and the separately shown tax. Then the Vorsteuer counts in the period of the Leistung and
/// the possession of the original (Satz 15); otherwise from the day the correction arrived (Satz 17).
pub fn berichtigung_wirkt_zurueck(f: &Felder) -> bool {
    da(&f.aussteller)
        && da(&f.empfaenger)
        && da(&f.leistung)
        && !f.zeilen.is_empty()
        && f.zeilen
            .iter()
            .all(|z| (z.netto.is_some() || z.brutto.is_some()) && z.steuer.is_some())
}

/// Marks a Beleg booked without Vorsteuer as waiting for the corrected invoice (Regel 2).
pub(crate) async fn warten(ctx: &mut Ctx, beleg: Uuid, buchung: Uuid, f: &Felder, brutto: Betrag) -> Result<(), Error> {
    let fehlend: Vec<&str> = pruefen(f, brutto).fehlend().iter().map(|p| p.angabe).collect();
    let fehlend = if fehlend.is_empty() {
        "eine unzutreffende Angabe".to_string()
    } else {
        fehlend.join("; ")
    };
    sqlx::query(
        "insert into berichtigung_erwartet (mandant_id, beleg_id, buchung_id, fehlend, actor, erfasst_am)
         values ($1, $2, $3, $4, $5, $6)
         on conflict (beleg_id) do update set buchung_id = excluded.buchung_id, fehlend = excluded.fehlend",
    )
    .bind(ctx.target.id())
    .bind(beleg)
    .bind(buchung)
    .bind(&fehlend)
    .bind(crate::actor_json(ctx)?)
    .bind(ctx.now)
    .execute(ctx.db())
    .await?;
    ctx.warn(
        "wartet_auf_berichtigte_rechnung",
        &format!("Booked without Vorsteuer; the Beleg waits for the corrected invoice (missing: {fehlend}). When it arrives, record it with eingangsrechnung.berichtigung_erhalten."),
        &format!("Ohne Vorsteuer gebucht; der Beleg wartet auf die berichtigte Rechnung (es fehlt: {fehlend}). Wenn sie da ist, trag ihren Eingang ein."),
    );
    Ok(())
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "BerichtigungErhaltenPayload")]
pub struct BerichtigungPayload {
    /// The Beleg of the original invoice, waiting for its correction.
    pub beleg_id: Uuid,
    /// The day the corrected invoice (the document referring to the original's number) arrived.
    pub zugang: chrono::NaiveDate,
    /// The corrected invoice as a Beleg, cited by the new Buchung.
    #[serde(default)]
    pub berichtigung_beleg_id: Option<Uuid>,
    /// The details the corrected invoice adds or changes (for example aussteller_steuernummer):
    /// each field given replaces the captured one, the others stay as captured.
    #[serde(default)]
    pub belegdaten: Option<crate::erfassung::BelegdatenEingabe>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct BerichtigungErhalten {
    pub storno_id: Uuid,
    pub buchung_id: Option<Uuid>,
    /// The correction works back to the original's period.
    pub rueckwirkend: bool,
    /// The day the Vorsteuer counts on.
    pub vorsteuer_tag: Option<chrono::NaiveDate>,
    pub zeitraum: Option<String>,
    /// When that period is transmitted already: the corrected Voranmeldung or the Jahreserklärung.
    pub naechster_schritt: Option<String>,
}

/// `eingangsrechnung.berichtigung_erhalten`.
pub struct BerichtigungEingegangen;

impl Command for BerichtigungEingegangen {
    const NAME: &'static str = "eingangsrechnung.berichtigung_erhalten";
    const DESCRIPTION: &'static str = "The corrected invoice of a Beleg that waits for it arrived: Storno of the Buchung without Vorsteuer and a new Buchung with the Vorsteuer. It counts in the period of the Leistung and the original invoice when the original showed issuer, recipient, description, Entgelt and the separate tax (Abschnitt 15.2a Abs. 7 Satz 10 und 15 UStAE), otherwise from the day the correction arrived (Satz 17); a period transmitted already names the berichtigte Voranmeldung or the Jahreserklärung as the next step.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = BerichtigungPayload;
    type Output = BerichtigungErhalten;
    async fn handle(p: BerichtigungPayload, ctx: &mut Ctx) -> Result<BerichtigungErhalten, Error> {
        let wartet: Option<Uuid> =
            sqlx::query_scalar("select buchung_id from berichtigung_erwartet where beleg_id = $1 and zugang is null")
                .bind(p.beleg_id)
                .fetch_optional(ctx.db())
                .await?;
        let Some(alt) = wartet else {
            return Err(
                Error::new(Code::Conflict, "this Beleg does not wait for a corrected invoice")
                    .de("Dieser Beleg wartet nicht auf eine berichtigte Rechnung.")
                    .next("Correct the Belegdaten with belegdaten.korrigieren.")
                    .next_de("Belegdaten korrigieren"),
            );
        };
        let (erfassung, felder): (Option<serde_json::Value>, serde_json::Value) = sqlx::query_as(
            "select x.erfassung, (select felder from belegdaten where beleg_id = $2 order by erfasst_am desc, id desc limit 1)
               from buchung x where x.id = $1",
        )
        .bind(alt)
        .bind(p.beleg_id)
        .fetch_one(ctx.db())
        .await?;
        let mut e: crate::erfassung::Erfassung = erfassung
            .and_then(|v| serde_json::from_value(v).ok())
            .ok_or_else(|| crate::internal("the waiting Buchung has no capture"))?;
        let f: Felder = serde_json::from_value(felder).map_err(crate::internal)?;
        let zurueck = berichtigung_wirkt_zurueck(&f);
        if let Some(d) = p.belegdaten {
            let mut alt = crate::json(&e.belegdaten)?;
            if let (Some(a), serde_json::Value::Object(neu)) = (alt.as_object_mut(), crate::json(&d)?) {
                for (k, v) in neu {
                    let leer = v.is_null() || (k == "zeilen" && v.as_array().is_some_and(Vec::is_empty));
                    if !leer {
                        a.insert(k, v);
                    }
                }
            }
            e.belegdaten = serde_json::from_value(alt).map_err(crate::internal)?;
        }
        e.auf_berichtigung_warten = false;
        e.berichtigung_zugang = (!zurueck).then_some(p.zugang);
        let s = crate::journal::stornieren(ctx, alt).await?;
        let neu = crate::erfassung::erfassen(ctx, e, Some(alt), None, None).await?;
        if let (Some(b), Some(n)) = (p.berichtigung_beleg_id, neu.buchung_id) {
            sqlx::query(
                "insert into buchung_beleg (mandant_id, buchung_id, beleg_id, hinzugefuegt_am) values ($1, $2, $3, $4)",
            )
            .bind(ctx.target.id())
            .bind(n)
            .bind(b)
            .bind(ctx.now)
            .execute(ctx.db())
            .await?;
        }
        sqlx::query(
            "update berichtigung_erwartet set zugang = $2, berichtigung_beleg_id = $3, rueckwirkend = $4, neue_buchung_id = $5
             where beleg_id = $1",
        )
        .bind(p.beleg_id)
        .bind(p.zugang)
        .bind(p.berichtigung_beleg_id)
        .bind(zurueck)
        .bind(neu.buchung_id.unwrap_or(alt))
        .execute(ctx.db())
        .await?;
        let tag: Option<chrono::NaiveDate> = sqlx::query_scalar(
            "select min(meldedatum) from buchungszeile where buchung_id = $1 and rolle = 'vorsteuer'",
        )
        .bind(neu.buchung_id)
        .fetch_one(ctx.db())
        .await?;
        let (zeitraum, naechster_schritt) = match tag {
            Some(t) => {
                let (z, n) = crate::rechnungsbesitz::zeitraum_und_schritt(ctx, t).await?;
                (Some(z), n)
            }
            None => (None, None),
        };
        Ok(BerichtigungErhalten {
            storno_id: s.storno_id,
            buchung_id: neu.buchung_id,
            rueckwirkend: zurueck,
            vorsteuer_tag: tag,
            zeitraum,
            naechster_schritt,
        })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[schemars(rename = "RechnungspruefungBelegPayload")]
#[serde(deny_unknown_fields)]
pub struct BelegPayload {
    pub beleg_id: Uuid,
}

/// `rechnungspruefung.lesen`: the check of the current Belegdaten of a Beleg.
pub struct Lesen;

impl Command for Lesen {
    const NAME: &'static str = "rechnungspruefung.lesen";
    const DESCRIPTION: &'static str = "The check of the invoice requirements for the Vorsteuer (§ 14 Abs. 4 UStG, small-amount invoice § 33 UStDV) on the current Belegdaten of a Beleg: each requirement, met or missing.";
    const KIND: Kind = Kind::Query;
    type Payload = BelegPayload;
    type Output = Ergebnis;
    async fn handle(p: BelegPayload, ctx: &mut Ctx) -> Result<Ergebnis, Error> {
        let f: Option<serde_json::Value> = sqlx::query_scalar(
            "select felder from belegdaten where beleg_id = $1 order by erfasst_am desc, id desc limit 1",
        )
        .bind(p.beleg_id)
        .fetch_optional(ctx.db())
        .await?;
        let f: Felder = f
            .map(serde_json::from_value)
            .transpose()
            .map_err(crate::internal)?
            .ok_or_else(|| crate::not_found("Belegdaten", "Belegdaten zu diesem Beleg"))?;
        let brutto = brutto_der_felder(&f);
        Ok(pruefen(&f, brutto))
    }
}

/// The gross total the Belegdaten state, else the sum of their lines.
pub fn brutto_der_felder(f: &Felder) -> Betrag {
    f.brutto.as_ref().map(|b| b.wert).unwrap_or_else(|| {
        f.zeilen
            .iter()
            .map(|z| {
                z.brutto.as_ref().map(|b| b.wert).unwrap_or_else(|| {
                    z.netto.as_ref().map_or(Betrag::ZERO, |n| n.wert)
                        + z.steuer.as_ref().map_or(Betrag::ZERO, |s| s.wert)
                })
            })
            .sum()
    })
}

/// Belegarten that are no invoice: no Vorsteuer from them (§ 14 Abs. 1 Satz 1 UStG).
/// A document marked as a small-amount invoice above the limit: it needs every datum of § 14
/// Abs. 4 UStG (kb umsatzsteuer/rechnungsanforderungen-vorsteuer.md, "Kleinbetragsrechnung bis 250
/// Euro"; § 33 Satz 1 UStDV). The warning `kleinbetrag_ueberschritten`.
pub fn kleinbetrag_ueberschritten(b: Option<Belegart>, brutto: Betrag) -> Option<(String, String)> {
    (b == Some(Belegart::Kleinbetragsrechnung) && brutto > KLEINBETRAG).then(|| {
        (
            format!("The invoice totals {brutto} euro, above the 250 euro of a small-amount invoice (§ 33 Satz 1 UStDV); it needs every datum of § 14 Abs. 4 UStG."),
            format!("Die Rechnung beträgt {} €, mehr als die 250 € einer Kleinbetragsrechnung (§ 33 Satz 1 UStDV); sie braucht alle Angaben nach § 14 Abs. 4 UStG.", brutto.to_string().replace('.', ",")),
        )
    })
}

pub fn keine_rechnung(b: Option<Belegart>) -> bool {
    matches!(b, Some(Belegart::Sonstiges | Belegart::Kontoauszug))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::eingang::{Feld, ZeileFelder, Zustand};

    fn s(x: &str) -> Option<Feld<String>> {
        Some(Feld {
            wert: x.into(),
            zustand: Zustand::Gelesen,
        })
    }
    fn b(x: &str) -> Option<Feld<Betrag>> {
        Some(Feld {
            wert: x.parse().unwrap(),
            zustand: Zustand::Gelesen,
        })
    }
    fn voll() -> Felder {
        Felder {
            aussteller: s("Muster Technik GmbH"),
            aussteller_anschrift: s("Musterweg 1, 12345 Musterstadt"),
            aussteller_steuernummer: s("Muster-Steuernummer"),
            empfaenger: s("Muster GmbH"),
            empfaenger_anschrift: s("Beispielstraße 2, 12345 Musterstadt"),
            belegdatum: Some(Feld {
                wert: "2026-10-01".parse().unwrap(),
                zustand: Zustand::Gelesen,
            }),
            leistungsdatum: Some(Feld {
                wert: "2026-10-01".parse().unwrap(),
                zustand: Zustand::Gelesen,
            }),
            rechnungsnummer: s("R-1"),
            leistung: s("1 Notebook"),
            zeilen: vec![ZeileFelder {
                netto: b("1200.00"),
                steuersatz: b("19"),
                steuer: b("228.00"),
                ..Default::default()
            }],
            ..Default::default()
        }
    }

    /// Catalog rechnungen/eingangsrechnung re-eingang-001, -002, -003, -004, -006.
    #[test]
    fn prueft_pflichtangaben_und_kleinbetrag() {
        let b1428: Betrag = "1428.00".parse().unwrap();
        assert!(pruefen(&voll(), b1428).fehlend().is_empty(), "re-eingang-001");
        for (code, f) in [
            (
                "name_anschrift_empfaenger",
                Felder {
                    empfaenger: None,
                    ..voll()
                },
            ),
            (
                "steuernummer_leistender",
                Felder {
                    aussteller_steuernummer: None,
                    ..voll()
                },
            ),
            (
                "leistungszeitpunkt",
                Felder {
                    leistungsdatum: None,
                    ..voll()
                },
            ),
        ] {
            let e = pruefen(&f, b1428);
            assert_eq!(
                e.fehlend().iter().map(|p| p.code).collect::<Vec<_>>(),
                [code],
                "re-eingang-002"
            );
        }
        let mut ohne_steuer = voll();
        ohne_steuer.zeilen[0].steuer = None;
        assert_eq!(
            pruefen(&ohne_steuer, b1428).fehlend()[0].norm,
            "§ 14 Abs. 4 Satz 1 Nr. 8 UStG",
            "re-eingang-002 nr 4"
        );
        let bon = Felder {
            aussteller: s("Muster Markt"),
            aussteller_anschrift: s("Marktplatz 1, 12345 Musterstadt"),
            belegdatum: voll().belegdatum,
            leistung: s("Büromaterial"),
            zeilen: vec![ZeileFelder {
                brutto: b("250.00"),
                steuersatz: b("19"),
                ..Default::default()
            }],
            ..Default::default()
        };
        let e = pruefen(&bon, "250.00".parse().unwrap());
        assert!(e.kleinbetrag && e.fehlend().is_empty(), "re-eingang-003");
        let e = pruefen(&bon, "250.01".parse().unwrap());
        assert!(!e.kleinbetrag && e.fehlend().len() >= 4, "re-eingang-004");
        let ohne_satz = Felder {
            zeilen: vec![ZeileFelder {
                brutto: b("59.50"),
                ..Default::default()
            }],
            ..bon
        };
        assert_eq!(
            pruefen(&ohne_satz, "59.50".parse().unwrap()).fehlend()[0].code,
            "entgelt_und_steuer",
            "re-eingang-006"
        );
    }
}

/// One row of the section Ausgaben > Eingangsrechnungen.
#[derive(Serialize, schemars::JsonSchema)]
pub struct Eingangsrechnungszeile {
    /// Null for a Verbindlichkeit whose Beleg belongs to no Vorgang.
    pub vorgang_id: Option<Uuid>,
    pub beleg_id: Option<Uuid>,
    /// The state of the Vorgang.
    pub zustand: String,
    pub lieferant: Option<String>,
    pub rechnungsnummer: Option<String>,
    pub belegdatum: Option<chrono::NaiveDate>,
    pub brutto: Option<Betrag>,
    pub waehrung: String,
    /// offen, teilweise, bezahlt (also when booked straight on Bank, Kasse or a Gesellschafter), ohne_posten (not booked, or booked without a Posten and without a payment line).
    pub zahlung: String,
    pub rest: Option<Betrag>,
    pub posten_id: Option<Uuid>,
    /// ok, fehlgeschlagen, nicht_geprueft.
    pub pruefung: String,
    pub rueckfrage_offen: bool,
    pub buchung_id: Option<Uuid>,
    /// Booked without Vorsteuer, waiting for the corrected invoice: what is missing.
    pub wartet_auf_berichtigung: Option<String>,
    /// A Verbindlichkeit booked without Belegdaten: amount and date come from the Buchung, its
    /// text stands in `buchungstext`; the Belegdaten can be completed on the Vorgang.
    pub ohne_belegdaten: bool,
    pub buchungstext: Option<String>,
}

const SPALTEN: decuma_commands::liste::Spalten = decuma_commands::liste::Spalten {
    text: &["lieferant", "rechnungsnummer"],
    datum: Some("belegdatum"),
    kategorien: &["zustand", "zahlung", "pruefung"],
    sortierbar: &["belegdatum", "brutto"],
    csv: Some(&[
        "belegdatum",
        "lieferant",
        "rechnungsnummer",
        "brutto",
        "waehrung",
        "zahlung",
        "rest",
        "pruefung",
        "zustand",
    ]),
};

type ZeileRow = (
    Uuid,
    Uuid,
    String,
    Option<serde_json::Value>,
    Option<Uuid>,
    bool,
    Option<String>,
);

/// `eingangsrechnung.liste`: every Vorgang whose Beleg is an incoming invoice (Belegart rechnung or
/// kleinbetragsrechnung, or booked as an expense), with its payment state and the check; and every
/// Verbindlichkeit booked without Belegdaten, so the list holds what the Offene Posten count as
/// still to pay.
pub struct EingangsrechnungListe;

impl Command for EingangsrechnungListe {
    const NAME: &'static str = "eingangsrechnung.liste";
    const DESCRIPTION: &'static str = "The incoming invoices (section Ausgaben): Lieferant, amounts, payment state, the check of the invoice requirements and open Rückfragen per Vorgang; a Verbindlichkeit booked without Belegdaten is a row too (ohne_belegdaten), so the open rest of the rows is what the Offene Posten count as still to pay.";
    const KIND: Kind = Kind::Query;
    type Payload = decuma_commands::liste::Listenabfrage;
    type Output = decuma_commands::liste::Liste<Eingangsrechnungszeile>;
    async fn handle(q: decuma_commands::liste::Listenabfrage, ctx: &mut Ctx) -> Result<Self::Output, Error> {
        crate::betrieb(ctx, None).await?;
        let rows: Vec<ZeileRow> = sqlx::query_as(
            "select v.id, b.id, v.zustand, d.felder,
               (select x.id from buchung x join buchung_beleg bb on bb.buchung_id = x.id
                where bb.beleg_id = b.id and x.storno_von is null and not exists (select 1 from buchung s where s.storno_von = x.id)
                order by x.nummer desc limit 1),
               exists(select 1 from rueckfrage r where r.vorgang_id = v.id and r.zustand = 'offen'),
             (select w.fehlend from berichtigung_erwartet w where w.beleg_id = b.id and w.zugang is null)
             from vorgang v join beleg b on b.vorgang_id = v.id
             left join lateral (select felder from belegdaten where beleg_id = b.id order by erfasst_am desc, id desc limit 1) d on true
             where b.eigenbeleg is null",
        )
        .fetch_all(ctx.db())
        .await?;
        let alle = crate::zahlung::alle(ctx, chrono::NaiveDate::MAX, None).await?;
        // An invoice the Mandant wrote (a revenue Kategorie, or a Forderung) is no incoming one.
        let (_, kats) = crate::regeln::kategorien(ctx, ctx.heute()).await?;
        let erloes: std::collections::HashSet<String> = kats
            .into_iter()
            .filter(|k| k.richtung == "einnahme")
            .map(|k| k.schluessel)
            .collect();
        let gebucht: Vec<Uuid> = rows.iter().filter_map(|r| r.4).collect();
        let geld = crate::zahlung::geldseite(ctx, &gebucht).await?;
        let mut zeilen = vec![];
        let zahlung = |posten: Option<&crate::zahlung::OffenerPosten>, buchung: Option<Uuid>| match posten {
            // Booked and paid at once (Bank, Kasse, privat ausgelegt): no Posten.
            None if buchung.and_then(|b| geld.get(&b)).is_some_and(|g| g.2) => "bezahlt",
            None => "ohne_posten",
            Some(p) if p.rest <= Betrag::ZERO => "bezahlt",
            Some(p) if p.rest < p.betrag => "teilweise",
            Some(_) => "offen",
        };
        for (vorgang, beleg, zustand, felder, buchung, rf, wartet) in rows {
            let ohne_belegdaten = felder.is_none();
            let f: Felder = felder
                .map(serde_json::from_value)
                .transpose()
                .map_err(crate::internal)?
                .unwrap_or_default();
            // The Posten of this Beleg (its latest Buchung may be the payment that cites it too).
            let posten = alle
                .iter()
                .find(|p| p.beleg_ids.contains(&beleg))
                .or_else(|| buchung.and_then(|b| alle.iter().find(|p| p.buchung_id == b)));
            let art = f.belegart.as_ref().map(|x| x.wert);
            let ausgabe = posten.is_some_and(|p| p.art == crate::zahlung::Art::Verbindlichkeit);
            let ausgang = posten.is_some_and(|p| p.art == crate::zahlung::Art::Forderung)
                || f.zeilen
                    .iter()
                    .any(|z| z.kategorie.as_ref().is_some_and(|k| erloes.contains(&k.wert)));
            if ausgang || !(matches!(art, Some(Belegart::Rechnung | Belegart::Kleinbetragsrechnung)) || ausgabe) {
                continue;
            }
            let brutto = Some(brutto_der_felder(&f)).filter(|b| !b.is_zero());
            let pruefung = match brutto {
                Some(b) if pruefen(&f, b).fehlend().is_empty() => "ok",
                Some(_) => "fehlgeschlagen",
                None => "nicht_geprueft",
            };
            let p = posten.filter(|_| ohne_belegdaten);
            zeilen.push(Eingangsrechnungszeile {
                vorgang_id: Some(vorgang),
                beleg_id: Some(beleg),
                zustand,
                lieferant: f.aussteller.map(|x| x.wert),
                rechnungsnummer: f.rechnungsnummer.map(|x| x.wert),
                belegdatum: f.belegdatum.map(|x| x.wert).or(p.map(|p| p.datum)),
                brutto: brutto.or(p.map(|p| p.betrag)),
                waehrung: f.waehrung.map_or_else(|| "EUR".into(), |x| x.wert),
                zahlung: zahlung(posten, buchung).into(),
                rest: posten.map(|p| p.rest),
                posten_id: posten.map(|p| p.posten_id),
                pruefung: pruefung.into(),
                rueckfrage_offen: rf,
                buchung_id: buchung,
                wartet_auf_berichtigung: wartet,
                ohne_belegdaten,
                buchungstext: p.map(|p| p.text.clone()),
            });
        }
        // A Verbindlichkeit no row above holds (its Beleg has no Vorgang, or is an Eigenbeleg).
        let gezeigt: std::collections::HashSet<Uuid> = zeilen.iter().filter_map(|z| z.posten_id).collect();
        let rest: Vec<_> = alle
            .iter()
            .filter(|p| p.art == crate::zahlung::Art::Verbindlichkeit && !gezeigt.contains(&p.posten_id))
            .collect();
        let belege: Vec<Uuid> = rest.iter().flat_map(|p| p.beleg_ids.iter().copied()).collect();
        let mit_daten: std::collections::HashSet<Uuid> =
            sqlx::query_scalar("select distinct beleg_id from belegdaten where beleg_id = any($1)")
                .bind(&belege)
                .fetch_all(ctx.db())
                .await?
                .into_iter()
                .collect();
        for p in rest {
            zeilen.push(Eingangsrechnungszeile {
                vorgang_id: p.vorgang,
                beleg_id: p.beleg_ids.first().copied(),
                zustand: "gebucht".into(),
                lieferant: p.aussteller.clone(),
                rechnungsnummer: p.rechnungsnummer.clone(),
                belegdatum: Some(p.datum),
                brutto: Some(p.betrag),
                waehrung: "EUR".into(),
                zahlung: zahlung(Some(p), Some(p.buchung_id)).into(),
                rest: Some(p.rest),
                posten_id: Some(p.posten_id),
                pruefung: "nicht_geprueft".into(),
                rueckfrage_offen: false,
                buchung_id: Some(p.buchung_id),
                wartet_auf_berichtigung: None,
                ohne_belegdaten: !p.beleg_ids.iter().any(|b| mit_daten.contains(b)),
                buchungstext: Some(p.text.clone()),
            });
        }
        q.anwenden(zeilen, &SPALTEN)
    }
}
