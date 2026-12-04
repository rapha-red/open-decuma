//! The check of an incoming invoice before Vorsteuer is taken from it (Books 4, #124, ADR 0031;
//! kb umsatzsteuer/rechnungsanforderungen-vorsteuer.md, sections "Rechtsgrundlagen" and
//! "Kleinbetragsrechnung und Fahrausweis"): § 14 Abs. 4 Satz 1 UStG above 250 euro, § 33 Satz 1
//! UStDV up to it. A missing datum is a warning naming it; whether Vorsteuer is taken is the
//! person's decision (the product books none on its own: a Vorschlag waits for "Passt, buchen").

use decuma_commands::{Code, Command, Ctx, Error, Freigabeklasse, Kind};
use decuma_core::{Betrag, Uuid};
use serde::{Deserialize, Serialize};

use crate::eingang::{Belegart, Felder};

/// The limit when no version of the rule data covers the day: a supply before 1 January 2017,
/// when the limit was lower and is not rule data (catalog re-eingang-026). No relief: every datum
/// of § 14 Abs. 4 UStG is checked, never the 250 euro of later years.
pub const KLEINBETRAG_OHNE_REGEL: Betrag = Betrag::ZERO;

/// The limit of a small-amount invoice for a supply on day `tag` (rule data `grenze`
/// `kleinbetragsrechnung`, § 33 Satz 1 UStDV, "nicht übersteigt": the limit itself is one, a cent
/// above is not). The day of the supply decides, not the date of the invoice (BMF vom 15.11.2017;
/// kb umsatzsteuer/rechnungsanforderungen-vorsteuer.md, "Rechtsgrundlagen").
pub async fn kleinbetrag_grenze(ctx: &mut Ctx, tag: chrono::NaiveDate) -> Result<Betrag, Error> {
    let v = match crate::regeln::version(ctx, "grenze", "kleinbetragsrechnung", tag).await {
        Ok(v) => v,
        Err(e) if e.code == Code::Validation => return Ok(KLEINBETRAG_OHNE_REGEL),
        Err(e) => return Err(e),
    };
    v.inhalt
        .iter()
        .find(|e| e["schluessel"] == "gesamtbetrag")
        .and_then(|e| e["betrag"].as_str()?.parse().ok())
        .ok_or_else(|| crate::internal("grenze kleinbetragsrechnung gesamtbetrag"))
}

/// The day whose limit applies to Belegdaten `f`: the day of the supply, else the Belegdatum.
pub fn pruef_tag(f: &Felder, heute: chrono::NaiveDate) -> chrono::NaiveDate {
    f.leistungsdatum
        .as_ref()
        .or(f.belegdatum.as_ref())
        .map_or(heute, |x| x.wert)
}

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
    #[serde(rename = "checks")]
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

/// The requirements of the Belegdaten `f` of an invoice of `brutto` euro in total; `grenze` is the
/// limit of a small-amount invoice ([`kleinbetrag_grenze`]).
pub fn pruefen(f: &Felder, brutto: Betrag, grenze: Betrag) -> Ergebnis {
    let klein = brutto <= grenze;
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
            da(&f.aussteller_steuernummer) || da(&f.issuer_ust_idnr),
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
    pr(
        "steuer_nicht_zu_hoch",
        f.zeilen.iter().all(steuer_nicht_zu_hoch),
        "§ 14c Abs. 1 UStG; § 15 Abs. 1 Satz 1 Nr. 1 UStG",
        "Steuerbetrag nicht höher als die gesetzlich geschuldete Steuer",
    );
    Ergebnis {
        kleinbetrag: klein,
        pruefungen: p,
    }
}

/// A line that states its tax shows at most what its rate yields on its Entgelt: a higher amount is
/// owed by the issuer under § 14c Abs. 1 UStG and is no Vorsteuer (Abschnitt 15.2 Abs. 1 Satz 2
/// UStAE; kb umsatzsteuer/storno-und-14c.md, Fall b1; kb buchfuehrung/dauerschuldverhaeltnis-
/// vertrag-als-beleg.md: "höchstens die gesetzlich geschuldete"). A line without a rate, a tax or an
/// amount is not judged here (the data checks above name what is missing).
pub fn steuer_nicht_zu_hoch(z: &crate::eingang::ZeileFelder) -> bool {
    let w = |f: &Option<crate::eingang::Feld<Betrag>>| f.as_ref().map(|x| x.wert);
    let (Some(satz), Some(steuer)) = (w(&z.steuersatz), w(&z.steuer)) else {
        return true;
    };
    let gesetzlich = match (w(&z.netto), w(&z.brutto)) {
        (Some(n), _) => crate::regeln::steuer_aus_netto(n, satz),
        (None, Some(b)) => crate::regeln::steuer_aus_brutto(b, satz),
        (None, None) => return true,
    };
    steuer <= gesetzlich
}

/// Whether the duty to issue an e-invoice reached an incoming invoice that is no e-invoice (kb
/// accounting/e-rechnung.md, "Anwendungsbereich", "Stichtage der Ausstellungspflicht" and
/// "Vorsteuerabzug bei falschem Format"; catalog re-eingang-013 and -014).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Formbefund {
    /// No duty: an e-invoice, an issuer abroad, a small-amount invoice, a Fahrausweis or contract,
    /// or a transition of § 27 Abs. 38 Nr. 1 UStG covers it.
    Frei,
    /// § 27 Abs. 38 Nr. 2 UStG: allowed only if the issuer's Gesamtumsatz of the previous year was
    /// at most the limit; the recipient may rely on it unless known facts speak against it (BMF vom
    /// 15.10.2024, Rn. 59).
    Umsatzgrenze,
    /// The duty applied: dem Grunde nach no Vorsteuer (BMF vom 15.10.2024, Rn. 56).
    Pflicht,
}

/// `inland`: the issuer sits at home (both sides at home, § 14 Abs. 2 Satz 2 Nr. 1 UStG); the
/// Mandant is the business recipient. `ausgestellt` stands for the day of transmission.
pub fn format_befund(
    u: &crate::rechnung::Uebergang,
    inland: bool,
    belegart: Option<Belegart>,
    strukturiert: bool,
    leistung: chrono::NaiveDate,
    ausgestellt: chrono::NaiveDate,
    brutto: Betrag,
) -> Formbefund {
    use crate::rechnung::{ERechnungLage, e_rechnung_lage};
    if strukturiert
        || !inland
        || brutto <= u.kleinbetrag
        || !matches!(belegart, None | Some(Belegart::Rechnung))
        || leistung < u.nr_1.leistung_ab
    {
        return Formbefund::Frei;
    }
    match e_rechnung_lage(u, leistung, ausgestellt, true) {
        ERechnungLage::Pflicht => Formbefund::Pflicht,
        ERechnungLage::Umsatzgrenze => Formbefund::Umsatzgrenze,
        _ => Formbefund::Frei,
    }
}

/// The warning of `Formbefund::Umsatzgrenze` for a service of `jahr`.
pub(crate) fn warn_umsatzgrenze(ctx: &mut Ctx, u: &crate::rechnung::Uebergang, jahr: i32) {
    let bis = u.nr_2.umsatz_vorjahr_bis.unwrap_or_default();
    ctx.warn(
        "e_rechnung_umsatzgrenze",
        &format!("For a service of {jahr} the issuer may send another invoice than an e-invoice only if his Gesamtumsatz of the previous year was at most {bis} (§ 27 Abs. 38 Nr. 2 UStG). Unless you know otherwise, you may rely on it (BMF of 15.10.2024, Rn. 59)."),
        &format!("Für eine Leistung aus {jahr} darf der Aussteller eine andere als eine E-Rechnung nur schicken, wenn sein Gesamtumsatz im Vorjahr höchstens {} betrug (§ 27 Abs. 38 Nr. 2 UStG). Weißt du nichts anderes, darfst du davon ausgehen (BMF vom 15.10.2024, Rn. 59).", crate::DE.eur(bis)),
    );
}

/// The code of the warning and of the hold when an invoice read at home should have been an
/// e-invoice (`Formbefund::Pflicht`); the marker of its question (`reading::open_e_invoice_question`).
pub const E_INVOICE_REQUIRED: &str = "e_invoice_required";
/// The hold code when a read invoice above the small-amount limit lacks a datum of § 14 Abs. 4
/// Satz 1 UStG; each missing datum is a warning `invoice_detail_missing.<code>`.
pub const INVOICE_DETAIL_MISSING: &str = "invoice_detail_missing";

/// The warning and hold code when a Beleg read as a kind that is no invoice (`keine_rechnung`)
/// shows a tax rate: its Vorsteuer waits for the person.
pub const NOT_AN_INVOICE: &str = "not_an_invoice";

/// What the invoice checks of a reading settled for its case.
#[derive(Default)]
pub(crate) struct AtReading {
    /// The codes that hold the case for the person (no `case.ready`).
    pub held: Vec<String>,
    /// The Vorschlag waits: no Vorschlag with Vorsteuer before the answer.
    pub no_proposal: bool,
    /// The answer to the e-invoice question, once given.
    pub e_invoice_answer: Option<String>,
}

/// The checks of the capture, run when a Beleg is read (the person's capture runs them again):
/// - above the small-amount limit, each missing datum of § 14 Abs. 4 Satz 1 UStG is a warning
///   naming it (kb umsatzsteuer/rechnungsanforderungen-vorsteuer.md, "Kleinbetragsrechnung und
///   Fahrausweis": "fehlende Angaben sind eine Warnung mit Benennung der fehlenden Angabe, die
///   Entscheidung über den Vorsteuerabzug trifft der Nutzer"; catalog re-eingang-004), and the case
///   waits for the person;
/// - an invoice from an issuer at home that should have been an e-invoice (`format_befund`
///   Pflicht; kb accounting/e-rechnung.md, "Vorsteuerabzug bei falschem Format"; BMF vom
///   15.10.2024, Rn. 56 to 59; catalog re-eingang-014): the question with the three ways, and no
///   Vorschlag with Vorsteuer and no `case.ready` before its answer; Umsatzgrenze: the warning;
/// - a Beleg read as a kind that is no invoice (`sonstiges`): the invoice check by its amount, and
///   the warning and hold `not_an_invoice`, because the capture refuses its Vorsteuer.
///
/// Nothing when no Vorsteuer can arise from the Beleg (a Kleinunternehmer, no tax shown).
/// `ask` false: only whether they hold, no warning and no question (beside a question that is open).
pub(crate) async fn at_reading(
    ctx: &mut Ctx,
    vorgang: Uuid,
    beleg: Uuid,
    f: &Felder,
    ask: bool,
) -> Result<AtReading, Error> {
    let mut out = AtReading::default();
    let Some(brutto) = f.brutto_gesamt() else {
        return Ok(out);
    };
    let tag = pruef_tag(f, ctx.heute());
    let ku = crate::regeln::status(ctx, tag).await.is_ok_and(|s| s.kleinunternehmer);
    if !crate::supply_date::vorsteuer_possible(f, ku) {
        return Ok(out);
    }
    let belegart = f.belegart.as_ref().map(|b| b.wert);
    let grenze = kleinbetrag_grenze(ctx, tag).await?;
    // A document that bills a supply is an invoice whatever its name (§ 14 Abs. 1 UStG): a Beleg read
    // as `sonstiges` with a tax rate is checked by its amount like one.
    if matches!(
        belegart,
        None | Some(Belegart::Rechnung | Belegart::BewirtungBeleg | Belegart::Sonstiges)
    ) {
        let e = pruefen(f, brutto, grenze);
        // The day of the supply is what the open question asks.
        let missing = |p: &&Pruefung| ask || p.code != "leistungszeitpunkt";
        if !e.kleinbetrag && e.fehlend().iter().any(missing) {
            for p in e.fehlend().iter().filter(|_| ask) {
                ctx.warn(
                    &format!("{INVOICE_DETAIL_MISSING}.{}", p.code),
                    &format!("{}: {}. The invoice does not state it.", p.norm, p.angabe),
                    &format!("{}: {}. Die Rechnung nennt es nicht.", p.norm, p.angabe),
                );
            }
            out.held.push(INVOICE_DETAIL_MISSING.into());
        }
    }
    // The capture refuses Vorsteuer on a kind that is no invoice (erfassung, catalog re-eingang-012),
    // so the reading holds it (kb buchfuehrung/hinweise-beim-lesen-eines-belegs.md: a document without
    // invoice character "hält die Vorsteuer an").
    if keine_rechnung(belegart) {
        if ask {
            ctx.warn(
                NOT_AN_INVOICE,
                "This document was read as no invoice; Vorsteuer needs an invoice (§ 15 Abs. 1 Satz 1 Nr. 1 Satz 2 UStG). If it bills the supply, it is one whatever its name (§ 14 Abs. 1 UStG): correct its kind. Otherwise book it without Vorsteuer or request the invoice.",
                "Dieses Dokument wurde als keine Rechnung gelesen; Vorsteuer setzt eine Rechnung voraus (§ 15 Abs. 1 Satz 1 Nr. 1 Satz 2 UStG). Rechnet es über die Leistung ab, ist es eine, wie auch immer es heißt (§ 14 Abs. 1 UStG): Korrigiere seine Art. Sonst buche ohne Vorsteuer oder fordere die Rechnung an.",
            );
        }
        out.held.push(NOT_AN_INVOICE.into());
    }
    let Some(belegdatum) = f.belegdatum.as_ref().map(|d| d.wert) else {
        return Ok(out);
    };
    let name = f
        .aussteller
        .as_ref()
        .map(|a| a.wert.trim().to_string())
        .unwrap_or_default();
    let abroad: bool = sqlx::query_scalar(
        "select exists(select 1 from geschaeftspartner where archiviert_am is null and lower(name) = lower($1)
           and sitz in ('eu', 'drittland'))",
    )
    .bind(&name)
    .fetch_one(ctx.db())
    .await?;
    if abroad || ausland_moeglich(f) {
        return Ok(out);
    }
    let strukturiert: bool =
        sqlx::query_scalar("select exists(select 1 from belegdaten where beleg_id = $1 and quelle = 'struktur')")
            .bind(beleg)
            .fetch_one(ctx.db())
            .await?;
    let u = match crate::rechnung::uebergang(ctx, belegdatum).await {
        Ok(u) => u,
        Err(e) if e.code == Code::Validation => return Ok(out),
        Err(e) => return Err(e),
    };
    let leistung = f.leistungsdatum.as_ref().map_or(belegdatum, |d| d.wert);
    match format_befund(&u, true, belegart, strukturiert, leistung, belegdatum, brutto) {
        Formbefund::Umsatzgrenze if !ask => {}
        Formbefund::Umsatzgrenze => warn_umsatzgrenze(ctx, &u, chrono::Datelike::year(&leistung)),
        Formbefund::Pflicht => {
            let frage: Option<(String, Option<String>)> = sqlx::query_as(
                "select zustand, antwort from rueckfrage where vorgang_id = $1 and art = $2 and bezug->>$3 = 'true'
                 order by erstellt_am desc limit 1",
            )
            .bind(vorgang)
            .bind(crate::reading::QUESTION)
            .bind(E_INVOICE_REQUIRED)
            .fetch_optional(ctx.db())
            .await?;
            match frage {
                Some((z, a)) if z == "beantwortet" => out.e_invoice_answer = a,
                _ if !ask => out.no_proposal = true,
                da => {
                    let jahr = chrono::Datelike::year(&leistung);
                    ctx.warn(
                        E_INVOICE_REQUIRED,
                        &format!("This invoice is no e-invoice although the issuer had to send one (service of {jahr}, § 14 Abs. 2 Satz 2 Nr. 1, § 27 Abs. 38 UStG); in principle it gives no Vorsteuer (BMF of 15.10.2024, Rn. 56). Answer the question of this case."),
                        &format!("Diese Rechnung ist keine E-Rechnung, obwohl der Aussteller eine schicken musste (Leistung aus {jahr}, § 14 Abs. 2 Satz 2 Nr. 1, § 27 Abs. 38 UStG); dem Grunde nach gibt sie keinen Vorsteuerabzug (BMF vom 15.10.2024, Rn. 56). Beantworte die Rückfrage dieses Vorgangs."),
                    );
                    if da.is_none() {
                        crate::reading::open_e_invoice_question(ctx, vorgang, beleg).await?;
                    }
                    out.held.push(E_INVOICE_REQUIRED.into());
                    out.no_proposal = true;
                }
            }
        }
        Formbefund::Frei => {}
    }
    Ok(out)
}

/// Applies the answer to the e-invoice question to a capture: wait for the e-invoice (booked
/// without Vorsteuer until it arrives), without Vorsteuer for good, or the way of Rn. 58 or 59.
pub(crate) fn apply_e_invoice_answer(e: &mut crate::erfassung::Erfassung, antwort: &str) {
    match antwort {
        crate::reading::WAIT_FOR_AMENDMENT => e.auf_berichtigung_warten = true,
        crate::reading::WITHOUT_VORSTEUER => crate::reading::without_vorsteuer(e),
        w => e.e_rechnung_weg = serde_json::from_value(serde_json::Value::String(w.into())).ok(),
    }
}

/// Signs that the issuer may sit abroad: a USt-IdNr. of another member state (two letters other
/// than DE in front), or amounts in another currency. They decide nothing (kb
/// umsatzsteuer/reverse-charge-eingangsleistungen.md, "Rückfragen bei einer Rechnung aus dem
/// Ausland": the seat on a card payment and the currency decide nothing); they raise the Rückfrage
/// `lieferant_sitz` before German tax is taken as Vorsteuer.
/// The number is looked for where the reading puts it: `issuer_ust_idnr`, or a Steuernummer that
/// still holds one.
pub fn ausland_moeglich(f: &Felder) -> bool {
    // A USt-IdNr.: the country code, then mostly digits (synthetic: IE9999999XX). leakguard: allow
    let laenderkennung = [&f.aussteller_steuernummer, &f.issuer_ust_idnr].into_iter().any(|x| {
        let id = x.as_ref().map(|x| x.wert.trim().to_uppercase()).unwrap_or_default();
        id.chars().take(2).all(|c| c.is_ascii_alphabetic())
            && !id.starts_with("DE")
            && id.chars().filter(char::is_ascii_digit).count() >= 5
    });
    let waehrung = f
        .waehrung
        .as_ref()
        .is_some_and(|w| !w.wert.trim().eq_ignore_ascii_case("EUR"));
    laenderkennung || waehrung
}

/// The Rückfrage on the seat of the issuer of an invoice with German tax that may come from abroad.
pub const SITZ_RUECKFRAGE: &str = "lieferant_sitz";

/// The answers to `lieferant_sitz`, as their codes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SitzAntwort {
    /// At home, or through a business establishment at home that takes part (its German USt-IdNr.
    /// on the invoice), or goods from a warehouse at home with German tax: Vorsteuer Kennzahl 66.
    Inland,
    /// In another member state: the recipient owes the tax (§ 13b UStG).
    Eu,
    /// In a third country: the recipient owes the tax (§ 13b Abs. 2 Nr. 1 UStG).
    Drittland,
}

impl SitzAntwort {
    pub const CODES: [&'static str; 3] = ["inland", "eu", "drittland"];
    pub fn aus(code: &str) -> Option<Self> {
        serde_json::from_value(serde_json::Value::String(code.into())).ok()
    }
}

/// The way the person names for Vorsteuer from an invoice that should have been an e-invoice
/// (BMF vom 15.10.2024, Rn. 58 and 59; the third way, the corrected e-invoice, is
/// `auf_berichtigung_warten`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FormWeg {
    /// The material conditions of the deduction are proven otherwise (Rn. 58).
    ObjektiverNachweis,
    /// You could assume that the issuer used a transition of § 27 Abs. 38 UStG (Rn. 59).
    UebergangsregelAngenommen,
}

/// The warning text of the missing data.
pub fn warnung(e: &Ergebnis) -> Option<(String, String)> {
    let f = e.fehlend();
    if f.is_empty() {
        return None;
    }
    let de: Vec<String> = f.iter().map(|p| format!("{} ({})", p.angabe, p.norm)).collect();
    // The fields of the Belegdaten that state them (api-run H6), so a caller knows what to add.
    let mut felder: Vec<&str> = f.iter().flat_map(|p| feld(p.code)).copied().collect();
    felder.dedup();
    Some((
        format!(
            "Vorsteuer is booked from this invoice, but the Belegdaten lack: {}. If the invoice shows them, add {} with beleg_data.correct; if it does not, request a corrected invoice and correct the Buchung without Vorsteuer (buchung.correct).",
            de.join("; "),
            felder.join(", ")
        ),
        format!(
            "Die Vorsteuer aus dieser Rechnung ist gebucht, aber in den Belegdaten fehlt: {}. Zeigt die Rechnung es, ergänze es in den Belegdaten; sonst fordere eine korrigierte Rechnung an und korrigiere die Buchung ohne Vorsteuer.",
            de.join("; ")
        ),
    ))
}

/// The input fields of the Belegdaten (`buchung.record`, `beleg_data.correct`) a requirement reads.
fn feld(code: &str) -> &'static [&'static str] {
    match code {
        "name_anschrift_leistender" => &["aussteller", "aussteller_anschrift"],
        "name_anschrift_empfaenger" => &["empfaenger", "empfaenger_anschrift"],
        "steuernummer_leistender" => &["aussteller_steuernummer or issuer_ust_idnr"],
        "ausstellungsdatum" => &["belegdatum"],
        "rechnungsnummer" => &["rechnungsnummer"],
        "menge_art" => &["leistung"],
        "leistungszeitpunkt" => &["leistungsdatum"],
        "entgelt" => &["rows[].netto"],
        "entgelt_und_steuer" => &["rows[].steuersatz", "rows[].brutto"],
        "steuersatz_und_betrag" => &["rows[].steuersatz", "rows[].steuer"],
        "steuer_nicht_zu_hoch" => &["rows[].steuer"],
        _ => &[],
    }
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
    /// "Was it for us?" (`RecipientScope::ForUs`): yes; the invoice needs no correction.
    ForUs,
    /// The performance was for us, the invoice is made out to someone else.
    FuerUnsAndererEmpfaenger,
    /// The performance was not for us.
    NichtFuerUns,
}

impl EmpfaengerAntwort {
    pub const CODES: [&'static str; 3] = ["wir_sind_gemeint", "fuer_uns_anderer_empfaenger", "nicht_fuer_uns"];
    /// The answers where the recipient on the invoice is no condition of the Vorsteuer.
    pub const FOR_US_CODES: [&'static str; 2] = ["for_us", "nicht_fuer_uns"];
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
        EmpfaengerAntwort::WirSindGemeint | EmpfaengerAntwort::ForUs => EmpfaengerWirkung::MitVorsteuer,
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
    /// The Mandant's own number beside an inexact name (a brand, a spelling, without the
    /// Rechtsform): Vorsteuer with a warning.
    OwnNumber,
    /// A natural person's own full name without her address: the Rückfrage with the proposal "we are
    /// meant"; another person may carry the same name.
    OwnNameOtherAddress,
    /// The Mandant's own number beside the name of a Gesellschafter, Inhaber or Beschäftigter: the
    /// Rückfrage with the proposal "we are meant".
    OwnNumberOtherPerson,
    /// The number of somebody else, whatever the name: the Rückfrage without a proposal.
    ForeignNumber,
    /// Another person: the Rückfrage `empfaenger_weicht_ab`.
    AndererEmpfaenger,
}

impl EmpfaengerBefund {
    /// Whether the person is asked (where the recipient counts, `RecipientScope::Invoice`).
    pub fn asks(self) -> bool {
        matches!(
            self,
            Self::AndererEmpfaenger | Self::OwnNameOtherAddress | Self::OwnNumberOtherPerson | Self::ForeignNumber
        )
    }
    /// The answer the question proposes, if any.
    pub fn proposal(self) -> Option<EmpfaengerAntwort> {
        matches!(self, Self::OwnNumberOtherPerson | Self::OwnNameOtherAddress)
            .then_some(EmpfaengerAntwort::WirSindGemeint)
    }
}

/// What identifies the Mandant on an incoming invoice (kb umsatzsteuer/rechnungsanforderungen-
/// vorsteuer.md, "Falscher oder ungenauer Rechnungsempfänger").
#[derive(Clone, Debug, Default)]
pub struct OwnSigns {
    /// The Mandant's and its Betriebe's names; of a natural person only the Betriebe: the display
    /// name is free text and no sign of the business.
    pub names: Vec<String>,
    /// The display name of the Mandant.
    pub display_name: String,
    pub brands: Vec<String>,
    pub address: Option<String>,
    pub ust_idnr: Option<String>,
    pub steuernummern: Vec<String>,
    /// Gesellschafter and the Inhaber; never employees, whose names a member without "Sieht Lohn"
    /// could test with a Beleg.
    pub people: Vec<String>,
    /// The Mandant is a natural person: each person with the names of her Betriebe.
    pub natural: Vec<(String, Vec<String>)>,
    /// Every stored address of the Mandant.
    pub addresses: Vec<String>,
    /// Every person stored in the Mandant, with or without a Betrieb.
    pub persons: Vec<String>,
    /// A USt-IdNr. stored beside another one, not counted until the person clears which is right:
    /// printed, it is like no number.
    pub unclear_numbers: Vec<String>,
}

/// What is stored about the Mandant, from which its signs follow (`OwnSigns::of`).
#[derive(Clone, Debug, Default)]
pub struct StoredSigns {
    pub display_name: String,
    pub brands: Vec<String>,
    /// Street, postal code and city of the master data, empty when none is stored.
    pub address: String,
    pub ust_idnr: Option<String>,
    /// Of the master data and of the Betriebe.
    pub steuernummern: Vec<String>,
    pub betriebe: Vec<String>,
    pub people: Vec<String>,
    /// The Mandant is a natural person.
    pub natural_person: bool,
    /// Each natural person who runs a Betrieb, with the names of her Betriebe.
    pub owners: Vec<(String, Vec<String>)>,
    pub persons: Vec<String>,
    /// USt-IdNr., Steuernummer and address of the sender of the own invoices, per Betrieb.
    pub details: Vec<(Option<String>, Option<String>, Option<String>)>,
}

/// How a name relates to the natural person the Mandant is (kb umsatzsteuer/
/// rechnungsanforderungen-vorsteuer.md, "Natürliche Person als Mandant").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PersonSign {
    /// Her full name, alone or with exactly one of her Betriebe.
    Full,
    /// Her surname alone or with a shortened first name.
    Short,
    /// Another or a second person, another Betrieb or a Rechtsform beside the name, or a full name
    /// two stored persons carry.
    Other,
    /// No word of her name, the stored name of a Betrieb or a brand, or the Mandant is no natural
    /// person.
    None,
}

/// The own USt-IdNr. from the master data and the invoice details of the Betriebe, and the numbers
/// not counted: one Unternehmer has one (§ 27a Abs. 1 UStG, Abschnitt 27a.1 Abs. 1 Satz 6 UStAE), so
/// two different ones leave the master data's, or none.
pub fn own_ust_idnr(master: Option<String>, details: &[String]) -> (Option<String>, Vec<String>) {
    let plain = crate::partner::normalisieren;
    let set: Vec<&String> = details.iter().filter(|n| !plain(n).is_empty()).collect();
    let own = master.filter(|m| !plain(m).is_empty()).or_else(|| {
        let first = set.first()?;
        set.iter().all(|n| plain(n) == plain(first)).then(|| first.to_string())
    });
    let differs = |n: &&&String| own.as_ref().is_none_or(|o| plain(o) != plain(n));
    let unclear = set.iter().filter(differs).map(|n| n.to_string()).collect();
    (own, unclear)
}

/// The number printed as the recipient's against the Mandant's own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecipientNumber {
    Own,
    Foreign,
    /// None printed, or nothing of the same kind to compare it with.
    None,
}

impl OwnSigns {
    pub fn of(s: StoredSigns) -> Self {
        let natural = match (s.natural_person, s.owners.is_empty()) {
            (false, _) => vec![],
            (true, false) => s.owners,
            (true, true) => s.persons.iter().map(|p| (p.clone(), s.betriebe.clone())).collect(),
        };
        let mut names = s.betriebe;
        if natural.is_empty() {
            names.insert(0, s.display_name.clone());
        }
        // Two Unternehmer in one Mandant: the invoice details of one beside the name of the other
        // show nothing.
        let one = natural.len() < 2;
        let mut steuernummern = s.steuernummern;
        let (mut numbers, mut addresses) = (vec![], vec![s.address.clone()]);
        for (u, n, a) in s.details {
            numbers.extend(u.filter(|_| one));
            steuernummern.extend(n);
            // The address of the master data is the one in force; the sender's counts where there is none.
            addresses.extend(a.filter(|_| s.address.is_empty()));
        }
        // It may be the one a couple shares, which names neither (same kb section, "Schutz").
        if !one || (!natural.is_empty() && s.persons.len() > 1) {
            steuernummern.clear();
        }
        addresses.retain(|a| !a.is_empty());
        let (ust_idnr, unclear_numbers) = own_ust_idnr(s.ust_idnr, &numbers);
        OwnSigns {
            names,
            display_name: s.display_name,
            brands: s.brands,
            address: Some(s.address),
            ust_idnr,
            steuernummern,
            people: s.people,
            natural,
            addresses,
            persons: s.persons,
            unclear_numbers,
        }
    }

    /// Whether an address is at an own mail domain (a brand that is a domain).
    pub fn mail(&self, address: Option<&str>) -> bool {
        let Some((_, domain)) = address.and_then(|a| a.trim().rsplit_once('@')) else {
            return false;
        };
        self.brands
            .iter()
            .any(|b| b.contains('.') && b.trim().trim_start_matches('@').eq_ignore_ascii_case(domain))
    }

    /// A USt-IdNr. is compared with the own USt-IdNr.; a Steuernummer (digits) only shows the
    /// Mandant when equal: the same number is written in several formats.
    pub fn number(&self, printed: Option<&str>) -> RecipientNumber {
        let n = crate::partner::normalisieren(printed.unwrap_or_default());
        let own = |x: &String| crate::partner::normalisieren(x) == n;
        if n.is_empty() || self.unclear_numbers.iter().any(own) {
            RecipientNumber::None
        } else if self.ust_idnr.as_ref().is_some_and(own) || self.steuernummern.iter().any(own) {
            RecipientNumber::Own
        } else if self.ust_idnr.is_some() && n.chars().take(2).all(|c| c.is_ascii_alphabetic()) {
            RecipientNumber::Foreign
        } else {
            RecipientNumber::None
        }
    }

    /// A name without a Rechtsform that names a Gesellschafter, Inhaber or Beschäftigter.
    fn person(&self, name: &str) -> bool {
        let (words, form) = name_words(name);
        form.is_empty()
            && self.people.iter().any(|p| {
                let (p, _) = name_words(p);
                !p.is_empty() && p.iter().all(|w| words.contains(w))
            })
    }

    fn person_sign(&self, name: &str) -> PersonSign {
        let (words, plain_name) = (person_words(name), name_words(name).1.is_empty());
        // Two Unternehmer, or two persons of one name: the name does not say which.
        let ambiguous = self.natural.len() > 1
            || self.natural.iter().any(|(p, _)| {
                let same = |x: &&String| person_words(x) == person_words(p);
                self.persons.iter().filter(same).count() > 1
            });
        let joined = self.names_several(name);
        let full = |(p, betriebe): &(String, Vec<String>)| {
            let p = person_words(p);
            words == p
                || (words.is_superset(&p)
                    && betriebe
                        .iter()
                        .any(|b| words == person_words(b).union(&p).cloned().collect()))
        };
        if !words.is_empty() && plain_name && self.natural.iter().any(full) {
            let other = ambiguous || joined;
            return if other { PersonSign::Other } else { PersonSign::Full };
        }
        let near = |(p, _): &(String, Vec<String>)| !person_words(p).is_disjoint(&words);
        if self.stored_name(name) || !self.natural.iter().any(near) {
            return PersonSign::None;
        }
        let short = |(p, _): &(String, Vec<String>)| {
            let (stored, _) = name_words(p);
            words.iter().all(|w| stored.contains(w) || initial(w, &stored))
                && stored.last().is_some_and(|l| words.contains(l))
        };
        if plain_name && !ambiguous && !joined && self.natural.iter().any(short) {
            PersonSign::Short
        } else {
            PersonSign::Other
        }
    }

    /// Whether a name joins several ("Herr und Frau Muster", "Mia & J. Muster", "Mia Muster & Co."),
    /// outside the name of a Betrieb that does so itself.
    fn names_several(&self, name: &str) -> bool {
        let tokens = |x: &str| -> Vec<String> {
            let spaced = x.to_lowercase().replace('&', " & ").replace('+', " + ");
            let kept = |c: char| c.is_alphanumeric() || c == '&' || c == '+';
            let words = spaced.split(|c: char| !kept(c)).filter(|w| !w.is_empty());
            words.map(String::from).collect()
        };
        let mut t = tokens(name);
        let names = self.names.iter().chain(&self.brands);
        for own in names.filter(|x| !self.only_persons(x)).map(|x| tokens(x)) {
            if let Some(at) = (!own.is_empty())
                .then(|| t.windows(own.len()).position(|w| w == own))
                .flatten()
            {
                t.drain(at..at + own.len());
            }
        }
        // "U. Muster" is an initial, "Mia u. Jan Muster" are two.
        t.iter()
            .enumerate()
            .any(|(n, w)| matches!(w.as_str(), "und" | "&" | "+" | "co") || (n > 0 && w == "u"))
    }

    /// A name made only of words and initials of the stored persons and of words for a household: it
    /// says no more than their names.
    fn only_persons(&self, name: &str) -> bool {
        const HOUSEHOLD: [&str; 6] = ["familie", "fam", "eheleute", "ehepaar", "haushalt", "privat"];
        let stored: Vec<String> = self.persons.iter().flat_map(|p| name_words(p).0).collect();
        let natural = self.natural.iter().flat_map(|(p, _)| name_words(p).0);
        let stored: Vec<String> = stored.into_iter().chain(natural).collect();
        name_words(name).1.is_empty()
            && person_words(name)
                .iter()
                .all(|w| stored.contains(w) || initial(w, &stored) || HOUSEHOLD.contains(&w.as_str()))
    }

    /// Whether nothing but the name of the natural person the Mandant is connects the Beleg with the
    /// business: no name of a Betrieb, no brand, no own USt-IdNr. (a Steuernummer is no sign of a
    /// business). Such a Beleg is booked only by a person (kb, same section, "Für sein Unternehmen";
    /// Abschnitt 15.2b Abs. 2 Satz 1, 15.2c Abs. 17 Satz 4 UStAE; catalog re-eingang-046).
    pub fn name_only(&self, name: &str, number: Option<&str>) -> bool {
        let plain = crate::partner::normalisieren;
        let number = plain(number.unwrap_or_default());
        let sign = self.person_sign(name);
        // Of two Unternehmer the number may be the other's.
        let hers = !number.is_empty() && self.ust_idnr.as_ref().is_some_and(|u| plain(u) == number);
        if sign == PersonSign::None || (hers && self.natural.len() < 2) {
            return false;
        }
        let named = person_words(name);
        // A Betrieb that carries the person's own name says nothing more than the name.
        let of_a_betrieb = |(_, betriebe): &(String, Vec<String>)| {
            let mut own = betriebe.iter().filter(|b| !self.only_persons(b));
            own.any(|b| person_words(b).is_subset(&named))
        };
        sign != PersonSign::Full || !self.natural.iter().any(of_a_betrieb)
    }

    /// The Mandant's name, a Betrieb or a brand as stored, letters and digits only. Of a natural person
    /// not one that says no more than her name.
    fn stored_name(&self, name: &str) -> bool {
        let n = crate::reading::plain(name);
        !n.is_empty()
            && (self.natural.is_empty() || !self.only_persons(name))
            && self
                .names
                .iter()
                .chain(&self.brands)
                .any(|x| crate::reading::plain(x) == n)
    }

    fn own_address(&self, printed: Option<&str>) -> bool {
        let plain = |x: &str| {
            let p = crate::reading::plain(x);
            p.strip_suffix("deutschland")
                .or(p.strip_suffix("germany"))
                .unwrap_or(&p)
                .to_string()
        };
        // An e-invoice ends with the country code; a city may end with its letters.
        printed.map(plain).is_some_and(|a| {
            let own = self.addresses.iter().map(|x| plain(x));
            !a.is_empty() && own.into_iter().any(|x| a == x || a == format!("{x}de"))
        })
    }

    /// A name that shows the Mandant without its number beside it.
    fn shown_by(&self, name: &str) -> bool {
        match self.person_sign(name) {
            PersonSign::Full => true,
            PersonSign::Short | PersonSign::Other => false,
            PersonSign::None => self.named(name),
        }
    }

    /// Whether a name is the Mandant's, also inexactly: a brand, the name without its Rechtsform or
    /// shortened, or a misspelling. A name with another Rechtsform, or a shortened one with any,
    /// may be another company of the same people and is not.
    pub fn named(&self, name: &str) -> bool {
        let plain = |x: &str| {
            x.chars()
                .filter(|c| c.is_alphanumeric())
                .flat_map(char::to_lowercase)
                .collect::<String>()
        };
        let n = plain(name);
        if n.is_empty() {
            return false;
        }
        let (words, form) = name_words(name);
        // The bare name of one of its people ("Erika Beispiel" of the Erika Beispiel GmbH).
        let person = self.person(name);
        self.names.iter().chain(&self.brands).any(|own| {
            if plain(own) == n {
                return true;
            }
            if person {
                return false;
            }
            let (own_words, own_form) = name_words(own);
            let same_form = form == own_form;
            (form.is_empty() && !words.is_empty() && words.iter().all(|w| own_words.contains(w)))
                || (same_form && words == own_words)
                // A contact person behind the full name.
                || (same_form && !form.is_empty() && n.starts_with(&plain(own)))
                || ((form.is_empty() || same_form)
                    && one_slip(&words.concat(), &own_words.concat()))
        })
    }
}

/// The words of a person's name, of a Betrieb's or of both, without order, form of address and
/// academic title.
fn person_words(name: &str) -> std::collections::BTreeSet<String> {
    const BESIDE: [&str; 12] = [
        "inh",
        "inhaber",
        "inhaberin",
        "herr",
        "herrn",
        "frau",
        "firma",
        "dr",
        "prof",
        "med",
        "dipl",
        "ing",
    ];
    let (words, _) = name_words(name);
    words.into_iter().filter(|w| !BESIDE.contains(&w.as_str())).collect()
}

/// A single letter that begins one of the words.
fn initial(letter: &str, words: &[String]) -> bool {
    letter.chars().count() == 1 && words.iter().any(|x| x.starts_with(letter))
}

/// The words of a name in lower case without its Rechtsform, and the Rechtsform.
fn name_words(name: &str) -> (Vec<String>, Vec<String>) {
    const FORMS: [&str; 24] = [
        "gmbh",
        "ug",
        "haftungsbeschränkt",
        "ag",
        "kg",
        "ohg",
        "gbr",
        "egbr",
        "partg",
        "partgmbb",
        "mbb",
        "se",
        "eg",
        "ev",
        "kgaa",
        "ek",
        "ltd",
        "limited",
        "inc",
        "llc",
        "sarl",
        "sas",
        "srl",
        "bv",
    ];
    name.to_lowercase()
        .replace(['.', '(', ')'], "")
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty() && *w != "co" && *w != "u" && *w != "und")
        .map(str::to_string)
        .partition(|w| !FORMS.contains(&w.as_str()))
}

/// Equal up to one letter changed, left out, added or two swapped, in a word of five or more.
fn one_slip(a: &str, b: &str) -> bool {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    if a.len().min(b.len()) < 5 || a.len().abs_diff(b.len()) > 1 {
        return false;
    }
    let pre = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let (x, y) = (&a[pre..], &b[pre..]);
    let post = x.iter().rev().zip(y.iter().rev()).take_while(|(p, q)| p == q).count();
    match (&x[..x.len() - post], &y[..y.len() - post]) {
        (x, y) if x.len() <= 1 && y.len() <= 1 => true,
        ([p, q], [r, s]) => p == s && q == r,
        _ => false,
    }
}

/// Only a person "z. Hd." beside the own number (re-eingang-038): a contact, the company unnamed.
fn to_the_attention(name: &str) -> bool {
    let n: String = name.to_lowercase().split_whitespace().collect();
    ["z.hd.", "z.h.", "zhd.", "zuhänden", "attn"]
        .iter()
        .any(|p| n.starts_with(p))
}

/// The recipient of an incoming invoice, name and number together (same kb section, table "USt-IdNr.
/// des Empfängers auf der Rechnung"; catalog re-eingang-035).
pub fn recipient_finding(
    name: Option<&str>,
    address: Option<&str>,
    number: Option<&str>,
    own: &OwnSigns,
) -> EmpfaengerBefund {
    let name = name.map(str::trim).filter(|n| !n.is_empty());
    let number = own.number(number);
    if number == RecipientNumber::Foreign {
        return EmpfaengerBefund::ForeignNumber;
    }
    let Some(name) = name else {
        return EmpfaengerBefund::Passt;
    };
    let own_number = number == RecipientNumber::Own;
    match own.person_sign(name) {
        PersonSign::Full if own.own_address(address) => return EmpfaengerBefund::Passt,
        PersonSign::Full | PersonSign::Short if own_number => return EmpfaengerBefund::OwnNumber,
        PersonSign::Full => return EmpfaengerBefund::OwnNameOtherAddress,
        PersonSign::Short | PersonSign::Other if own_number && to_the_attention(name) => {
            return EmpfaengerBefund::OwnNumberOtherPerson;
        }
        PersonSign::Short | PersonSign::Other => return EmpfaengerBefund::AndererEmpfaenger,
        PersonSign::None => {}
    }
    let names: Vec<&str> = own.names.iter().map(String::as_str).collect();
    let by_name = empfaenger_befund(name, address, &names, own.address.as_deref());
    if by_name != EmpfaengerBefund::AndererEmpfaenger || !own_number {
        return by_name;
    }
    if own.named(name) {
        EmpfaengerBefund::OwnNumber
    } else if own.person(name) || to_the_attention(name) {
        EmpfaengerBefund::OwnNumberOtherPerson
    } else {
        EmpfaengerBefund::AndererEmpfaenger
    }
}

/// What the recipient on a Beleg decides (same section, table "Wann der Empfänger auf dem Beleg
/// rechtlich zählt"; catalog re-eingang-037).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecipientScope {
    /// A condition: German tax to deduct (Kennzahl 66) or a Bewirtung, above the small-amount limit.
    Invoice,
    /// No condition: at most "was it for us?".
    ForUs,
    /// German tax of an issuer who may sit abroad: who owes the tax is asked first.
    TaxCaseFirst,
}

/// `total`: the gross total in euro, none when no rate converts it (then no relief).
pub fn recipient_scope(
    f: &Felder,
    total: Option<Betrag>,
    limit: Betrag,
    kleinunternehmer: bool,
    abroad: bool,
) -> RecipientScope {
    let small = total.is_some_and(|t| t <= limit);
    let bewirtung = f.belegart.as_ref().is_some_and(|b| b.wert == Belegart::BewirtungBeleg)
        || f.zeilen
            .iter()
            .any(|z| z.kategorie.as_ref().is_some_and(|k| k.wert == "bewirtung"));
    if bewirtung && !small {
        RecipientScope::Invoice
    } else if !crate::supply_date::vorsteuer_possible(f, kleinunternehmer) {
        RecipientScope::ForUs
    } else if abroad {
        RecipientScope::TaxCaseFirst
    } else if small || f.belegart.as_ref().is_some_and(|b| b.wert == Belegart::Fahrausweis) {
        RecipientScope::ForUs
    } else {
        RecipientScope::Invoice
    }
}

/// Whether "was it for us?" is asked: another recipient is named and nothing shows the Mandant
/// (name, also inexact, brand, own number). The address alone is no sign; another address beside a
/// natural person's own name may be another person of that name.
pub fn for_us_open(name: Option<&str>, address: Option<&str>, number: Option<&str>, own: &OwnSigns) -> bool {
    let Some(name) = name.filter(|n| !n.trim().is_empty()) else {
        return false;
    };
    let sign = own.person_sign(name);
    let elsewhere =
        sign == PersonSign::Full && address.is_some_and(|a| !a.trim().is_empty()) && !own.own_address(address);
    // Of two Unternehmer the number may be the one's beside the name of the other.
    let number = own.number(number) == RecipientNumber::Own && (own.natural.len() < 2 || sign == PersonSign::None);
    (elsewhere || !own.shown_by(name)) && !number
}

/// What the recipient of a Beleg asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecipientAsk {
    /// Nothing: the Mandant is named, or the recipient decides nothing.
    Nothing,
    /// Who owes the tax is open: that question first, the recipient at the capture if it counts then.
    TaxCaseFirst,
    Ask(RecipientQuestion),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RecipientQuestion {
    /// "Was it for us?" instead of the question for the recipient of the invoice.
    pub for_us: bool,
    /// The Mandant's own number stands beside the other name.
    pub own_number: bool,
    pub proposal: Option<EmpfaengerAntwort>,
}

/// `recipient_scope` and the recipient together. A Beleg that names nobody is not asked about where
/// the recipient is no condition.
pub fn recipient_ask(
    f: &Felder,
    total: Option<Betrag>,
    limit: Betrag,
    kleinunternehmer: bool,
    abroad: bool,
    name: Option<&str>,
    own: &OwnSigns,
) -> RecipientAsk {
    let number = f.recipient_ust_idnr.as_ref().map(|n| n.wert.as_str());
    let own_number = own.number(number) == RecipientNumber::Own;
    let address = f.empfaenger_anschrift.as_ref().map(|a| a.wert.as_str());
    // Ordered from an address of the own mail domain: a sign of the Mandant (kb umsatzsteuer/
    // rechnungsanforderungen-vorsteuer.md; catalog re-eingang-037).
    if own.mail(f.order_email.as_ref().map(|m| m.wert.as_str()))
        && recipient_scope(f, total, limit, kleinunternehmer, abroad) == RecipientScope::ForUs
    {
        return RecipientAsk::Nothing;
    }
    match recipient_scope(f, total, limit, kleinunternehmer, abroad) {
        RecipientScope::TaxCaseFirst => RecipientAsk::TaxCaseFirst,
        RecipientScope::ForUs if for_us_open(name, address, number, own) => RecipientAsk::Ask(RecipientQuestion {
            for_us: true,
            own_number,
            proposal: None,
        }),
        RecipientScope::ForUs => RecipientAsk::Nothing,
        RecipientScope::Invoice => match recipient_finding(name, address, number, own) {
            b if b.asks() => RecipientAsk::Ask(RecipientQuestion {
                for_us: false,
                own_number,
                proposal: b.proposal(),
            }),
            _ => RecipientAsk::Nothing,
        },
    }
}

/// Opens the Rückfrage `empfaenger_weicht_ab` on a case.
pub(crate) async fn open_recipient_question(
    ctx: &mut Ctx,
    vorgang: Uuid,
    beleg: Option<Uuid>,
    name: Option<&str>,
    q: RecipientQuestion,
) -> Result<Uuid, Error> {
    let (mut de, mut en) = match name.map(str::trim).filter(|n| !n.is_empty()) {
        Some(w) if q.for_us => (
            format!("Der Beleg nennt „{w}“ als Empfänger. War es für uns?"),
            format!("The Beleg names \"{w}\" as recipient. Was it for us?"),
        ),
        Some(w) => (
            format!("Die Rechnung nennt „{w}“ als Empfänger, nicht dich. Was trifft zu?"),
            format!("The invoice names \"{w}\" as recipient, not you. Which applies?"),
        ),
        None => {
            let (en, de) = crate::reading::question_text(crate::reading::QuestionKind::OtherRecipient);
            (de.to_string(), en.to_string())
        }
    };
    if q.own_number && !q.for_us {
        de.push_str(" Als Nummer des Empfängers steht deine eigene auf der Rechnung.");
        en.push_str(" The number printed as the recipient's is your own.");
    }
    let codes: &[&str] = if q.for_us {
        &EmpfaengerAntwort::FOR_US_CODES
    } else {
        &EmpfaengerAntwort::CODES
    };
    crate::eingang::rueckfrage_anlegen(
        ctx,
        vorgang,
        EMPFAENGER_RUECKFRAGE,
        codes,
        serde_json::json!({
            "frage_de": de, "frage_en": en, "empfaenger": name, "beleg_id": beleg, "proposed": q.proposal,
        }),
    )
    .await
}

/// A read issuer number that is the Mandant's own although the issuer is somebody else is the
/// recipient's: it moves to `recipient_ust_idnr`. Nothing moves without an issuer
/// name, or while the Beleg names another recipient than the Mandant: that may be an own invoice.
/// Without any recipient the number is marked for a look.
pub fn own_number_is_recipients(f: &mut Felder, own: &OwnSigns) {
    let text = |x: &Option<crate::eingang::Feld<String>>| x.as_ref().map(|x| x.wert.trim().to_string());
    let issuer = text(&f.aussteller).filter(|x| !x.is_empty());
    if own.number(text(&f.issuer_ust_idnr).as_deref()) != RecipientNumber::Own
        || issuer.is_none_or(|i| {
            own.named(&i)
                || own.person_sign(&i) != PersonSign::None
                || crate::reading::plain(&i) == crate::reading::plain(&own.display_name)
        })
    {
        return;
    }
    let recipient = text(&f.empfaenger).filter(|x| !x.is_empty());
    let printed_twice = own.number(text(&f.recipient_ust_idnr).as_deref()) == RecipientNumber::Own;
    if !printed_twice && recipient.as_ref().is_some_and(|r| !own.shown_by(r)) {
        return;
    }
    let mut n = f.issuer_ust_idnr.take().expect("own number");
    if !printed_twice {
        if recipient.is_none() {
            n.zustand = crate::eingang::Zustand::BittePruefen;
        }
        f.recipient_ust_idnr = Some(n);
    }
}

/// The signs of the Mandant, as stored.
pub(crate) async fn own_signs(ctx: &mut Ctx) -> Result<OwnSigns, Error> {
    type Row = (
        String,
        serde_json::Value,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
        bool,
    );
    let (display_name, brands, ust_idnr, steuernummer, strasse, plz, ort, natural_person): Row = sqlx::query_as(
        "select anzeigename, brands, ust_idnr, steuernummer, strasse, plz, ort, mandantenart = 'natuerliche_person' from mandant where mandant_id = $1",
    )
    .bind(ctx.target.id())
    .fetch_one(ctx.db())
    .await?;
    let betriebe: Vec<(String, Option<String>)> =
        sqlx::query_as("select bezeichnung, steuernummer from betrieb order by bezeichnung")
            .fetch_all(ctx.db())
            .await?;
    let people: Vec<String> = sqlx::query_scalar(
        "select name from gesellschafter union select vorname || ' ' || nachname from person order by 1",
    )
    .fetch_all(ctx.db())
    .await?;
    let mut steuernummern: Vec<String> = steuernummer.into_iter().collect();
    let mut names = vec![];
    for (b, s) in betriebe {
        names.push(b);
        steuernummern.extend(s);
    }
    // The sender of the own invoices (invoice_details.set, invoice_details.set_sender_identity).
    let details: Vec<(Option<String>, Option<String>, Option<String>)> = sqlx::query_as(
        "select absender->>'ust_idnr', absender->>'steuernummer',
           nullif(concat_ws(' ', absender->>'street', absender->>'postal_code', absender->>'city'), '')
         from rechnungsangaben order by betrieb_id",
    )
    .fetch_all(ctx.db())
    .await?;
    let rows: Vec<(Uuid, String, String)> = sqlx::query_as(
        "select p.id, p.vorname || ' ' || p.nachname, b.bezeichnung from betrieb b join person p on p.id = b.person_id
         order by p.id, b.id",
    )
    .fetch_all(ctx.db())
    .await?;
    let mut owners: Vec<(Uuid, (String, Vec<String>))> = vec![];
    for (id, p, b) in rows {
        match owners.last_mut().filter(|x| x.0 == id) {
            Some(x) => x.1.1.push(b),
            None => owners.push((id, (p, vec![b]))),
        }
    }
    let persons: Vec<String> = sqlx::query_scalar("select vorname || ' ' || nachname from person order by 1")
        .fetch_all(ctx.db())
        .await?;
    Ok(OwnSigns::of(StoredSigns {
        display_name,
        brands: serde_json::from_value(brands).unwrap_or_default(),
        address: [strasse, plz, ort].into_iter().flatten().collect::<Vec<_>>().join(" "),
        ust_idnr,
        steuernummern,
        betriebe: names,
        people,
        natural_person,
        owners: owners.into_iter().map(|o| o.1).collect(),
        persons,
        details,
    }))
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
    let tag = pruef_tag(f, ctx.heute());
    let grenze = kleinbetrag_grenze(ctx, tag).await?;
    let fehlend: Vec<&str> = pruefen(f, brutto, grenze).fehlend().iter().map(|p| p.angabe).collect();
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
        "waiting_for_amended_invoice",
        &format!("Booked without Vorsteuer; the Beleg waits for the corrected invoice (missing: {fehlend}). When it arrives, record it with incoming_invoice.receive_amendment."),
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
    #[serde(rename = "period")]
    pub zeitraum: Option<String>,
    /// When that period is transmitted already: the corrected Voranmeldung or the Jahreserklärung.
    #[serde(rename = "next_step")]
    pub naechster_schritt: Option<String>,
}

/// `incoming_invoice.receive_amendment`.
pub struct BerichtigungEingegangen;

impl Command for BerichtigungEingegangen {
    const NAME: &'static str = "incoming_invoice.receive_amendment";
    const DESCRIPTION: &'static str = "The corrected invoice of a Beleg that waits for it arrived: Storno of the Buchung without Vorsteuer and a new Buchung with the Vorsteuer. It counts in the period of the Leistung and the original invoice when the original showed issuer, recipient, description, Entgelt and the separate tax (Abschnitt 15.2a Abs. 7 Satz 10 und 15 UStAE), otherwise from the day the correction arrived (Satz 17); a period transmitted already names the berichtigte Voranmeldung or the Jahreserklärung as the next step.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    const BOOKS_BELEGE: bool = true;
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
                    .next("Correct the Belegdaten with beleg_data.correct.")
                    .next_de("Belegdaten korrigieren"),
            );
        };
        let (erfassung, felder): (Option<serde_json::Value>, serde_json::Value) = sqlx::query_as(
            "select x.erfassung, (select felder from belegdaten where beleg_id = $2 order by erfasst_am desc, nr desc limit 1)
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
        let named = crate::reading::tip_recipient_corrected(ctx, p.beleg_id, p.berichtigung_beleg_id, p.zugang).await?;
        let zurueck = berichtigung_wirkt_zurueck(&f) && !named;
        if let Some(d) = p.belegdaten {
            let mut alt = crate::json(&e.belegdaten)?;
            if let (Some(a), serde_json::Value::Object(neu)) = (alt.as_object_mut(), crate::json(&d)?) {
                for (k, v) in neu {
                    let leer = v.is_null() || (k == "rows" && v.as_array().is_some_and(Vec::is_empty));
                    if !leer {
                        a.insert(k, v);
                    }
                }
            }
            e.belegdaten = serde_json::from_value(alt).map_err(crate::internal)?;
        }
        e.auf_berichtigung_warten = false;
        e.berichtigung_zugang = (!zurueck).then_some(p.zugang);
        // The corrected invoice passes the gate of its own reading (reading::flag_hold).
        if let Some(b) = p.berichtigung_beleg_id
            && let Some(halt) = crate::reading::flag_hold(ctx, b, crate::reading::Booking::Capture(&e), None).await?
        {
            return Err(halt);
        }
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
            let note = format!("Buchung {}", neu.nummer.unwrap_or_default());
            crate::eingang::close_own_case(ctx, b, neu.vorgang_id, &note).await?;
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

/// `invoice_check.get`: the check of the current Belegdaten of a Beleg.
pub struct Lesen;

impl Command for Lesen {
    const NAME: &'static str = "invoice_check.get";
    const DESCRIPTION: &'static str = "The check of the invoice requirements for the Vorsteuer (§ 14 Abs. 4 UStG, small-amount invoice § 33 UStDV) on the current Belegdaten of a Beleg: each requirement, met or missing.";
    const KIND: Kind = Kind::Query;
    type Payload = BelegPayload;
    type Output = Ergebnis;
    async fn handle(p: BelegPayload, ctx: &mut Ctx) -> Result<Ergebnis, Error> {
        if decuma_mandant::richtlinie::lohn_verborgen(ctx)
            .await?
            .contains_key(&p.beleg_id)
            || decuma_mandant::richtlinie::auszuege_verborgen(ctx)
                .await?
                .contains(&p.beleg_id)
        {
            return Err(crate::not_found("Beleg", "Diesen Beleg"));
        }
        let f: Option<serde_json::Value> = sqlx::query_scalar(
            "select felder from belegdaten where beleg_id = $1 order by erfasst_am desc, nr desc limit 1",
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
        let tag = pruef_tag(&f, ctx.heute());
        let grenze = kleinbetrag_grenze(ctx, tag).await?;
        Ok(pruefen(&f, brutto, grenze))
    }
}

/// The gross total of the Belegdaten ([`Felder::brutto_gesamt`]); lines that name only net amounts
/// count net.
pub fn brutto_der_felder(f: &Felder) -> Betrag {
    f.brutto_gesamt()
        .unwrap_or_else(|| f.zeilen.iter().filter_map(|z| z.netto.as_ref()).map(|n| n.wert).sum())
}

/// Belegarten that are no invoice: no Vorsteuer from them (§ 14 Abs. 1 Satz 1 UStG).
/// A document marked as a small-amount invoice above the limit: it needs every datum of § 14
/// Abs. 4 UStG (kb umsatzsteuer/rechnungsanforderungen-vorsteuer.md, "Kleinbetragsrechnung bis 250
/// Euro"; § 33 Satz 1 UStDV). The warning `small_amount_exceeded`.
pub fn kleinbetrag_ueberschritten(b: Option<Belegart>, brutto: Betrag, grenze: Betrag) -> Option<(String, String)> {
    (b == Some(Belegart::Kleinbetragsrechnung) && brutto > grenze).then(|| {
        (
            format!("The invoice totals {brutto} euro, above the {grenze} euro of a small-amount invoice (§ 33 Satz 1 UStDV); it needs every datum of § 14 Abs. 4 UStG."),
            format!(
                "Die Rechnung beträgt {}, mehr als die {} einer Kleinbetragsrechnung (§ 33 Satz 1 UStDV); sie braucht alle Angaben nach § 14 Abs. 4 UStG.",
                crate::DE.eur(brutto),
                crate::DE.eur(grenze)
            ),
        )
    })
}

pub fn keine_rechnung(b: Option<Belegart>) -> bool {
    // A Mahnung is no invoice under § 14 UStG (kb buchfuehrung/mahnung-und-verzug.md).
    matches!(
        b,
        Some(Belegart::Sonstiges | Belegart::Kontoauszug | Belegart::DunningNotice)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::eingang::{Feld, ZeileFelder, Zustand};

    const G: Betrag = Betrag::from_parts(25000, 0, 0, false, 2);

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

    /// api-run H6: the warning says the Vorsteuer is booked and names the fields to add.
    /// The Mandant's own number beside another issuer is the recipient's; an own
    /// invoice (its name, or made out to somebody else) keeps it.
    #[test]
    fn the_own_number_of_another_issuer_is_the_recipients() {
        use crate::eingang::{Feld, Zustand};
        let t = |x: &str| {
            Some(Feld {
                wert: x.to_string(),
                zustand: Zustand::Gelesen,
            })
        };
        let own = OwnSigns {
            names: vec!["Muster GmbH".into()],
            ust_idnr: Some("DE999999999".into()), // leakguard: allow
            ..Default::default()
        };
        let run = |issuer: &str, recipient: Option<&str>| {
            let mut f = Felder {
                aussteller: t(issuer),
                empfaenger: recipient.and_then(t),
                issuer_ust_idnr: t("DE 999999999"), // leakguard: allow
                ..Default::default()
            };
            own_number_is_recipients(&mut f, &own);
            (f.issuer_ust_idnr.is_some(), f.recipient_ust_idnr.map(|x| x.zustand))
        };
        assert_eq!(
            run("Beispiel Cloud Inc", Some("Muster GmbH")),
            (false, Some(Zustand::Gelesen))
        );
        assert_eq!(run("Beispiel Cloud Inc", None), (false, Some(Zustand::BittePruefen)));
        assert_eq!(run("Beispiel Cloud Inc", Some("Kunde AG")), (true, None));
        assert_eq!(run("Muster GmbH", Some("Kunde AG")), (true, None));
        assert!(own.named("Muster") && own.named("Mustre GmbH") && own.named("Muster GmbH, z. Hd. Erika Beispiel"));
        assert!(!own.named("Muster Vertriebs GmbH") && !own.named("Muster GmbH & Co. KG") && !own.named("Muster UG"));
    }

    /// A natural person as the Mandant (catalog re-eingang-045, -046 no. 3 to 6): the rows of the kb
    /// table, beside the own number, and what "was it for us?" asks on a small receipt.
    #[test]
    fn a_natural_person_is_named_by_the_full_name_only() {
        const N: &str = "DE999999999"; // leakguard: allow
        let stored = |natural: &[(&str, &str)], persons: &[&str]| StoredSigns {
            display_name: "Mia Muster".into(),
            betriebe: natural.iter().map(|x| x.1.to_string()).collect(),
            address: "Musterallee 3 12345 Musterstadt".into(),
            ust_idnr: Some(N.into()),
            people: persons.iter().map(|p| p.to_string()).collect(),
            natural_person: true,
            owners: natural
                .iter()
                .map(|(p, b)| (p.to_string(), vec![b.to_string()]))
                .collect(),
            persons: persons.iter().map(|p| p.to_string()).collect(),
            ..Default::default()
        };
        let own = |natural: &[(&str, &str)], persons: &[&str]| OwnSigns::of(stored(natural, persons));
        let asks = |name: &str, address: Option<&str>, own: &OwnSigns| {
            let b = recipient_finding(Some(name), address, None, own);
            let n = recipient_finding(Some(name), address, Some(N), own);
            (
                (b.asks(), b.proposal().is_some()),
                for_us_open(Some(name), address, None, own),
                n.asks(),
                own.name_only(name, None),
            )
        };
        const HERS: Option<&str> = Some("Musterallee 3, 12345 Musterstadt, Deutschland");
        const OTHER: Option<&str> = Some("Hauptstraße 9, 12345 Musterstadt");
        const CODE: Option<&str> = Some("Musterallee 3, 12345 Musterstadt, DE");
        let (no, proposed, ask) = ((false, false), (true, true), (true, false));
        let mia = own(&[("Mia Muster", "Übersetzungen")], &["Mia Muster", "Jan Muster"]);
        // (recipient asked, with a proposal), "was it for us?", asked beside the own number, name only
        for (name, address, expected) in [
            ("Mia Muster", HERS, (no, false, false, true)),
            ("Übersetzungen, Inh. Mia Muster", HERS, (no, false, false, false)),
            ("Frau Dr. Mia Muster", HERS, (no, false, false, true)),
            ("Mia Muster", OTHER, (proposed, true, false, true)),
            ("Mia Muster", None, (proposed, false, false, true)),
            ("Mia Muster, Übersetzungen", None, (proposed, false, false, false)),
            ("M. Muster", HERS, (ask, true, false, true)),
            ("Muster", HERS, (ask, true, false, true)),
            ("Mio Muster", HERS, (ask, true, true, true)),
            ("Jan Muster", HERS, (ask, true, true, true)),
            ("Mia Muster und Jan Muster", HERS, (ask, true, true, true)),
            ("Mia Muster, Fotografie", HERS, (ask, true, true, true)),
            ("Mia Muster GmbH", HERS, (ask, true, true, true)),
            // The Betrieb as stored keeps showing the Mandant.
            ("Übersetzungen", HERS, (no, false, false, false)),
            // An e-invoice ends the address with the country code.
            ("Mia Muster", CODE, (no, false, false, true)),
            ("Dipl.-Ing. Mia Muster", HERS, (no, false, false, true)),
            // Two persons stay a question beside the own number.
            ("Herr und Frau Muster", HERS, (ask, true, true, true)),
            ("Mia und M. Muster", HERS, (ask, true, true, true)),
            ("Mia u. Jan Muster", HERS, (ask, true, true, true)),
            ("Mia Muster & Co.", HERS, (ask, true, true, true)),
        ] {
            assert_eq!(asks(name, address, &mia), expected, "{name} {address:?}");
        }
        // A second person of the same name, or a second Unternehmer: the name does not say which.
        let twice = own(&[("Mia Muster", "Übersetzungen")], &["Mia Muster", "Mia Muster"]);
        let two = own(
            &[("Mia Muster", "Übersetzungen"), ("Jan Muster", "Fotografie")],
            &["Mia Muster", "Jan Muster"],
        );
        for (who, own) in [("twice", &twice), ("two", &two)] {
            assert_eq!(asks("Mia Muster", HERS, own), (ask, true, true, true), "{who}");
        }
        // The display name of the Mandant, or a Betrieb named only with the words of persons, shows
        // nothing (re-eingang-045 no. 5 and 7, -046): not booked by a program, asked as any such name.
        for name in ["Mia und Jan Muster", "Familie Muster", "M. Muster", "Muster"] {
            let mut s = stored(&[("Mia Muster", "Übersetzungen")], &["Mia Muster", "Jan Muster"]);
            s.display_name = name.into();
            let beside = !matches!(name, "M. Muster" | "Muster");
            assert_eq!(
                asks(name, HERS, &OwnSigns::of(s)),
                (ask, true, beside, true),
                "displayed {name}"
            );
            let of_the_name = own(&[("Mia Muster", name)], &["Mia Muster", "Jan Muster"]);
            let (recipient, _, _, name_only) = asks(name, HERS, &of_the_name);
            assert!(recipient == ask && name_only, "Betrieb {name}");
            assert!(of_the_name.name_only(&format!("Mia Muster, {name}"), None), "{name}");
        }
        let mut s = stored(&[("Mia Muster", "Übersetzungen")], &["Mia Muster"]);
        s.display_name = "Praxis Muster".into();
        let displayed = OwnSigns::of(s);
        assert_eq!(asks("Praxis Muster", HERS, &displayed), (ask, true, true, true));
        // A Betrieb in any order, with a word or the whole of the name in its own (the kb row "genau der
        // Name eines ihrer Betriebe, in jeder Reihenfolge"); one that joins two words itself.
        for (betrieb, printed) in [
            ("Mia Muster Grafikdesign", "Grafikdesign Mia Muster"),
            ("Muster Übersetzungen", "Muster Übersetzungen, Mia Muster"),
            ("Bild & Ton", "Bild & Ton, Inh. Mia Muster"),
        ] {
            let o = own(&[("Mia Muster", betrieb)], &["Mia Muster"]);
            assert_eq!(asks(printed, HERS, &o), (no, false, false, false), "{printed}");
        }
        // After a move the address of the master data is in force, not the one of the old invoice
        // details; without one in the master data the sender's counts (re-eingang-045 no. 10).
        let moved = |master: &str| {
            let mut s = stored(&[("Mia Muster", "Übersetzungen")], &["Mia Muster"]);
            s.address = master.into();
            s.details = vec![(None, None, Some("Hauptstraße 9 12345 Musterstadt".into()))];
            asks("Mia Muster", OTHER, &OwnSigns::of(s)).0
        };
        assert_eq!((moved("Musterallee 3 12345 Musterstadt"), moved("")), (proposed, no));
        // A Steuernummer two stored persons may share names neither.
        let number = |persons: &[&str]| {
            let mut s = stored(&[("Mia Muster", "Übersetzungen")], persons);
            s.steuernummern = vec!["12/345/67890".into()]; // leakguard: allow
            OwnSigns::of(s).number(Some("12/345/67890")) // leakguard: allow
        };
        assert_eq!(number(&["Mia Muster"]), RecipientNumber::Own);
        assert_eq!(number(&["Mia Muster", "Jan Muster"]), RecipientNumber::None);
        // Two Unternehmer: the number of the one beside the name of the other is asked about on a
        // receipt and books nothing without a person.
        assert!(for_us_open(Some("Jan Muster"), HERS, Some(N), &two) && two.name_only("Jan Muster", Some(N)));
        assert!(!for_us_open(Some("Fotografie"), HERS, Some(N), &two) && !two.name_only("Fotografie", Some(N)));
        // Only the own USt-IdNr. or the Betrieb beside the name is a sign of the business; a Betrieb
        // named like the person is none.
        assert!(!mia.name_only("Mia Muster", Some("DE 999 999 999"))); // leakguard: allow
        assert!(mia.name_only("Mia Muster", Some("12/345/67890"))); // leakguard: allow
        assert!(own(&[("Mia Muster", "Mia Muster")], &["Mia Muster"]).name_only("Mia Muster", None));
        // A company named after the same person asks as before.
        let company = OwnSigns {
            names: vec!["Erika Beispiel GmbH".into()],
            people: vec!["Erika Beispiel".into()],
            ..Default::default()
        };
        assert!(for_us_open(Some("Erika Beispiel"), None, None, &company));
        assert!(!company.name_only("Erika Beispiel", None));
    }

    /// One stored number, or the same in both places; two different ones leave the master data's, or
    /// none, and the other is like no number (catalog re-eingang-048).
    #[test]
    fn the_own_number_is_one() {
        let (a, b) = ("DE 999 999 999", "DE111111111"); // leakguard: allow
        let sees = |master: Option<&str>, details: &[&str], printed: &str| {
            let d: Vec<String> = details.iter().map(|x| x.to_string()).collect();
            let (ust_idnr, unclear_numbers) = own_ust_idnr(master.map(String::from), &d);
            OwnSigns {
                ust_idnr,
                unclear_numbers,
                ..Default::default()
            }
            .number(Some(printed))
        };
        use RecipientNumber as R;
        for (master, details, printed, expected) in [
            (None, &[a, "DE999999999"][..], a, R::Own), // leakguard: allow
            (Some(a), &[a], a, R::Own),
            (Some(a), &[b], a, R::Own),
            (Some(a), &[b], b, R::None),
            (Some(a), &[a], b, R::Foreign),
            (None, &[a, b], a, R::None),
            (Some(" "), &["", b], b, R::Own),
        ] {
            assert_eq!(
                sees(master, details, printed),
                expected,
                "{master:?} {details:?} {printed}"
            );
        }
    }

    #[test]
    fn warnung_sagt_was_gebucht_ist_und_welche_felder_fehlen() {
        let f = Felder {
            aussteller_anschrift: None,
            leistung: None,
            ..voll()
        };
        let (en, de) = warnung(&pruefen(&f, "119.00".parse().unwrap(), G)).unwrap();
        assert!(
            en.contains("Vorsteuer is booked")
                && en.contains("aussteller, aussteller_anschrift, leistung")
                && en.contains("beleg_data.correct"),
            "{en}"
        );
        assert!(de.contains("ist gebucht") && !de.contains("entscheidest du"), "{de}");
    }

    /// Catalog rechnungen/eingangsrechnung re-eingang-001, -002, -003, -004, -006.
    #[test]
    fn prueft_pflichtangaben_und_kleinbetrag() {
        let b1428: Betrag = "1428.00".parse().unwrap();
        assert!(pruefen(&voll(), b1428, G).fehlend().is_empty(), "re-eingang-001");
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
            let e = pruefen(&f, b1428, G);
            assert_eq!(
                e.fehlend().iter().map(|p| p.code).collect::<Vec<_>>(),
                [code],
                "re-eingang-002"
            );
        }
        let mut ohne_steuer = voll();
        ohne_steuer.zeilen[0].steuer = None;
        assert_eq!(
            pruefen(&ohne_steuer, b1428, G).fehlend()[0].norm,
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
        let e = pruefen(&bon, "250.00".parse().unwrap(), G);
        assert!(e.kleinbetrag && e.fehlend().is_empty(), "re-eingang-003");
        let e = pruefen(&bon, "250.01".parse().unwrap(), G);
        assert!(!e.kleinbetrag && e.fehlend().len() >= 4, "re-eingang-004");
        let ohne_satz = Felder {
            zeilen: vec![ZeileFelder {
                brutto: b("59.50"),
                ..Default::default()
            }],
            ..bon
        };
        assert_eq!(
            pruefen(&ohne_satz, "59.50".parse().unwrap(), G).fehlend()[0].code,
            "entgelt_und_steuer",
            "re-eingang-006"
        );
    }
}

/// One row of the section Ausgaben > Eingangsrechnungen.
#[derive(Serialize, schemars::JsonSchema)]
pub struct Eingangsrechnungszeile {
    /// Null for a Verbindlichkeit whose Beleg belongs to no Vorgang.
    #[serde(rename = "case_id")]
    pub vorgang_id: Option<Uuid>,
    pub beleg_id: Option<Uuid>,
    /// The state of the Vorgang.
    #[serde(rename = "state")]
    pub zustand: String,
    #[serde(rename = "supplier")]
    pub lieferant: Option<String>,
    pub rechnungsnummer: Option<String>,
    pub belegdatum: Option<chrono::NaiveDate>,
    pub brutto: Option<Betrag>,
    #[serde(rename = "currency", alias = "waehrung")]
    pub waehrung: String,
    /// offen, teilweise, bezahlt (also when booked straight on Bank, Kasse or a Gesellschafter), ohne_posten (not booked, or booked without a Posten and without a payment line).
    #[serde(rename = "payment")]
    pub zahlung: String,
    #[serde(rename = "remainder")]
    pub rest: Option<Betrag>,
    #[serde(rename = "open_item_id", alias = "posten_id")]
    pub posten_id: Option<Uuid>,
    /// ok, fehlgeschlagen, nicht_geprueft.
    #[serde(rename = "check")]
    pub pruefung: String,
    #[serde(rename = "question_open")]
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
    text: &["supplier", "rechnungsnummer"],
    datum: Some("belegdatum"),
    kategorien: &["state", "payment", "check"],
    sortierbar: &["belegdatum", "brutto"],
    csv: Some(&[
        "belegdatum",
        "supplier",
        "rechnungsnummer",
        "brutto",
        "currency",
        "payment",
        "remainder",
        "check",
        "state",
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

/// `incoming_invoice.list`: every Vorgang whose Beleg is an incoming invoice (Belegart rechnung or
/// kleinbetragsrechnung, or booked as an expense), with its payment state and the check; and every
/// Verbindlichkeit booked without Belegdaten, so the list holds what the Offene Posten count as
/// still to pay.
pub struct EingangsrechnungListe;

impl Command for EingangsrechnungListe {
    const NAME: &'static str = "incoming_invoice.list";
    const DESCRIPTION: &'static str = "The incoming invoices (section Ausgaben): Lieferant, amounts, payment state, the check of the invoice requirements and open questions per case; a Verbindlichkeit booked without Belegdaten is a row too (ohne_belegdaten), so the open rest of the rows is what the Offene Posten count as still to pay.";
    const KIND: Kind = Kind::Query;
    const COLUMNS: Option<&'static decuma_commands::liste::Spalten> = Some(&SPALTEN);
    type Payload = decuma_commands::liste::Listenabfrage;
    type Output = decuma_commands::liste::Liste<Eingangsrechnungszeile>;
    async fn handle(q: decuma_commands::liste::Listenabfrage, ctx: &mut Ctx) -> Result<Self::Output, Error> {
        crate::betrieb(ctx, None).await?;
        // Payroll Belege and Buchungen only with "Sieht Lohn".
        let verborgen = decuma_mandant::richtlinie::lohn_verborgen(ctx).await?;
        let rows: Vec<ZeileRow> = sqlx::query_as(
            "select v.id, b.id, v.zustand, d.felder,
               (select x.id from buchung x join buchung_beleg bb on bb.buchung_id = x.id
                where bb.beleg_id = b.id and x.storno_von is null and not exists (select 1 from buchung s where s.storno_von = x.id)
                order by x.nummer desc limit 1),
               exists(select 1 from rueckfrage r where r.vorgang_id = v.id and r.zustand = 'offen'),
             (select w.fehlend from berichtigung_erwartet w where w.beleg_id = b.id and w.zugang is null)
             from vorgang v join beleg b on b.vorgang_id = v.id
             left join lateral (select felder from belegdaten where beleg_id = b.id order by erfasst_am desc, nr desc limit 1) d on true
             where b.eigenbeleg is null and not b.id = any($1)",
        )
        .bind(
            verborgen
                .keys()
                .copied()
                .chain(decuma_mandant::richtlinie::auszuege_verborgen(ctx).await?)
                .collect::<Vec<Uuid>>(),
        )
        .fetch_all(ctx.db())
        .await?;
        let mut alle = crate::zahlung::alle(ctx, chrono::NaiveDate::MAX, None).await?;
        alle.retain(|p| !verborgen.contains_key(&p.buchung_id));
        // An invoice the Mandant wrote (a revenue Kategorie, or a Forderung) is no incoming one.
        let (_, kats) = crate::regeln::kategorien(ctx, ctx.heute()).await?;
        let erloes: std::collections::HashSet<String> = kats
            .into_iter()
            .filter(|k| k.richtung == "einnahme")
            .map(|k| k.schluessel)
            .collect();
        let gebucht: Vec<Uuid> = rows.iter().filter_map(|r| r.4).collect();
        let geld = crate::zahlung::geldseite(ctx, &gebucht).await?;
        // ponytail: today's limit for every row (250 euro for every supply since 2017); per row once
        // the limit changes again.
        let grenze = kleinbetrag_grenze(ctx, ctx.heute()).await?;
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
                Some(b) if pruefen(&f, b, grenze).fehlend().is_empty() => "ok",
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
