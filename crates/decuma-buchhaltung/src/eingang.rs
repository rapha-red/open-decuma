//! The Eingang: a stored file, the Einlieferung that turns files into a Beleg, Belegdaten per
//! reading, the Vorgang as the unit of work, duplicates by file and by content, the Rückfrage.

use std::collections::BTreeMap;

use base64::Engine;
use chrono::{DateTime, NaiveDate, Utc};
use decuma_belege::Ablage;
use decuma_belege::prepare::{Limits, Problem, Quality};
use decuma_commands::liste::{Liste, Listenabfrage, Spalten};
use decuma_commands::{BoxFuture, Code, Command, Ctx, Error, Freigabeklasse, Kind, Sprache};
use decuma_core::{Betrag, Uuid};
use decuma_ports::{Lesung, ReadError, Seite};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::erfassung::Erfassung;
use crate::journal::neuer_beleg;
use crate::{actor_json, betrieb, hat_betrieb, internal, json, not_found, sha256, validation};

// ---------- files ----------

/// What the Belegablage accepts (configuration `DECUMA_BELEG_TYPES`, `DECUMA_BELEG_MAX_MB`,
/// `DECUMA_BELEG_MAX_PAGES`), and the margin of the Kleinunternehmer warning in percent of the
/// limit (`DECUMA_KLEINUNTERNEHMER_WARNUNG`, default 90), and the limits of the quality gate of
/// pictures (`DECUMA_CAPTURE_LIMITS`, ADR 0053), and how often `beleg.read_again` may read one
/// Beleg whose readings end without fields (`DECUMA_READ_AGAIN_MAX`, default 5).
#[derive(Clone, Debug)]
pub struct Grenzen {
    pub typen: Vec<String>,
    pub max_bytes: usize,
    pub max_seiten: usize,
    pub ku_warnung_prozent: Betrag,
    pub quality: Limits,
    pub read_again_max: i64,
}

impl Default for Grenzen {
    fn default() -> Self {
        Self {
            typen: [
                "application/pdf",
                "image/jpeg",
                "image/png",
                "image/webp",
                "image/heic",
                "application/xml",
            ]
            .map(String::from)
            .to_vec(),
            max_bytes: 25 * 1024 * 1024,
            max_seiten: 20,
            ku_warnung_prozent: Betrag::from(90),
            quality: Limits::default(),
            read_again_max: 5,
        }
    }
}

impl Grenzen {
    pub fn from_env() -> Result<Self, String> {
        Self::from_vars(|k| std::env::var(k).ok().filter(|v| !v.is_empty()))
    }

    pub fn from_vars(var: impl Fn(&str) -> Option<String>) -> Result<Self, String> {
        let mut g = Self::default();
        if let Some(t) = var("DECUMA_BELEG_TYPES") {
            g.typen = t
                .split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
        }
        if let Some(mb) = var("DECUMA_BELEG_MAX_MB") {
            g.max_bytes = mb
                .parse::<usize>()
                .map_err(|_| format!("DECUMA_BELEG_MAX_MB: {mb:?} is no number"))?
                * 1024
                * 1024;
        }
        if let Some(n) = var("DECUMA_BELEG_MAX_PAGES") {
            g.max_seiten = n
                .parse()
                .map_err(|_| format!("DECUMA_BELEG_MAX_PAGES: {n:?} is no number"))?;
        }
        if let Some(l) = var("DECUMA_CAPTURE_LIMITS") {
            g.quality = Limits::parse(&l).map_err(|e| format!("DECUMA_CAPTURE_LIMITS: {e}"))?;
        }
        if let Some(n) = var("DECUMA_READ_AGAIN_MAX") {
            g.read_again_max = n
                .parse()
                .map_err(|_| format!("DECUMA_READ_AGAIN_MAX: {n:?} is no number"))?;
        }
        if let Some(p) = var("DECUMA_KLEINUNTERNEHMER_WARNUNG") {
            g.ku_warnung_prozent = p
                .parse::<Betrag>()
                .ok()
                .filter(|p| *p > Betrag::ZERO && *p <= Betrag::ONE_HUNDRED)
                .ok_or_else(|| format!("DECUMA_KLEINUNTERNEHMER_WARNUNG: {p:?} is no percent from 1 to 100"))?;
        }
        Ok(g)
    }

    /// Refuses a file of a type that is not accepted, whose content is not of the type it claims,
    /// or that is over the limit. Nothing is stored before this passes.
    pub fn pruefen(&self, medientyp: &str, bytes: &[u8]) -> Result<(), Error> {
        let typen = self.typen.join(", ");
        if !self.typen.iter().any(|t| t == medientyp) || !inhalt_passt(medientyp, bytes) {
            return Err(validation(
                format!("files of type {medientyp:?} are not accepted, or the content is not of that type; accepted: {typen}"),
                format!("Dateien vom Typ {medientyp:?} nehmen wir nicht an, oder der Inhalt passt nicht zum Typ; erlaubt: {typen}"),
            )
            .next(format!("Send a file of one of these types: {typen}."))
            .next_de(format!("Schick eine Datei eines dieser Typen: {typen}.")));
        }
        if bytes.len() > self.max_bytes {
            let mb = self.max_bytes / (1024 * 1024);
            return Err(validation(
                format!("the file has {} bytes; the limit is {mb} MB per file", bytes.len()),
                format!("Die Datei hat {} Bytes; erlaubt sind {mb} MB je Datei.", bytes.len()),
            )
            .next(format!(
                "Send a smaller file (at most {mb} MB), for example a scan with a lower resolution."
            ))
            .next_de(format!(
                "Schick eine kleinere Datei (höchstens {mb} MB), etwa einen Scan mit geringerer Auflösung."
            )));
        }
        Ok(())
    }
}

/// The content starts like a file of its claimed type. A configured type without a known
/// signature is taken as declared.
fn inhalt_passt(medientyp: &str, b: &[u8]) -> bool {
    match medientyp {
        "application/pdf" => b.starts_with(b"%PDF-"),
        // An E-Rechnung in XRechnung (Books 4): an XML document.
        "application/xml" => {
            let b = b.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(b);
            b.iter().find(|c| !c.is_ascii_whitespace()) == Some(&b'<')
        }
        "image/jpeg" => b.starts_with(&[0xFF, 0xD8, 0xFF]),
        "image/png" => b.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]),
        "image/webp" => b.len() > 12 && &b[..4] == b"RIFF" && &b[8..12] == b"WEBP",
        "image/heic" => {
            b.len() > 12
                && &b[4..8] == b"ftyp"
                && [b"heic", b"heix", b"hevc", b"hevx", b"mif1", b"msf1", b"heim", b"heis"]
                    .iter()
                    .any(|m| &b[8..12] == *m)
        }
        _ => true,
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[schemars(rename = "EingangDateiPayload")]
#[serde(deny_unknown_fields)]
pub struct DateiPayload {
    #[serde(rename = "media_type")]
    pub medientyp: String,
    /// The content, base64. Not written to the Command-Log.
    #[schemars(extend("contentEncoding" = "base64"))]
    #[serde(rename = "content")]
    pub inhalt: String,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Abgelegt {
    /// SHA-256 of the content, hex: the page reference of `beleg.deliver`.
    pub hash: String,
    #[serde(rename = "size")]
    pub groesse: usize,
    #[serde(rename = "media_type")]
    pub medientyp: String,
    /// SHA-256 of the prepared copy of a picture (deskewed, cropped, contrast), hex: what the
    /// reading port receives. The hash of the file itself when nothing is prepared.
    pub content_hash: String,
    /// The quality gate of a picture (JPEG, PNG, WebP); none for other files.
    pub quality: Option<Assessment>,
}

/// The verdict of the quality gate on a picture, under the installation's limits
/// (`file.quality_limits`).
#[derive(Serialize, schemars::JsonSchema)]
pub struct Assessment {
    pub accepted: bool,
    /// Why not, as a code.
    pub problem: Option<Problem>,
    /// Why not, one sentence.
    pub reason: Option<String>,
    pub measured: Quality,
}

fn assess(ctx: &Ctx, limits: &Limits, q: Quality) -> Assessment {
    let problem = limits.check(&q);
    Assessment {
        accepted: problem.is_none(),
        problem,
        reason: problem.map(|p| {
            let (en, de) = p.why();
            ctx.sprache.pick(en, de).to_string()
        }),
        measured: q,
    }
}

/// Stores one file unchanged in the Belegablage (the upload route `POST /v1/files` runs it).
pub struct DateiAblegen;

impl Command for DateiAblegen {
    const NAME: &'static str = "file.store";
    const DESCRIPTION: &'static str = "Upload a file (hochladen): a Beleg, receipt or invoice as PDF, picture (JPEG, PNG, WebP, HEIC) or E-Rechnung (XML, media_type application/xml), content base64. Stored unchanged in the Belegablage; returns its SHA-256 hash. Step 1 of 2: then put it into the inbox with beleg.deliver (pages: [hash]), which reads it. A picture is also prepared (deskewed, cropped, contrast) and checked against the quality limits: content_hash and quality.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    const SECRET: &'static [&'static str] = &["content"];
    type Payload = DateiPayload;
    type Output = Abgelegt;
    async fn handle(p: DateiPayload, ctx: &mut Ctx) -> Result<Abgelegt, Error> {
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(p.inhalt.as_bytes())
            .map_err(|_| validation("inhalt is not base64", "inhalt ist kein base64."))?;
        let grenzen = ctx.services.get::<Grenzen>().map(|g| (*g).clone()).unwrap_or_default();
        grenzen.pruefen(&p.medientyp, &bytes)?;
        let groesse = bytes.len();
        let ablage = ctx.services.get::<Ablage>()?;
        let (hash, prepared) = ablage.store_page(ctx, bytes, &p.medientyp).await?;
        let content_hash = hex::encode(prepared.as_ref().and_then(|(h, _)| *h).unwrap_or(hash));
        Ok(Abgelegt {
            hash: hex::encode(hash),
            groesse,
            medientyp: p.medientyp,
            content_hash,
            quality: prepared.map(|(_, q)| assess(ctx, &grenzen.quality, q)),
        })
    }
}

/// Query: the limits of the quality gate of pictures, for a capture screen's hints.
pub struct QualityLimits;

impl Command for QualityLimits {
    const NAME: &'static str = "file.quality_limits";
    const DESCRIPTION: &'static str = "The limits of the quality gate a picture must meet before it is read (sharpness, brightness, glare, resolution, frame fill), as configured by DECUMA_CAPTURE_LIMITS.";
    const KIND: Kind = Kind::Query;
    type Payload = Leer;
    type Output = Limits;
    async fn handle(_: Leer, ctx: &mut Ctx) -> Result<Limits, Error> {
        Ok(ctx
            .services
            .get::<Grenzen>()
            .map(|g| g.quality.clone())
            .unwrap_or_default())
    }
}

// ---------- Belegdaten ----------

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Zustand {
    Gelesen,
    BittePruefen,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[schemars(rename = "Belegfeld{T}")]
#[serde(deny_unknown_fields)]
pub struct Feld<T> {
    pub wert: T,
    pub zustand: Zustand,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Belegart {
    Rechnung,
    Kleinbetragsrechnung,
    Fahrausweis,
    Vertrag,
    Sonstiges,
    Eigenbeleg,
    // Internal: Books 2
    /// A bank statement file or an API delivery of Bankumsätze.
    Kontoauszug,
    // The kinds of a household's Belege (Privat 1); `sonstiges` holds the further ones.
    Lohnsteuerbescheinigung,
    /// Bescheinigungen der Versicherungen.
    Versicherungsbescheinigung,
    /// Zuwendungsbestätigung.
    Spendenquittung,
    /// Handwerkerrechnungen and haushaltsnahe Dienstleistungen.
    Handwerkerrechnung,
    /// The documents of a Mietobjekt.
    Mietunterlage,
    /// Rentenbezugsmitteilung and the other documents of a Rente.
    Rentenbescheinigung,
    /// The Gewinnermittlung and the Bescheide of a Betrieb.
    Betriebsunterlage,
    /// A credit note: the correction of a received invoice or a self-billing Gutschrift of § 14
    /// Abs. 2 Satz 5 UStG; held for the person, nothing proposed to book.
    CreditNote,
    /// A Mahnung: no invoice under § 14 UStG, no new claim; nothing is proposed to book.
    DunningNotice,
    /// The receipt of a Bewirtung (a restaurant bill); proposed like an invoice.
    BewirtungBeleg,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ZeileFelder {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kategorie: Option<Feld<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub netto: Option<Feld<Betrag>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steuersatz: Option<Feld<Betrag>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steuer: Option<Feld<Betrag>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub brutto: Option<Feld<Betrag>>,
    /// The line's own day of the supply, when it differs from the Beleg's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub leistungsdatum: Option<Feld<NaiveDate>>,
    /// The line's own period of the supply, where the Beleg states an amount of its own for it
    /// (usage of the past month, the next month's base fee). Several periods under one total are
    /// not split: leave them out and ask (`missing_supply_date`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supply_from: Option<Feld<NaiveDate>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supply_to: Option<Feld<NaiveDate>>,
}

/// One itemised position of a Beleg as printed (a restaurant bill: each dish and drink), read beside
/// the lines per rate; it books nothing itself, the checks read it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PositionFelder {
    pub text: Feld<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steuersatz: Option<Feld<Betrag>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub brutto: Option<Feld<Betrag>>,
    /// A person's statement in a correction (beleg_data.correct): true when the position is a drink
    /// or anything but a dish, false when it is a dish. It decides over the recognition by name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drink: Option<bool>,
}

/// The fields of one Belegdaten record; a field that is absent was not read.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Felder {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub belegart: Option<Feld<Belegart>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aussteller: Option<Feld<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub belegdatum: Option<Feld<NaiveDate>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub leistungsdatum: Option<Feld<NaiveDate>>,
    /// The period the Beleg prints for the supply (first day and last day, on any page or annex): the
    /// reading sets the Leistungsdatum to the last day. Not a planned period, and not the month that
    /// is only the subject of the work.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supply_from: Option<Feld<NaiveDate>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supply_to: Option<Feld<NaiveDate>>,
    /// The time of the supply as the Beleg names it when it names only the calendar month
    /// (`YYYY-MM`, § 31 Abs. 4 UStDV); the reading sets the period to its first and last day, the
    /// Leistungsdatum to the last one and `supply_precision` to `month`. `--MM` when the Beleg names
    /// its year nowhere for this supply: then it is asked. Not the month a payment was received.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supply_period: Option<Feld<String>>,
    /// Whether the Beleg prints the month or the days of the supply. Absent beside a period of exactly
    /// one calendar month: not known which (an E-Rechnung, BT-73 and BT-74).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supply_precision: Option<Feld<crate::supply_date::SupplyPrecision>>,
    /// The time of the supply in the words of the Beleg.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supply_text: Option<Feld<String>>,
    /// A person's answer where the Beleg names only the month: the supply covers the whole month (true),
    /// or was made on one day, the Leistungsdatum (false). Never read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub whole_month: Option<Feld<bool>>,
    /// The Beleg bills before the supply (Anzahlungsrechnung, Vorausrechnung): the period it names is
    /// the planned one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub advance_invoice: Option<Feld<bool>>,
    /// The Beleg states that the day of the supply is the invoice date ("Leistungsdatum entspricht
    /// Rechnungsdatum"); on an invoice that is no E-Rechnung the reading sets the Leistungsdatum to
    /// the Belegdatum.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supply_date_as_invoice_date: Option<Feld<bool>>,
    /// The Beleg buys credit that is taxed with the purchase: `leistungsdatum` is the day it was
    /// credited (absent: known only to lie in the month of the invoice); the period is the one of that
    /// month.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prepaid_credit: Option<Feld<bool>>,
    /// The time of the supply comes from an earlier answer for the issuer: its question_id
    /// (issuer_answer.list), not from the Beleg.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issuer_answer: Option<Feld<Uuid>>,
    /// The units of the positions, each once: the codes of an E-Rechnung (BT-130), else as printed
    /// (Stunde, Tag, Woche, Monat, Jahr, kWh).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub units: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rechnungsnummer: Option<Feld<String>>,
    /// The number of the invoice a credit note or correction refers to (E-Rechnung BT-25).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub corrects_invoice_number: Option<Feld<String>>,
    /// The type code of an E-Rechnung (BT-3): 380 invoice, 381 credit note, 384 corrected
    /// invoice, 389 self-billed invoice.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub invoice_type_code: Option<Feld<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub brutto: Option<Feld<Betrag>>,
    /// ISO 4217 code of the amounts; absent is EUR.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waehrung: Option<Feld<String>>,
    /// The total tax in euro an E-Rechnung in another currency states beside it (BT-111 with BT-6 EUR).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tax_total_euro: Option<Feld<Betrag>>,
    /// full address of the issuer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aussteller_anschrift: Option<Feld<String>>,
    /// The state of the issuer's printed address, ISO 3166-1 alpha-2 (`DE`, `IE`, `US`); absent when
    /// the Beleg prints none. Never taken from the language, the currency or the number.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issuer_country: Option<Feld<String>>,
    /// The Beleg prints the note that the recipient owes the tax ("Steuerschuldnerschaft des
    /// Leistungsempfängers", "Reverse charge", § 14a Abs. 5 Satz 1 UStG).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reverse_charge_note: Option<Feld<bool>>,
    /// the issuer's Steuernummer (a USt-IdNr. read here moves to `issuer_ust_idnr`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aussteller_steuernummer: Option<Feld<String>>,
    /// the issuer's USt-IdNr. (§ 27a UStG), normalised.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issuer_ust_idnr: Option<Feld<String>>,
    /// The number the Beleg prints as the recipient's: its USt-IdNr. (E-Rechnung BT-48, recipient
    /// block) or its Steuernummer; never the issuer's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recipient_ust_idnr: Option<Feld<String>>,
    /// the recipient's name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub empfaenger: Option<Feld<String>>,
    /// the recipient's address.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub empfaenger_anschrift: Option<Feld<String>>,
    /// quantity and kind of the goods, or extent and kind of the service.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub leistung: Option<Feld<String>>,
    /// The agreed cash discount.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skonto: Option<Feld<crate::skonto::Skonto>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub zeilen: Vec<ZeileFelder>,
    /// The itemised positions as printed, when the reader gives them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub positions: Vec<PositionFelder>,
    /// Several sections on one Beleg that states one total for them (usage in arrears and the next
    /// month's base fee): their periods, in order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub supply_sections: Vec<SupplySection>,
    /// The day the goods were sent, as printed ("Versandt am"), and what that day means.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dispatched_on: Option<Feld<NaiveDate>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dispatch: Option<Feld<Dispatch>>,
    /// The mail address the order came from, as printed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub order_email: Option<Feld<String>>,
    /// A tip for the staff outside the tax lines; `brutto` is the total without it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tip: Option<Feld<Betrag>>,
    /// Where the tip is named: printed on the bill, receipted by the staff, or on the card slip.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tip_evidence: Option<Feld<TipEvidence>>,
    /// The amount charged by the card slip.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub amount_charged: Option<Feld<Betrag>>,
    /// A service charge the restaurant adds, per rate (its amounts are part of `zeilen` too).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub service_charge: Vec<ZeileFelder>,
    /// Occasion and participants of a Bewirtung as written on the bill (participants by comma).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub occasion: Option<Feld<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub participants: Option<Feld<String>>,
    // Internal: Privat 1
    /// A Lohnsteuerbescheinigung: the amounts by their number on the printout ("3", "4", "22a",
    /// ...).
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub lohnsteuerbescheinigung: std::collections::BTreeMap<String, Feld<Betrag>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SupplySection {
    #[serde(rename = "first_day")]
    pub from: NaiveDate,
    #[serde(rename = "last_day")]
    pub to: NaiveDate,
}

/// What a printed dispatch day is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Dispatch {
    /// Goods sent on that day, delivered by the dispatch (§ 3 Abs. 6 UStG).
    Goods,
    /// Expected or latest dispatch.
    Planned,
    /// The document was sent, or a service.
    Document,
    /// Goods with installation or assembly, or on approval.
    Installation,
    /// The date of a delivery note alone.
    DeliveryNote,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TipEvidence {
    Printed,
    Receipted,
    CardSlip,
}

impl Felder {
    /// Some field still needs a look ("bitte prüfen").
    pub fn zu_pruefen(&self) -> bool {
        let z = |f: Option<Zustand>| f == Some(Zustand::BittePruefen);
        z(self.belegart.as_ref().map(|f| f.zustand))
            || z(self.aussteller.as_ref().map(|f| f.zustand))
            || z(self.belegdatum.as_ref().map(|f| f.zustand))
            || z(self.leistungsdatum.as_ref().map(|f| f.zustand))
            || z(self.rechnungsnummer.as_ref().map(|f| f.zustand))
            || z(self.brutto.as_ref().map(|f| f.zustand))
            || z(self.recipient_ust_idnr.as_ref().map(|f| f.zustand))
            || z(self.tip.as_ref().map(|f| f.zustand))
            || z(self.occasion.as_ref().map(|f| f.zustand))
            || z(self.participants.as_ref().map(|f| f.zustand))
            || self
                .lohnsteuerbescheinigung
                .values()
                .any(|f| f.zustand == Zustand::BittePruefen)
            || self.zeilen.iter().any(|l| {
                [&l.netto, &l.steuersatz, &l.steuer, &l.brutto]
                    .iter()
                    .any(|f| z(f.as_ref().map(|f| f.zustand)))
                    || z(l.kategorie.as_ref().map(|f| f.zustand))
            })
    }
}

/// One record of Belegdaten.
#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct Belegdaten {
    pub id: Uuid,
    pub beleg_id: Uuid,
    /// person, port or struktur.
    pub quelle: String,
    #[serde(rename = "recorded_by")]
    pub erfasst_von: Value,
    #[serde(rename = "recorded_at")]
    pub erfasst_am: DateTime<Utc>,
    #[serde(rename = "rationale")]
    pub begruendung: Option<String>,
    /// The record this one corrects.
    #[serde(rename = "replaced")]
    pub ersetzt: Option<Uuid>,
    pub felder: Felder,
    /// Where each value of `felder` came from (`aussteller`, `zeilen.0.netto`, ...): the oldest
    /// record of the unbroken run that holds the same value. A value a person kept as it was read
    /// keeps the reading as its origin; only a value the person changed or added is theirs.
    pub origin: BTreeMap<String, FieldOrigin>,
}

/// The record a value of the Belegdaten first appeared in.
#[derive(Clone, Debug, PartialEq, Serialize, schemars::JsonSchema)]
pub struct FieldOrigin {
    /// person, port or struktur.
    pub source: String,
    pub entered_by: Value,
    pub entered_at: DateTime<Utc>,
}

/// The values of a record by path (`aussteller`, `zeilen.0.netto`), amounts compared as numbers.
fn werte(f: &Felder) -> BTreeMap<String, Value> {
    let mut w = BTreeMap::new();
    let wert = |v: &Value| {
        let x = &v["wert"];
        match x.as_str().and_then(|t| t.parse::<Betrag>().ok()) {
            Some(b) => json!(b.normalize().to_string()),
            None => x.clone(),
        }
    };
    let Ok(Value::Object(o)) = serde_json::to_value(f) else {
        return w;
    };
    for (k, v) in o {
        match v {
            Value::Array(zeilen) => {
                for (i, z) in zeilen.iter().enumerate() {
                    for (n, x) in z.as_object().into_iter().flatten() {
                        w.insert(format!("{k}.{i}.{n}"), wert(x));
                    }
                }
            }
            Value::Object(m) if !m.contains_key("wert") => {
                for (n, x) in m {
                    w.insert(format!("{k}.{n}"), wert(&x));
                }
            }
            v => {
                w.insert(k, wert(&v));
            }
        }
    }
    w
}

/// The origin of every value of each record (newest first, as `verlauf` lists them).
fn herkunft_setzen(liste: &mut [Belegdaten]) {
    let alle: Vec<BTreeMap<String, Value>> = liste.iter().map(|d| werte(&d.felder)).collect();
    for i in 0..liste.len() {
        let mut origin = BTreeMap::new();
        for (k, v) in &alle[i] {
            let mut j = i;
            while alle.get(j + 1).is_some_and(|w| w.get(k) == Some(v)) {
                j += 1;
            }
            let d = &liste[j];
            origin.insert(
                k.clone(),
                FieldOrigin {
                    source: d.quelle.clone(),
                    entered_by: d.erfasst_von.clone(),
                    entered_at: d.erfasst_am,
                },
            );
        }
        liste[i].origin = origin;
    }
}

type BelegdatenRow = (
    Uuid,
    Uuid,
    String,
    Value,
    DateTime<Utc>,
    Option<String>,
    Option<Uuid>,
    Value,
);

/// Every record of a Beleg, newest first.
pub(crate) async fn verlauf(ctx: &mut Ctx, beleg: Uuid) -> Result<Vec<Belegdaten>, Error> {
    let rows: Vec<BelegdatenRow> = sqlx::query_as(
        "select id, beleg_id, quelle, actor, erfasst_am, begruendung, ersetzt, felder from belegdaten
         where beleg_id = $1 order by erfasst_am desc, nr desc",
    )
    .bind(beleg)
    .fetch_all(ctx.db())
    .await?;
    rows.into_iter()
        .map(
            |(id, beleg_id, quelle, erfasst_von, erfasst_am, begruendung, ersetzt, felder)| {
                Ok(Belegdaten {
                    id,
                    beleg_id,
                    quelle,
                    erfasst_von,
                    erfasst_am,
                    begruendung,
                    ersetzt,
                    felder: serde_json::from_value(felder).map_err(internal)?,
                    origin: BTreeMap::new(),
                })
            },
        )
        .collect::<Result<Vec<_>, Error>>()
        .map(|mut l| {
            herkunft_setzen(&mut l);
            l
        })
}

/// Writes a Belegdaten record naming the one it follows.
pub(crate) async fn belegdaten_schreiben(
    ctx: &mut Ctx,
    beleg: Uuid,
    quelle: &str,
    felder: &Felder,
    begruendung: Option<&str>,
) -> Result<Uuid, Error> {
    let vorher: Option<Uuid> =
        sqlx::query_scalar("select id from belegdaten where beleg_id = $1 order by erfasst_am desc, nr desc limit 1")
            .bind(beleg)
            .fetch_optional(ctx.db())
            .await?;
    let id = Uuid::new_v4();
    // Records of one Command share its time; the order of ids is random, so each later record of
    // the same instant gets a microsecond more.
    let at: DateTime<Utc> = sqlx::query_scalar(
        "select greatest($2::timestamptz, coalesce((select max(erfasst_am) from belegdaten where beleg_id = $1) + interval '1 microsecond', $2))",
    )
    .bind(beleg)
    .bind(ctx.now)
    .fetch_one(ctx.db())
    .await?;
    sqlx::query(
        "insert into belegdaten (mandant_id, id, beleg_id, quelle, actor, erfasst_am, felder, begruendung, ersetzt)
         values ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
    )
    .bind(ctx.target.id())
    .bind(id)
    .bind(beleg)
    .bind(quelle)
    .bind(actor_json(ctx)?)
    .bind(at)
    .bind(json(felder)?)
    .bind(begruendung)
    .bind(vorher)
    .execute(ctx.db())
    .await?;
    Ok(id)
}

/// Another Beleg with the same issuer, invoice number, date and gross amount (a duplicate by
/// content). Never refused, never merged: it becomes the Rückfrage "Ist das derselbe Beleg?".
pub(crate) async fn inhaltsdublette(ctx: &mut Ctx, beleg: Uuid, f: &Felder) -> Result<Option<Uuid>, Error> {
    let (Some(a), Some(n), Some(d), Some(b)) = (&f.aussteller, &f.rechnungsnummer, &f.belegdatum, &f.brutto) else {
        return Ok(None);
    };
    Ok(sqlx::query_scalar(
        "select b.id from beleg b
         join lateral (select felder from belegdaten d where d.beleg_id = b.id order by erfasst_am desc, nr desc limit 1) d on true
         where b.id <> $1 and lower(d.felder->'aussteller'->>'wert') = lower($2)
           and d.felder->'rechnungsnummer'->>'wert' = $3 and d.felder->'belegdatum'->>'wert' = $4
           and (d.felder->'brutto'->>'wert')::numeric = $5
         order by b.nummer limit 1",
    )
    .bind(beleg)
    .bind(a.wert.trim())
    .bind(n.wert.trim())
    .bind(d.wert.to_string())
    .bind(b.wert)
    .fetch_optional(ctx.db())
    .await?)
}

/// Opens a Rückfrage of Books 2 on a Vorgang; `bezug` carries its question (`frage_de`,
/// `frage_en`), the line for the Eingang (`zeile`, `betrag`) and what it is about.
pub async fn rueckfrage_anlegen(
    ctx: &mut Ctx,
    vorgang: Uuid,
    art: &str,
    antworten: &[&str],
    bezug: Value,
) -> Result<Uuid, Error> {
    let id = Uuid::new_v4();
    sqlx::query(
        "insert into rueckfrage (mandant_id, id, vorgang_id, art, antworten, zustand, erstellt_am, bezug)
         values ($1, $2, $3, $4, $5, 'offen', $6, $7)",
    )
    .bind(ctx.target.id())
    .bind(id)
    .bind(vorgang)
    .bind(art)
    .bind(json!(antworten))
    .bind(ctx.now)
    .bind(bezug)
    .execute(ctx.db())
    .await?;
    zustand_setzen(ctx, vorgang, "rueckfrage").await?;
    ctx.emit(
        "question.opened",
        json!({ "rueckfrage_id": id, "vorgang_id": vorgang, "art": art }),
    );
    Ok(id)
}

/// Opens the Rückfrage "Ist das derselbe Beleg?" on a Vorgang.
pub(crate) async fn rueckfrage_dublette(ctx: &mut Ctx, vorgang: Uuid, andere: Uuid) -> Result<Uuid, Error> {
    let id = Uuid::new_v4();
    sqlx::query(
        "insert into rueckfrage (mandant_id, id, vorgang_id, art, antworten, andere_beleg_id, zustand, erstellt_am)
         values ($1, $2, $3, 'dublette_inhalt', $4, $5, 'offen', $6)",
    )
    .bind(ctx.target.id())
    .bind(id)
    .bind(vorgang)
    .bind(json!(["derselbe", "nicht_derselbe"]))
    .bind(andere)
    .bind(ctx.now)
    .execute(ctx.db())
    .await?;
    zustand_setzen(ctx, vorgang, "rueckfrage").await?;
    ctx.emit(
        "question.opened",
        json!({ "rueckfrage_id": id, "vorgang_id": vorgang, "art": "dublette_inhalt" }),
    );
    Ok(id)
}

pub(crate) async fn zustand_setzen(ctx: &mut Ctx, vorgang: Uuid, zustand: &str) -> Result<(), Error> {
    sqlx::query("update vorgang set zustand = $2, geaendert_am = $3 where id = $1")
        .bind(vorgang)
        .bind(zustand)
        .bind(ctx.now)
        .execute(ctx.db())
        .await?;
    Ok(())
}

/// Marks a Vorgang gebucht and remembers its state before, for "Rückgängig"; the open questions
/// the booking answered are withdrawn ([`settle_questions`]), whichever way it was booked.
pub async fn als_gebucht(ctx: &mut Ctx, vorgang: Uuid) -> Result<(), Error> {
    mark_booked(ctx, vorgang).await?;
    settle_questions(ctx, vorgang, false).await
}

pub(crate) async fn mark_booked(ctx: &mut Ctx, vorgang: Uuid) -> Result<(), Error> {
    let actor = actor_json(ctx)?;
    let n = sqlx::query(
        "update vorgang set vorher = zustand, zustand = 'gebucht', gebucht_von = $2, gebucht_am = $3, geaendert_am = $3
         where id = $1 and zustand not in ('gebucht', 'erledigt_ohne_buchung')",
    )
    .bind(vorgang)
    .bind(actor)
    .bind(ctx.now)
    .execute(ctx.db())
    .await?
    .rows_affected();
    if n == 0 {
        return Err(Error::new(Code::Conflict, "this Vorgang is booked or closed already")
            .de("Dieser Vorgang ist schon gebucht oder erledigt.")
            .next("Correct the Buchung with buchung.correct instead.")
            .next_de("Korrigiere stattdessen die Buchung."));
    }
    Ok(())
}

/// The open questions of a case just booked: those the booking answered are withdrawn, any
/// other stays open and is named. `recipient_decided`: the capture checked the recipient itself.
pub(crate) async fn settle_questions(ctx: &mut Ctx, vorgang: Uuid, recipient_decided: bool) -> Result<(), Error> {
    let by_person = crate::reading::by_person(ctx);
    let settled = settle(ctx, vorgang, recipient_decided, by_person, Some("booking")).await?;
    let mut open: Vec<&str> = settled
        .iter()
        .filter(|q| !q.withdrawn)
        .map(|q| q.kind.as_str())
        .collect();
    open.dedup();
    if !open.is_empty() {
        let open = open.join(", ");
        ctx.warn(
            "open_questions_on_booked_case",
            &format!("The case is booked; these questions stay open: {open}. Answer or withdraw them (question.answer, question.withdraw)."),
            &format!("Der Vorgang ist gebucht; diese Fragen bleiben offen: {open}. Beantworte sie oder zieh sie zurück."),
        );
    }
    Ok(())
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct SettledQuestion {
    pub question_id: Uuid,
    pub case_id: Uuid,
    pub kind: String,
    /// The kind of a question of the reading (`missing_supply_date`, `tax_amount`, ...).
    pub reading_kind: Option<String>,
    /// Withdrawn: the booking answered it; otherwise it stays open.
    pub withdrawn: bool,
}

/// The marks a withdrawal by a booking leaves on its question (`bezug`): the Buchung that answered
/// it, so that its Storno opens it again ([`reopen_settled`]), and the way (`booking`, `repair`).
pub const WITHDRAWN_BY_BUCHUNG: &str = "withdrawn_by_buchung";
pub const WITHDRAWN_BY: &str = "withdrawn_by";

/// Which open questions, asked before the booking of a booked case, the booking answered; these
/// are withdrawn and marked with the Buchung. Answered: the Kategorie (by the Konto booked), a
/// value of the reading the booking states (not a date read two ways unless a person booked,
/// `by_person`), the asset question when a person booked. The question on the recipient only when
/// the capture checked the recipient (`recipient_decided`: answered, or nothing left to ask): a
/// booking answers it never, with or without Vorsteuer. Whether the supply was for the business
/// stays the condition in every case and decides the Aufwand even without Vorsteuer; a Bewirtung
/// above 250 euro needs the recipient also without Vorsteuer; under § 13b UStG "War es für uns?"
/// stays open until answered (kb umsatzsteuer/rechnungsanforderungen-vorsteuer.md, "Falscher oder
/// ungenauer Rechnungsempfänger": rows "keine deutsche Vorsteuer möglich" and "Bewirtung über 250
/// Euro", the list below them, the answers "nicht für uns" and "für uns, Rechnung auf andere").
async fn settle(
    ctx: &mut Ctx,
    vorgang: Uuid,
    recipient_decided: bool,
    by_person: bool,
    apply: Option<&str>,
) -> Result<Vec<SettledQuestion>, Error> {
    use crate::reading::QuestionKind as Q;
    let answered: Vec<String> = [
        Q::SupplyDate,
        Q::TaxAmount,
        Q::Category,
        Q::MissingSupplyDate,
        Q::DocumentKind,
        Q::IssueDate,
    ]
    .iter()
    .filter_map(|q| json!(q).as_str().map(String::from))
    .collect();
    // A NULL (a question without `bezug` or without a reading kind) is no answer.
    const Q: &str = "select r.id, r.art, r.bezug->>'question_kind' as reading_kind,
                  coalesce(r.art = 'kategorie_waehlen' or (r.art = $3 and $9) or (r.art = $6 and $7)
                  or (r.art = $4 and r.bezug->>'question_kind' = any($5) and (not r.bezug ? $8 or $7)), false) as answered
             from rueckfrage r join vorgang v on v.id = r.vorgang_id
            where r.vorgang_id = $1 and r.zustand = 'offen' and r.erstellt_am <= coalesce(v.gebucht_am, $2)";
    // Without `apply` (the way it is withdrawn) only read: the count of a read-only query.
    let sql = if apply.is_some() {
        format!(
            "with q as ({Q}), b as (
               select x.id from buchung x
                where (x.vorgang_id = $1 or x.id in (select bb.buchung_id from buchung_beleg bb join beleg y on y.id = bb.beleg_id
                                                     where y.vorgang_id = $1))
                  and x.storno_von is null and not exists (select 1 from buchung s where s.storno_von = x.id)
                order by coalesce(x.vorgang_id = $1, false) desc, exists(select 1 from zahlung z where z.buchung_id = x.id), x.erstellt_am desc, x.nummer desc limit 1
             ), w as (
               update rueckfrage r set zustand = 'zurueckgezogen', beantwortet_am = $2,
                      bezug = coalesce(r.bezug, '{{}}') || jsonb_build_object($10::text, (select id from b), $11::text, $12::text)
                 from q where r.id = q.id and q.answered returning r.id
             )
             select id, art, reading_kind, answered from q order by art, id"
        )
    } else {
        format!("select id, art, reading_kind, answered from ({Q}) q order by art, id")
    };
    let mut query = sqlx::query_as::<_, (Uuid, String, Option<String>, bool)>(sqlx::AssertSqlSafe(sql))
        .bind(vorgang)
        .bind(ctx.now)
        .bind(crate::rechnungspruefung::EMPFAENGER_RUECKFRAGE)
        .bind(crate::reading::QUESTION)
        .bind(&answered)
        .bind(crate::anlage::ASSET_QUESTION)
        .bind(by_person)
        .bind(crate::reading::DATE_READINGS)
        .bind(recipient_decided);
    if let Some(way) = apply {
        query = query.bind(WITHDRAWN_BY_BUCHUNG).bind(WITHDRAWN_BY).bind(way);
    }
    let rows = query.fetch_all(ctx.db()).await?;
    Ok(rows
        .into_iter()
        .map(|(question_id, kind, reading_kind, withdrawn)| SettledQuestion {
            question_id,
            case_id: vorgang,
            kind,
            reading_kind,
            withdrawn,
        })
        .collect())
}

/// The questions a booking withdrew open again when that Buchung is reversed: its case is back in
/// the Eingang with them (a correction books again and settles them anew).
pub(crate) async fn reopen_settled(ctx: &mut Ctx, buchung: Uuid) -> Result<(), Error> {
    sqlx::query(
        "update rueckfrage set zustand = 'offen', beantwortet_am = null, bezug = bezug - $2 - $3
          where zustand = 'zurueckgezogen' and bezug->>$2 = $1::text",
    )
    .bind(buchung)
    .bind(WITHDRAWN_BY_BUCHUNG)
    .bind(WITHDRAWN_BY)
    .execute(ctx.db())
    .await?;
    Ok(())
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SettleBookedPayload {
    /// The `digest` of the question.count_booked_open the person saw.
    pub digest: String,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct SettledBooked {
    pub questions: Vec<SettledQuestion>,
}

/// The repair of questions left open on cases booked before every booking settled them: the same
/// rules as at booking, as if a program had booked (a date read two ways, the asset question and
/// the question on the recipient stay open).
pub struct SettleBooked;

impl Command for SettleBooked {
    const NAME: &'static str = "question.settle_booked";
    // It closes questions of cases already booked: no money moves or changes its period.
    const DECISION_AMOUNT: decuma_commands::DecisionAmount = decuma_commands::DecisionAmount::NoAmount;
    const DESCRIPTION: &'static str = "Withdraw the open questions of booked cases that their booking answered (the Kategorie, a value of the reading the booking states), as a booking does now; lists every open question of a booked case with whether it was withdrawn. A question on the recipient, a date read two ways and the asset question stay open: a person answers them. Takes the digest of question.count_booked_open and withdraws nothing when that is no longer the same (conflict). A Storno of the Buchung opens the questions again. Inhaber only, or an API-Schlüssel the Inhaber granted the class decision (a decision of the person, with a rationale; it books nothing, so it does not count against the amount limit).";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    const HUMAN_INHABER_ONLY: bool = true;
    const NUR_INHABER: bool = true;
    const RUN_BY: decuma_commands::RunBy = decuma_commands::RunBy::Decision;
    type Payload = SettleBookedPayload;
    type Output = SettledBooked;
    async fn handle(p: SettleBookedPayload, ctx: &mut Ctx) -> Result<SettledBooked, Error> {
        ctx.require_person_decision(Self::NAME)?;
        if digest(&settle_booked(ctx, None).await?) != p.digest {
            return Err(decuma_commands::conflict(
                "the open questions of booked cases changed since they were counted; nothing was withdrawn",
                "Seit der Prüfung hat sich etwas geändert; es wurde nichts geschlossen. Bitte neu prüfen.",
                "Run question.count_booked_open again and send its digest.",
                "Sieh dir die neue Zählung an und bestätige dann noch einmal.",
            ));
        }
        Ok(SettledBooked {
            questions: settle_booked(ctx, Some("repair")).await?,
        })
    }
}

/// sha256 (hex) over the questions in order, each id and whether it is withdrawn.
fn digest(questions: &[SettledQuestion]) -> String {
    hex::encode(sha256(
        questions
            .iter()
            .map(|q| format!("{} {}\n", q.question_id, q.withdrawn))
            .collect::<String>()
            .as_bytes(),
    ))
}

/// The open questions of booked cases, settled with `apply`; none of a case or question the caller
/// may not see (payroll, ADR 0040; a bank statement beside others), as question.groups.
async fn settle_booked(ctx: &mut Ctx, apply: Option<&str>) -> Result<Vec<SettledQuestion>, Error> {
    let hidden = decuma_mandant::richtlinie::lohn_verborgen(ctx).await?;
    let belege: Vec<Uuid> = hidden
        .keys()
        .copied()
        .chain(decuma_mandant::richtlinie::auszuege_verborgen(ctx).await?)
        .collect();
    let cases: Vec<Uuid> = sqlx::query_scalar(
        "select distinct v.id from vorgang v join rueckfrage r on r.vorgang_id = v.id
          where v.zustand = 'gebucht' and r.zustand = 'offen'
            and not exists (select 1 from beleg y where y.vorgang_id = v.id and y.id = any($1))
          order by v.id",
    )
    .bind(&belege)
    .fetch_all(ctx.db())
    .await?;
    let mut questions = vec![];
    for v in cases.into_iter().filter(|v| !hidden.contains_key(v)) {
        let all = settle(ctx, v, false, false, None).await?;
        // A case with a question the caller may not see is left whole.
        if all.iter().any(|q| hidden.contains_key(&q.question_id)) {
            continue;
        }
        questions.extend(match apply {
            Some(_) => settle(ctx, v, false, false, apply).await?,
            None => all,
        });
    }
    Ok(questions)
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct BookedOpenKind {
    pub kind: String,
    /// The kind of a question of the reading (`missing_supply_date`, `tax_amount`, ...).
    pub reading_kind: Option<String>,
    /// question.settle_booked withdraws these; the others stay open.
    pub withdrawn: bool,
    pub count: usize,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct BookedOpen {
    pub kinds: Vec<BookedOpenKind>,
    /// What question.settle_booked takes to withdraw exactly these.
    pub digest: String,
}

/// What question.settle_booked would do, counted by kind: the screen of the repair asks it first
/// and shows its entry only when something would be withdrawn.
pub struct CountBookedOpen;

impl Command for CountBookedOpen {
    const NAME: &'static str = "question.count_booked_open";
    const DESCRIPTION: &'static str = "The dry run of question.settle_booked: the open questions of booked cases by kind (and the kind of a question of the reading), how many it would withdraw and how many stay open, with the digest it takes. Writes nothing.";
    const KIND: Kind = Kind::Query;
    type Payload = Leer;
    type Output = BookedOpen;
    async fn handle(_: Leer, ctx: &mut Ctx) -> Result<BookedOpen, Error> {
        let questions = settle_booked(ctx, None).await?;
        let mut kinds: Vec<BookedOpenKind> = vec![];
        for q in &questions {
            match kinds
                .iter_mut()
                .find(|k| k.kind == q.kind && k.reading_kind == q.reading_kind && k.withdrawn == q.withdrawn)
            {
                Some(k) => k.count += 1,
                None => kinds.push(BookedOpenKind {
                    kind: q.kind.clone(),
                    reading_kind: q.reading_kind.clone(),
                    withdrawn: q.withdrawn,
                    count: 1,
                }),
            }
        }
        kinds.sort_by(|a, b| (b.withdrawn, &a.kind, &a.reading_kind).cmp(&(a.withdrawn, &b.kind, &b.reading_kind)));
        Ok(BookedOpen {
            kinds,
            digest: digest(&questions),
        })
    }
}

// ---------- Einlieferung ----------

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Kanal {
    App,
    #[default]
    Api,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EinliefernPayload {
    /// The SHA-256 of the stored files (`file.store`), in page order.
    #[serde(rename = "pages")]
    pub seiten: Vec<String>,
    #[serde(default)]
    #[serde(rename = "channel")]
    pub kanal: Kanal,
    #[serde(default)]
    pub betrieb_id: Option<Uuid>,
    /// Deliver pictures below the quality limits anyway: the Beleg is stored unread (the reading
    /// port is not asked) and its data is entered by hand.
    #[serde(default)]
    pub skip_quality_check: bool,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "EingangEingeliefert")]
pub struct Eingeliefert {
    #[serde(rename = "delivery_id")]
    pub einlieferung_id: Uuid,
    pub beleg_id: Uuid,
    #[serde(rename = "case_id")]
    pub vorgang_id: Option<Uuid>,
    pub dublette_von: Option<Uuid>,
    /// The same files (the same bytes, in the same order) were delivered before.
    pub known: bool,
    #[serde(rename = "state")]
    pub zustand: Option<String>,
    pub belegdaten: Option<Belegdaten>,
}

/// The first page below the quality limits, 0-based, with why. A page without measurements (not
/// a picture, or stored before measuring) passes.
fn gate(limits: &Limits, pages: &[Option<Quality>]) -> Option<(usize, Problem)> {
    pages
        .iter()
        .enumerate()
        .find_map(|(i, q)| Some((i, limits.check(q.as_ref()?)?)))
}

fn quality_of(v: Option<Value>) -> Option<Quality> {
    serde_json::from_value(v?).ok()
}

fn hash_bytes(h: &str) -> Option<Vec<u8>> {
    hex::decode(h).ok().filter(|b| b.len() == 32)
}

pub(crate) async fn dubletten_einstellung(ctx: &mut Ctx) -> Result<String, Error> {
    Ok(
        sqlx::query_scalar::<_, String>("select dubletten from eingang_einstellung")
            .fetch_optional(ctx.db())
            .await?
            .unwrap_or_else(|| "ablehnen".into()),
    )
}

/// The stored files of one document, in page order, as hashes: 1 to `max_seiten` pages, each
/// stored, each picture above the quality limits (ADR 0053) unless `skip_quality_check`.
pub async fn checked_pages(ctx: &mut Ctx, pages: &[String], skip_quality_check: bool) -> Result<Vec<Vec<u8>>, Error> {
    let grenzen = ctx.services.get::<Grenzen>().map(|g| (*g).clone()).unwrap_or_default();
    if pages.is_empty() || pages.len() > grenzen.max_seiten {
        return Err(validation(
            format!("a Beleg has 1 to {} pages, not {}", grenzen.max_seiten, pages.len()),
            format!(
                "Ein Beleg hat 1 bis {} Seiten, nicht {}.",
                grenzen.max_seiten,
                pages.len()
            ),
        )
        .next("Split the pages into several Belege.")
        .next_de("Teile die Seiten auf mehrere Belege auf."));
    }
    let seiten: Vec<Vec<u8>> = pages
        .iter()
        .map(|h| hash_bytes(h))
        .collect::<Option<_>>()
        .ok_or_else(|| validation("a page is a SHA-256 in hex", "Eine Seite ist ein SHA-256 in Hex."))?;
    let da: Vec<(Vec<u8>, Option<Value>)> = sqlx::query_as("select hash, quality from datei where hash = any($1)")
        .bind(&seiten)
        .fetch_all(ctx.db())
        .await?;
    if let Some(fehlt) = pages
        .iter()
        .zip(&seiten)
        .find(|(_, s)| !da.iter().any(|(h, _)| h == *s))
    {
        return Err(validation(
            format!("no stored file {}", fehlt.0),
            format!("Keine abgelegte Datei {}.", fehlt.0),
        )
        .next("Upload the file first (POST /v1/files or file.store).")
        .next_de("Lade die Datei zuerst hoch."));
    }
    let qualitaet: Vec<Option<Quality>> = seiten
        .iter()
        .map(|s| quality_of(da.iter().find(|(h, _)| h == s).and_then(|(_, q)| q.clone())))
        .collect();
    if !skip_quality_check && let Some((i, problem)) = gate(&grenzen.quality, &qualitaet) {
        let (en, de) = problem.why();
        let (en, de) = if seiten.len() == 1 {
            (
                format!("Please capture it again: {en}"),
                format!("Bitte neu aufnehmen: {de}"),
            )
        } else {
            (
                format!("Please capture page {} again: {en}", i + 1),
                format!("Bitte nimm Seite {} neu auf: {de}", i + 1),
            )
        };
        return Err(validation(en, de)
            .next("Take the picture again; or deliver it with skip_quality_check to store it unread and enter its data by hand.")
            .next_de("Nimm das Bild neu auf, oder lege den Beleg ungelesen ab und erfasse seine Daten von Hand.")
            .retry(json!({ "skip_quality_check": true })));
    }
    Ok(seiten)
}

/// Turns stored files into one Beleg: records the Einlieferung, applies the duplicates rule,
/// opens a Vorgang (a Mandant without Betrieb has none), and asks the reading port if there is
/// one; then the Vorgang is gelesen, vorgeschlagen, or a Rückfrage for a duplicate by content.
pub struct Einliefern;

impl Command for Einliefern {
    const NAME: &'static str = "beleg.deliver";
    const DESCRIPTION: &'static str = "Step 2 of uploading a Beleg, receipt, invoice or E-Rechnung: put the files stored with file.store (pages: their hashes, in page order) into the inbox (Eingang) as one Beleg. Checks duplicates by file and content, opens a case and reads it: an E-Rechnung (XML, or a PDF with embedded XML) from its structure, anything else through the reading port if one is configured. Returns the case, its state and the Belegdaten read.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = EinliefernPayload;
    type Output = Eingeliefert;
    async fn handle(p: EinliefernPayload, ctx: &mut Ctx) -> Result<Eingeliefert, Error> {
        let seiten = checked_pages(ctx, &p.seiten, p.skip_quality_check).await?;
        let betrieb = if hat_betrieb(ctx).await? {
            Some(betrieb(ctx, p.betrieb_id).await?)
        } else {
            None
        };
        let identitaet = sha256(&seiten.concat());
        let einlieferung = Uuid::new_v4();
        let schluessel = ctx.idempotency_key.clone().unwrap_or_else(|| hex::encode(&identitaet));
        sqlx::query(
            "insert into einlieferung (mandant_id, id, kanal, actor, schluessel, seiten, eingegangen_am)
             values ($1, $2, $3, $4, $5, $6, $7)",
        )
        .bind(ctx.target.id())
        .bind(einlieferung)
        .bind(if p.kanal == Kanal::App { "app" } else { "api" })
        .bind(actor_json(ctx)?)
        .bind(schluessel)
        .bind(&seiten)
        .bind(ctx.now)
        .execute(ctx.db())
        .await?;
        let frueher: Option<(Uuid, i64, Option<Uuid>)> = sqlx::query_as(
            "select id, nummer, vorgang_id from beleg where identitaet = $1 and dublette_von is null order by nummer limit 1",
        )
        .bind(&identitaet)
        .fetch_optional(ctx.db())
        .await?;
        let mut dublette_von = None;
        if let Some((id, nummer, vorgang)) = frueher {
            ctx.warn(
                "dublette",
                &format!("The same file exists already as Beleg {nummer} ({id})."),
                &format!("Dieselbe Datei gibt es schon als Beleg {nummer} ({id})."),
            );
            if dubletten_einstellung(ctx).await? == "ablehnen" {
                let unread: bool =
                    sqlx::query_scalar("select not exists(select 1 from belegdaten where beleg_id = $1)")
                        .bind(id)
                        .fetch_one(ctx.db())
                        .await?;
                if unread && reading_offered(ctx).await? {
                    ctx.warn(
                        "read_again",
                        &format!("Beleg {nummer} is still unread; read it again with beleg.read_again."),
                        &format!("Beleg {nummer} ist noch nicht gelesen; lies ihn erneut."),
                    );
                }
                let zustand = match vorgang {
                    Some(v) => {
                        sqlx::query_scalar("select zustand from vorgang where id = $1")
                            .bind(v)
                            .fetch_optional(ctx.db())
                            .await?
                    }
                    None => None,
                };
                return Ok(Eingeliefert {
                    einlieferung_id: einlieferung,
                    beleg_id: id,
                    vorgang_id: vorgang,
                    dublette_von: None,
                    known: true,
                    zustand,
                    belegdaten: verlauf(ctx, id).await?.into_iter().next(),
                });
            }
            dublette_von = Some(id);
        }
        let vorgang = match betrieb {
            Some(b) => Some(vorgang_anlegen(ctx, b).await?),
            None => None,
        };
        let beleg = neuer_beleg(ctx, &seiten, Some(einlieferung), vorgang, dublette_von, &[], None).await?;
        let mut belegdaten = None;
        // A structured E-Rechnung is read from its data, without any model (Books 4).
        let structured = strukturiert_lesen(ctx, &seiten).await;
        if structured.is_err()
            && ctx.awaits_files()
            && let Ok(port) = ctx.services.get::<Lesung>()
        {
            // The files are fetched and the port is asked in one wait, unless they give the data.
            mit_port_lesen(ctx, &port, beleg, vorgang, &seiten, false).await?;
        }
        let (strukturiert, status) = structured?;
        if let Some(s) = &status {
            ctx.emit(
                E_INVOICE_EVENT,
                json!({ "beleg_id": beleg, "vorgang_id": vorgang, "e_invoice": s }),
            );
        }
        // A file of nothing but XML the reading port cannot read: entered by hand.
        let nur_xml = status.as_ref().is_some_and(|s| s.validation_report.is_some())
            && sqlx::query_scalar::<_, bool>(
                "select bool_and(medientyp = 'application/xml') from datei where hash = any($1)",
            )
            .bind(&seiten)
            .fetch_one(ctx.db())
            .await?;
        if let Some(felder) = strukturiert {
            struktur_abschliessen(ctx, beleg, vorgang, felder).await?;
            belegdaten = verlauf(ctx, beleg).await?.into_iter().next();
        } else if nur_xml {
            ctx.warn(
                "not_read",
                "The invoice file is no E-Rechnung and cannot be read automatically; enter its data (beleg_data.correct).",
                "Die Rechnungsdatei ist keine E-Rechnung und lässt sich nicht automatisch lesen; erfasse ihre Daten.",
            );
        } else if let Ok(port) = ctx.services.get::<Lesung>() {
            belegdaten = mit_port_lesen(ctx, &port, beleg, vorgang, &seiten, false).await?;
        }
        let zustand = match vorgang {
            Some(v) => Some(
                sqlx::query_scalar("select zustand from vorgang where id = $1")
                    .bind(v)
                    .fetch_one(ctx.db())
                    .await?,
            ),
            None => None,
        };
        Ok(Eingeliefert {
            einlieferung_id: einlieferung,
            beleg_id: beleg,
            vorgang_id: vorgang,
            known: dublette_von.is_some(),
            dublette_von,
            zustand,
            belegdaten,
        })
    }
}

/// Fields delivered as data (a structured E-Rechnung, a webhook record): the same decision step
/// as a read Beleg: checks, Vorschlag, the credit note's questions, `case.ready` unless held.
async fn struktur_abschliessen(
    ctx: &mut Ctx,
    beleg: Uuid,
    vorgang: Option<Uuid>,
    mut felder: Felder,
) -> Result<(), Error> {
    ust_idnr_trennen(ctx, &mut felder).await?;
    let own = crate::rechnungspruefung::own_signs(ctx).await?;
    crate::rechnungspruefung::own_number_is_recipients(&mut felder, &own);
    let (gesperrt, kein_vorschlag) = crate::reading::apply(ctx, &mut felder).await?;
    let step =
        crate::reading::date_step(ctx, beleg, &mut felder, &gesperrt, kein_vorschlag, Some((false, false))).await?;
    belegdaten_schreiben(ctx, beleg, "struktur", &felder, step.note.as_deref()).await?;
    if let Some(v) = vorgang {
        if let Some(a) = &step.ask {
            crate::reading::open_date_question(ctx, v, beleg, a, &felder).await?;
        }
        abschliessen(ctx, beleg, v, &felder, gesperrt, kein_vorschlag, &[]).await?;
        if felder.belegart.as_ref().map(|b| b.wert) == Some(Belegart::CreditNote) {
            gutschrift_fragen(ctx, v, beleg, &felder).await?;
        }
    }
    Ok(())
}

/// Asks the reading port for the fields of a stored Beleg and records them: the Belegdaten of the
/// port, the Vorgang gelesen or with its Vorschlag, the duplicate by content, `case.ready`.
/// A failed or malformed reading leaves the Beleg unread, as without a provider; the Event
/// `beleg.reading_failed` says whether reading it again later may succeed (`retryable`).
pub(crate) async fn mit_port_lesen(
    ctx: &mut Ctx,
    port: &Lesung,
    beleg: Uuid,
    vorgang: Option<Uuid>,
    seiten: &[Vec<u8>],
    again: bool,
) -> Result<Option<Belegdaten>, Error> {
    use decuma_commands::ask::{Asking, Busy, Question};
    let ablage = ctx.services.get::<Ablage>()?;
    // A new reading by an automated Actor keeps the holds of the earlier one (reading::by_person).
    let kept: Vec<String> = match vorgang {
        Some(v) if !crate::reading::by_person(ctx) => {
            sqlx::query_scalar::<_, Option<Value>>("select held from vorgang where id = $1")
                .bind(v)
                .fetch_one(ctx.db())
                .await?
                .and_then(|h| serde_json::from_value(h).ok())
                .unwrap_or_default()
        }
        _ => vec![],
    };
    if !kept.is_empty() {
        crate::reading::hold_needs_person(ctx);
    }
    let mut s = vec![];
    let decuma_commands::Target::Mandant(m) = ctx.target else {
        return Err(internal("a Beleg belongs to a Mandant"));
    };
    let mut qualitaet = vec![];
    let mut lesen = vec![];
    for h in seiten {
        let (prepared, q): (Option<Vec<u8>>, Option<Value>) =
            sqlx::query_as("select prepared_hash, quality from datei where hash = $1")
                .bind(h)
                .fetch_one(ctx.db())
                .await?;
        qualitaet.push(quality_of(q));
        lesen.push(prepared.unwrap_or_else(|| h.clone()));
    }
    // The quality gate holds before the port, whatever way the Beleg came in (ADR 0053).
    let grenzen = ctx.services.get::<Grenzen>().map(|g| (*g).clone()).unwrap_or_default();
    if let Some((i, problem)) = gate(&grenzen.quality, &qualitaet) {
        let (en, de) = problem.why();
        ctx.warn(
            "retake",
            &format!(
                "Page {} was not read: {en} Capture it again, or enter the data of the Beleg.",
                i + 1
            ),
            &format!(
                "Seite {} wurde nicht gelesen: {de} Nimm sie neu auf oder erfasse die Daten des Belegs.",
                i + 1
            ),
        );
        return Ok(None);
    }
    for (h, l) in seiten.iter().zip(&lesen) {
        let hash: [u8; 32] = l.as_slice().try_into().map_err(internal)?;
        let d = ablage.metadata(ctx.db(), m, &hash).await?;
        s.push((hash, hex::encode(h), d.medientyp));
    }
    let mut outcome = None;
    let mandant = crate::reading::mandant_context(ctx).await?;
    // Asked outside the transaction (`Ctx::ask`). No id of this run is part of the question: the
    // Beleg of a delivery is new in every run. A Beleg read again is a question of its own each time.
    let (attempt, busy) = match again {
        false => (0, Busy::WaitThenLate),
        true => (readings(ctx, beleg).await?, Busy::WaitThenRefuse),
    };
    let version = port.0.version();
    let question = Question {
        kind: "reading",
        about: json!({
            "pages": s.iter().map(|(h, stored, t)| json!([hex::encode(h), stored, t])).collect::<Vec<_>>(),
            "attempt": attempt,
        }),
        facts: json!({ "mandant": mandant }),
        version: json!(version),
        busy,
    };
    let spaet = || json!(ReadError::Retryable("out of time".into()));
    let p = port.clone();
    let ask: decuma_commands::ask::Port = Box::new(move || {
        Box::pin(async move {
            let read = async {
                let mut pages = vec![];
                for (hash, stored_hash, medientyp) in s {
                    pages.push(Seite {
                        hash: hex::encode(hash),
                        stored_hash,
                        medientyp,
                        inhalt: ablage.content(m, &hash).await?,
                    });
                }
                Ok::<_, Error>(p.0.read_with_context(&pages, &mandant).await)
            };
            let answer = match decuma_commands::ask::in_time(read).await {
                Some(Ok(Ok(r))) => Ok(json!(r)),
                Some(Ok(Err(e))) => Err(json!(e)),
                // A file that cannot be read now: the Command fails, the delivery is repeated.
                Some(Err(e)) => return Err(e),
                None => Err(json!(ReadError::Retryable("out of time".into()))),
            };
            Ok(decuma_commands::ask::Reply {
                answer,
                metering: p.0.metering(),
            })
        })
    });
    let antwort = match version {
        None => ask().await?.answer,
        Some(_) => {
            ctx.ask(Asking {
                question,
                out_of_time: spaet(),
                port: ask,
            })
            .await?
        }
    };
    // An answer an earlier version of this program kept in another form is a failed reading.
    let unreadable = |e: serde_json::Error| ReadError::Retryable(e.to_string());
    let antwort: Result<decuma_ports::Lesergebnis, ReadError> = match antwort {
        Ok(v) => serde_json::from_value(v).map_err(unreadable),
        Err(v) => Err(serde_json::from_value(v).unwrap_or_else(unreadable)),
    };
    let gelesen = match antwort {
        Ok(r) => {
            if let Some(v) = &r.verbrauch {
                // For metering by the embedding product, in this transaction.
                ctx.emit(
                    "reading.usage",
                    json!({ "beleg_id": beleg, "einheiten": v.einheiten, "kosten": v.kosten, "modell": v.modell }),
                );
            }
            outcome = Some(r.outcome);
            r.felder
                .map(serde_json::from_value::<Felder>)
                .transpose()
                .map_err(|e| ReadError::Final(e.to_string()))
        }
        Err(e) => Err(e),
    };
    let felder = match gelesen {
        Ok(f) => f,
        Err(e) => {
            tracing::warn!(beleg = %beleg, "reading port: {e}");
            let retryable = matches!(e, ReadError::Retryable(_));
            ctx.emit(
                "beleg.reading_failed",
                json!({ "beleg_id": beleg, "vorgang_id": vorgang, "retryable": retryable }),
            );
            if retryable {
                ctx.warn(
                    "not_read",
                    "The Beleg could not be read just now; read it again later (beleg.read_again) or enter its data.",
                    "Der Beleg konnte gerade nicht gelesen werden; lies ihn später erneut oder erfasse seine Daten.",
                );
            } else {
                ctx.warn(
                    "not_read",
                    "The Beleg could not be read automatically; enter its data (beleg_data.correct).",
                    "Der Beleg konnte nicht automatisch gelesen werden; erfasse seine Daten.",
                );
            }
            None
        }
    };
    // The Beleg row is insert-only: the outcome is an Event, read back by `beleg.get`.
    if let Some(o) = &outcome {
        ctx.emit(
            "beleg.reading_outcome",
            json!({ "beleg_id": beleg, "vorgang_id": vorgang, "outcome": o,
                // As the reading step sees them: a day of the supply derived from a doubtful date too.
                "date_order": felder.clone().map(|mut f| {
                    crate::supply_date::from_reading(&mut f, false);
                    crate::reading::reader_marks(&f)
                }).unwrap_or_default() }),
        );
    }
    use crate::reading::ReadingOutcome as O;
    let outcome = outcome.unwrap_or_default();
    let flags = crate::reading::flags_of(&outcome);
    if let Some(v) = vorgang
        && crate::reading::handwritten_amount(&outcome)
    {
        crate::reading::open_handwritten_question(ctx, v, beleg).await?;
    }
    match &outcome {
        O::NotABeleg { reason } => {
            ctx.warn(
                "not_a_beleg",
                "The file does not look like a business document; nothing was read or proposed. Enter its data if it is a Beleg.",
                "Die Datei sieht nicht nach einem Geschäftsbeleg aus; nichts wurde gelesen oder vorgeschlagen. Erfasse die Daten, wenn es doch ein Beleg ist.",
            );
            if let Some(v) = vorgang {
                crate::reading::open_not_a_beleg(ctx, v, *reason).await?;
                set_held(ctx, v, &[kept.clone(), vec!["not_a_beleg".into()]].concat()).await?;
            }
            return Ok(None);
        }
        O::Recapture { page, problem } => {
            let (en, de) = serde_json::from_value::<Problem>(json!(problem))
                .map(Problem::why)
                .unwrap_or(("The page cannot be read.", "Die Seite lässt sich nicht lesen."));
            ctx.warn(
                "retake",
                &format!("Page {page} could not be read: {en} Capture it again, or enter the data of the Beleg."),
                &format!(
                    "Seite {page} ließ sich nicht lesen: {de} Nimm sie neu auf oder erfasse die Daten des Belegs."
                ),
            );
            return Ok(None);
        }
        _ => {}
    }
    let Some(mut felder) = felder else {
        return Ok(None);
    };
    ust_idnr_trennen(ctx, &mut felder).await?;
    let own = crate::rechnungspruefung::own_signs(ctx).await?;
    crate::rechnungspruefung::own_number_is_recipients(&mut felder, &own);
    crate::supply_date::from_reading(&mut felder, false);
    crate::reading::tip_outside_total(&mut felder);
    crate::reading::net_proved_by_the_printed_amounts(&mut felder);
    let grenze =
        crate::rechnungspruefung::kleinbetrag_grenze(ctx, crate::rechnungspruefung::pruef_tag(&felder, ctx.heute()))
            .await?;
    let total = crate::reading::total_in_euro(ctx, &felder).await?;
    let undecided = crate::kategorie_vorschlag::eu_issuer(ctx, &felder).await?
        || (!crate::supply_date::vorsteuer_possible(&felder, false)
            && !matches!(
                crate::kategorie_vorschlag::issuer_seat(ctx, &felder).await?,
                crate::kategorie_vorschlag::Seat::Domestic | crate::kategorie_vorschlag::Seat::Unknown
            ));
    if crate::reading::kind_by_total(&mut felder, grenze, total, undecided) {
        let (en, de) = crate::reading::FindingCode::KindByTotal.text();
        ctx.warn("kind_by_total", en, de);
    }
    // The reader's own doubt on a date is about the order of day and month; a check's is not.
    let order = |x: &Option<Feld<NaiveDate>>| x.as_ref().is_some_and(|x| x.zustand == Zustand::BittePruefen);
    let order = (order(&felder.belegdatum), order(&felder.leistungsdatum));
    let (gesperrt, kein_vorschlag) = crate::reading::apply(ctx, &mut felder).await?;
    let gesperrt = [kept.clone(), gesperrt].concat();
    // A day read in doubt: settled where both readings give one result, else asked (stored with
    // the record, so the Vorschlag carries a settled day).
    let step = crate::reading::date_step(ctx, beleg, &mut felder, &gesperrt, kein_vorschlag, Some(order)).await?;
    let date_ask = step.ask;
    belegdaten_schreiben(ctx, beleg, "port", &felder, step.note.as_deref()).await?;
    if let Some(v) = vorgang {
        if gesperrt
            .iter()
            .any(|h| h == crate::reading::FindingCode::TipRecipientMissing.as_str())
        {
            crate::reading::open_tip_recipient_question(ctx, v, beleg).await?;
        }
        let ku = crate::regeln::status(ctx, crate::rechnungspruefung::pruef_tag(&felder, ctx.heute()))
            .await
            .is_ok_and(|s| s.kleinunternehmer);
        let ohne_vorsteuer = !crate::supply_date::vorsteuer_possible(&felder, ku);
        let name = felder.empfaenger.as_ref().map(|x| x.wert.clone());
        let recipient = match &outcome {
            O::Question(q) if q.kind == crate::reading::QuestionKind::OtherRecipient => {
                let mut abroad = crate::rechnungspruefung::ausland_moeglich(&felder);
                abroad = abroad || flags.contains(&crate::reading::FlagCode::TaxShownWithoutBasis);
                Some(crate::rechnungspruefung::recipient_ask(
                    &felder,
                    total,
                    grenze,
                    ku,
                    abroad,
                    name.as_deref(),
                    &own,
                ))
            }
            _ => None,
        };
        // The question of the reading falls away: the time of the supply it hid is asked instead (kb
        // rechnungsanforderungen-vorsteuer.md, "Falscher oder ungenauer Rechnungsempfänger").
        let recipient_falls_away = recipient == Some(crate::rechnungspruefung::RecipientAsk::Nothing);
        let outcome = if recipient_falls_away
            && !kein_vorschlag
            && felder.leistungsdatum.is_none()
            && felder.belegdatum.is_some()
            && !ohne_vorsteuer
        {
            O::Question(crate::reading::missing_day())
        } else {
            outcome
        };
        let recipient_owed_day = ohne_vorsteuer
            && !kein_vorschlag
            && (recipient_falls_away
                || matches!(
                    &outcome,
                    O::Filled
                        | O::Flagged { .. }
                        | O::Question(crate::reading::ReadingQuestion {
                            kind: crate::reading::QuestionKind::MissingSupplyDate
                                | crate::reading::QuestionKind::SupplyDate,
                            ..
                        })
                ))
            && felder.leistungsdatum.is_none()
            && felder.prepaid_credit.is_none()
            && crate::reading::recipient_may_owe(ctx, &felder).await?;
        let remembered = if recipient_owed_day {
            crate::reading::apply_issuer_answer(ctx, &mut felder).await?
        } else {
            crate::reading::Applied::Ask(None)
        };
        let (issuer_answer, proposed) = match remembered {
            crate::reading::Applied::Holds(a) => (Some(a), None),
            crate::reading::Applied::Ask(p) => (None, p),
        };
        let recipient_owed_day = recipient_owed_day && issuer_answer.is_none();
        // Opened before the case is concluded, beside a question of the reader: it holds the case
        // and the Voranmeldung of its earliest reading whatever else is asked (kb Nummer 5).
        if let Some(a) = &date_ask {
            crate::reading::open_date_question(ctx, v, beleg, a, &felder).await?;
        }
        if issuer_answer.is_some() {
            belegdaten_schreiben(ctx, beleg, "port", &felder, None).await?;
        }
        let kein_vorschlag = kein_vorschlag || issuer_answer == Some(crate::supply_date::IssuerAnswer::PrepaidOther);
        let gesperrt = if recipient_owed_day {
            [gesperrt, vec![crate::reading::QUESTION.into()]].concat()
        } else {
            gesperrt
        };
        match &outcome {
            O::Question(q) if q.kind == crate::reading::QuestionKind::OtherRecipient => {
                match recipient {
                    // The Vorschlag waits in the Rückfrage of the capture (re-eingang-018); its answer
                    // books it the way the answer says.
                    Some(crate::rechnungspruefung::RecipientAsk::Ask(q)) => {
                        let held = [gesperrt, vec!["other_recipient".into()]].concat();
                        abschliessen(ctx, beleg, v, &felder, held, kein_vorschlag, &flags).await?;
                        crate::rechnungspruefung::open_recipient_question(ctx, v, Some(beleg), name.as_deref(), q)
                            .await?;
                    }
                    _ => abschliessen(ctx, beleg, v, &felder, gesperrt, kein_vorschlag, &flags).await?,
                }
            }
            // No Vorsteuer can arise from the Beleg: its day of the supply decides no period of the
            // Voranmeldung, so it is not asked (kb belegfunktion-und-aufbewahrung.md, "Tag der
            // Leistung, wenn der Beleg keinen nennt", Nummer 4; a Bilanz lists it before the close).
            O::Question(q)
                if matches!(
                    q.kind,
                    crate::reading::QuestionKind::MissingSupplyDate | crate::reading::QuestionKind::SupplyDate
                ) && ohne_vorsteuer =>
            {
                abschliessen(ctx, beleg, v, &felder, gesperrt, kein_vorschlag, &flags).await?
            }
            O::Question(q) => {
                // Read again: what was proposed rested on the reading before.
                crate::kategorie_vorschlag::drop_beside(ctx, v).await?;
                // The case waits for the answer; it continues from there (reading::answer).
                zustand_setzen(ctx, v, "gelesen").await?;
                set_held(ctx, v, &[kept, vec!["reading_question".into()]].concat()).await?;
                crate::reading::open_question(ctx, v, beleg, q, &felder).await?;
            }
            // A day of the Beleg read in doubt that decides the booking: asked before anything is
            // proposed (kb belegfunktion-und-aufbewahrung.md, "Datum, dessen Lesart der Beleg nicht
            // festlegt", Nummer 5); a Kategorie is still proposed beside the question.
            _ if date_ask.is_some() => {
                set_held(ctx, v, &[gesperrt, vec!["reading_question".into()]].concat()).await?;
            }
            // The month of the supply without its year: asked (kb, Nummer 3a), where the day decides.
            _ if !ohne_vorsteuer
                && !kein_vorschlag
                && crate::supply_date::open_month(&felder).is_some()
                && !keine_buchung(felder.belegart.as_ref().map(|b| b.wert)) =>
            {
                zustand_setzen(ctx, v, "gelesen").await?;
                set_held(ctx, v, &[gesperrt, vec!["reading_question".into()]].concat()).await?;
                crate::reading::open_question(ctx, v, beleg, &crate::reading::missing_day(), &felder).await?;
            }
            _ => {
                abschliessen(ctx, beleg, v, &felder, gesperrt, kein_vorschlag, &flags).await?;
                if felder.belegart.as_ref().map(|b| b.wert) == Some(Belegart::CreditNote) {
                    gutschrift_fragen(ctx, v, beleg, &felder).await?;
                }
            }
        }
        if recipient_owed_day {
            crate::reading::ask_recipient_owed_day(ctx, v, beleg, &felder, proposed).await?;
        }
    }
    Ok(verlauf(ctx, beleg).await?.into_iter().next())
}

/// A received credit note, held for the person (no Vorschlag): its kind from issuer, type code and
/// reference (gutschrift::classify; kb skonto-anzahlung-forderungsausfall.md, "Erhaltene
/// Gutschrift", Nummer 1). Unclear: the question which kind, nothing booked. A correction: the
/// invoice it corrects, among the recorded invoices of that supplier; not found, the person is
/// asked for it (Nummer 2). A self-billing credit note: asked once per customer whether billing by
/// credit note was agreed beforehand (Nummer 5).
async fn gutschrift_fragen(ctx: &mut Ctx, v: Uuid, beleg: Uuid, f: &Felder) -> Result<(), Error> {
    use crate::gutschrift::{self as gs, Kind};
    let gs::Lage {
        kind,
        original,
        issuer: name,
        bezug: _,
    } = gs::lage(ctx, beleg, Some(v), f).await?;
    match kind {
        Kind::Unclear => {
            let (en, de) = gs::KIND_QUESTION;
            rueckfrage_anlegen(
                ctx,
                v,
                "credit_note_kind",
                &[gs::CORRECTS_RECEIVED_INVOICE, gs::BILLS_OWN_SUPPLY],
                json!({ "frage_de": de, "frage_en": en, "beleg_id": beleg,
                    "antwort_texte_de": { gs::CORRECTS_RECEIVED_INVOICE: "Korrigiert eine Rechnung, die ich erhalten habe", gs::BILLS_OWN_SUPPLY: "Rechnet über eine Leistung von mir ab" },
                    "antwort_texte_en": { gs::CORRECTS_RECEIVED_INVOICE: "Corrects an invoice I received", gs::BILLS_OWN_SUPPLY: "Bills a supply of mine" } }),
            )
            .await?;
        }
        Kind::Correction => {
            match original {
                Some((id, n)) => {
                    ctx.warn(
                        "credit_note_correction",
                        &format!("The credit note corrects Beleg {n}: book it with the Konto and Steuerschlüssel of that invoice (refund), in the period of its date as far as the invoice is still open."),
                        &format!("Die Gutschrift korrigiert Beleg {n}: Buche sie mit Konto und Steuerschlüssel dieser Rechnung (Erstattung), soweit die Rechnung noch offen ist im Zeitraum ihres Datums."),
                    );
                    // Rule 6: a Vorschlag the person confirms; the case stays held (no Regel books it).
                    if let Some(vs) = gs::correction_proposal(ctx, beleg, id, f).await? {
                        sqlx::query("update vorgang set vorschlag = $2 where id = $1")
                            .bind(v)
                            .bind(json(&vs)?)
                            .execute(ctx.db())
                            .await?;
                        zustand_setzen(ctx, v, zustand_mit_vorschlag(f)).await?;
                    }
                }
                None => {
                    rueckfrage_anlegen(
                        ctx,
                        v,
                        "credit_note_original",
                        &["original_given"],
                        json!({ "frage_de": "Welche Rechnung korrigiert diese Gutschrift?", "frage_en": "Which invoice does this credit note correct?",
                            "beleg_id": beleg, "choices": [{ "code": "original_given", "text_de": "Rechnungsnummer angeben", "text_en": "Give the invoice number",
                              "inputs": [{ "field": "corrects_invoice_number", "input": "text" }] }],
                            "antwort_texte_de": { "original_given": "Rechnungsnummer angeben" }, "antwort_texte_en": { "original_given": "Give the invoice number" } }),
                    )
                    .await?;
                }
            }
        }
        Kind::SelfBilling => {
            if gs::agreement(ctx, &name).await? == Some(true) {
                ctx.warn(
                    "self_billing_credit_note",
                    "A self-billing credit note of your customer: it is your outgoing invoice; book it as income, in the period of the supply.",
                    "Eine Gutschrift deines Kunden über deine Leistung: Sie ist deine Ausgangsrechnung; buche sie als Einnahme, im Zeitraum der Leistung.",
                );
            } else {
                let (en, de) = gs::AGREEMENT_QUESTION;
                rueckfrage_anlegen(
                    ctx,
                    v,
                    "self_billing_agreement",
                    &[gs::AGREED, gs::NOT_AGREED],
                    json!({ "frage_de": de, "frage_en": en, "beleg_id": beleg, "customer": name,
                        "antwort_texte_de": { gs::AGREED: "Ja, vorher vereinbart", gs::NOT_AGREED: "Nein" },
                        "antwort_texte_en": { gs::AGREED: "Yes, agreed beforehand", gs::NOT_AGREED: "No" } }),
                )
                .await?;
            }
        }
    }
    Ok(())
}

/// An invoice the Mandant issued itself: the income Vorschlag (reading::income_categories), held
/// for the person; a number of the Mandant's that stands already on another Beleg or Rechnung with
/// other content warns (§ 14 Abs. 4 Satz 1 Nr. 4 UStG: the number is given once; kb
/// umsatzsteuer/rechnungsanforderungen-vorsteuer.md).
async fn einnahme_vorschlag(ctx: &mut Ctx, beleg: Uuid, f: &Felder) -> Result<Option<Vorschlag>, Error> {
    let found = crate::reading::findings(ctx, f).await?;
    let (true, Some(d)) = (
        found
            .iter()
            .any(|x| x.code == crate::reading::FindingCode::IssuerIsMandant),
        f.belegdatum.as_ref(),
    ) else {
        return Ok(None);
    };
    if let Some(n) = f.rechnungsnummer.as_ref().map(|n| n.wert.trim().to_string()) {
        let doppelt: bool = sqlx::query_scalar(
            "select exists(select 1 from beleg b
               join lateral (select felder from belegdaten x where x.beleg_id = b.id order by erfasst_am desc, nr desc limit 1) x on true
               where b.id <> $1 and x.felder->'rechnungsnummer'->>'wert' = $2
                 and lower(x.felder->'aussteller'->>'wert') = lower($6)
                 and (x.felder->'belegdatum'->>'wert' is distinct from $3
                      or (x.felder->'brutto'->>'wert')::numeric is distinct from $4))
             or exists(select 1 from rechnung r where r.nummer = $2 and r.rechnungsdatum is distinct from $5)",
        )
        .bind(beleg)
        .bind(&n)
        .bind(d.wert.to_string())
        .bind(f.brutto.as_ref().map(|b| b.wert))
        .bind(d.wert)
        .bind(f.aussteller.as_ref().map(|a| a.wert.trim().to_string()))
        .fetch_one(ctx.db())
        .await?;
        if doppelt {
            ctx.warn(
                "duplicate_number",
                &format!("The invoice number {n} stands already on another invoice with other content; an invoice number is given once (§ 14 Abs. 4 Satz 1 Nr. 4 UStG). Check the number."),
                &format!("Die Rechnungsnummer {n} steht schon auf einer anderen Rechnung mit anderem Inhalt; eine Rechnungsnummer wird nur einmal vergeben (§ 14 Abs. 4 Satz 1 Nr. 4 UStG). Prüfe die Nummer."),
            );
        }
    }
    let ku = crate::regeln::status(ctx, d.wert).await?.kleinunternehmer;
    // A Kleinunternehmer's own invoice showing tax: he owes the tax shown (§ 14c Abs. 1 UStG,
    // Abschnitt 14c.1 Abs. 2 Satz 1 UStAE; to a business customer, Abschnitt 14c.1 Abs. 1a), corrected
    // by a corrected invoice (kb umsatzsteuer/storno-und-14c.md, case b1 and "Kleinunternehmer");
    // his way of declaring it is open there and § 18 Abs. 1 to 4 UStG do not apply to him (§ 19
    // Abs. 1 Satz 2 UStG): no proposal (income_categories), a neutral pointer.
    if ku
        && f.zeilen.iter().any(|z| {
            z.steuersatz.as_ref().is_some_and(|s| s.wert > Betrag::ZERO)
                || z.steuer.as_ref().is_some_and(|s| s.wert > Betrag::ZERO)
        })
    {
        let (en, de) = OWN_INVOICE_TAX_KLEINUNTERNEHMER;
        ctx.warn("own_invoice_tax_kleinunternehmer", en, de);
    }
    let Some(k) = crate::reading::income_categories(f, ku) else {
        return Ok(None);
    };
    let mut f = f.clone();
    for (z, k) in f.zeilen.iter_mut().zip(k) {
        z.kategorie = Some(Feld {
            wert: k,
            zustand: Zustand::Gelesen,
        });
    }
    Ok(vorschlag_aus(beleg, &f))
}

/// The pointer when a Kleinunternehmer's own invoice shows tax (wording neutral, D-262).
/// By recipient (kb umsatzsteuer/kleinunternehmer-19-ustg.md, "Folgen für die Software" Nr. 4;
/// Abschnitt 14c.1 Abs. 1a, Abs. 2 Satz 1, Abs. 5 Satz 3 und 4 UStAE; catalog ustva-ku-021).
pub const OWN_INVOICE_TAX_KLEINUNTERNEHMER: (&str, &str) = (
    "This invoice shows VAT although as a Kleinunternehmer you may not show any. If your customer is a business, you owe the amount shown until he has received a corrected invoice without VAT. For declaring this amount, turn to your tax advisor. If your customer is a private person, no tax arises from it.",
    "Diese Rechnung weist Umsatzsteuer aus, obwohl du als Kleinunternehmer keine ausweisen darfst. Ist dein Kunde ein Unternehmer, schuldest du den ausgewiesenen Betrag, bis er eine berichtigte Rechnung ohne Umsatzsteuer erhalten hat. Für die Erklärung dieses Betrags wende dich an deine steuerliche Beratung. Ist dein Kunde eine Privatperson, entsteht daraus keine Steuer.",
);

/// Changes the capture of the Vorgang's Vorschlag, if it has one.
pub(crate) async fn vorschlag_aendern(ctx: &mut Ctx, v: Uuid, f: impl FnOnce(&mut Erfassung)) -> Result<(), Error> {
    let alt: Option<Value> = sqlx::query_scalar("select vorschlag from vorgang where id = $1")
        .bind(v)
        .fetch_one(ctx.db())
        .await?;
    // A proposal that waits in the question about an asset is changed there.
    let waiting: Option<(Uuid, Value)> =
        match alt {
            Some(_) => None,
            None => sqlx::query_as(
                "select id, bezug->'waiting' from rueckfrage where vorgang_id = $1 and art = $2 and zustand = 'offen'",
            )
            .bind(v)
            .bind(crate::anlage::ASSET_QUESTION)
            .fetch_optional(ctx.db())
            .await?,
        };
    if let Some((q, w)) = waiting
        && let Ok(mut vs) = serde_json::from_value::<Vorschlag>(w)
    {
        f(&mut vs.erfassung);
        sqlx::query("update rueckfrage set bezug = bezug || jsonb_build_object('waiting', $2::jsonb) where id = $1")
            .bind(q)
            .bind(json(&vs)?)
            .execute(ctx.db())
            .await?;
        return Ok(());
    }
    if let Some(mut vs) = alt.and_then(|x| serde_json::from_value::<Vorschlag>(x).ok()) {
        f(&mut vs.erfassung);
        sqlx::query("update vorgang set vorschlag = $2 where id = $1")
            .bind(v)
            .bind(json(&vs)?)
            .execute(ctx.db())
            .await?;
    }
    Ok(())
}

/// German tax shown by an issuer with the USt-IdNr. of another member state.
async fn tax_of_eu_issuer(ctx: &mut Ctx, f: &Felder) -> Result<bool, Error> {
    Ok(!f.zeilen.iter().all(crate::category_offer::untaxed) && crate::kategorie_vorschlag::eu_issuer(ctx, f).await?)
}

/// Whether the checks `abschliessen` runs once the open question is answered would leave the case
/// without a Vorschlag or held by a finding: an own invoice, a Mahnung, a credit note or another gating
/// finding, German tax of an issuer abroad, an e-invoice due, a duplicate. A missing invoice detail holds
/// only the Vorsteuer there, not the Vorschlag.
pub(crate) async fn held_by_the_checks(ctx: &mut Ctx, v: Uuid, beleg: Uuid, f: &Felder) -> Result<bool, Error> {
    if crate::reading::findings(ctx, f).await?.iter().any(|x| x.code.gates())
        || tax_of_eu_issuer(ctx, f).await?
        || inhaltsdublette(ctx, beleg, f).await?.is_some()
    {
        return Ok(true);
    }
    let p = crate::rechnungspruefung::at_reading(ctx, v, beleg, f, false).await?;
    Ok(p.no_proposal)
}

/// After the Belegdaten of a reading (port, structured E-Rechnung, or a person's answer to a
/// reading question) were written: the Vorschlag (none when `kein_vorschlag`: an own invoice, a
/// Mahnung, a credit note), the state, the duplicate by content, and `case.ready` unless something
/// holds the case for the person (`held`, ADR 0039: a gating check of `reading::apply`, a gating
/// flag of the reading, `reading::flag_gates`, the invoice checks of the capture,
/// `rechnungspruefung::at_reading`) or a duplicate opened its Rückfrage. The codes that hold it are
/// kept with the case (`case.get` `held`). A tax shown without basis gets no Vorschlag from the
/// reading, whose tax would be Vorsteuer: every such issuer is asked who owes the tax, with the
/// answers of his seat (kategorie_vorschlag::steuerschuld_fragen).
pub(crate) async fn abschliessen(
    ctx: &mut Ctx,
    beleg: Uuid,
    v: Uuid,
    felder: &Felder,
    mut held: Vec<String>,
    kein_vorschlag: bool,
    flags: &[crate::reading::FlagCode],
) -> Result<(), Error> {
    // German tax shown by an issuer with the USt-IdNr. of another member state asks the same
    // question as the flag, whatever the reading port said (kb reverse-charge-eingangsleistungen.md,
    // "Rückfragen bei einer Rechnung aus dem Ausland": without an answer the product does not book).
    let steuer_eu = !kein_vorschlag && tax_of_eu_issuer(ctx, felder).await?;
    let ohne_grundlage =
        !kein_vorschlag && (steuer_eu || flags.contains(&crate::reading::FlagCode::TaxShownWithoutBasis));
    if ohne_grundlage {
        held.push(crate::reading::code_of(&crate::reading::FlagCode::TaxShownWithoutBasis));
    }
    held.extend(
        flags
            .iter()
            .filter(|c| crate::reading::flag_gates(**c))
            .map(crate::reading::code_of),
    );
    let pruefung = if kein_vorschlag || ohne_grundlage {
        Default::default()
    } else {
        crate::rechnungspruefung::at_reading(ctx, v, beleg, felder, true).await?
    };
    held.extend(pruefung.held.iter().cloned());
    let vorschlag = if kein_vorschlag {
        einnahme_vorschlag(ctx, beleg, felder).await?
    } else if ohne_grundlage
        || pruefung.no_proposal
        || held
            .iter()
            .any(|h| h == crate::reading::FindingCode::BewirtungFoodStandardRate.as_str())
    {
        None
    } else {
        // What was proposed beside the question this answers.
        let mut with = felder.clone();
        let origin = crate::kategorie_vorschlag::carry(ctx, v, beleg, &mut with).await?;
        let mut vs = vorschlag_aus(beleg, &with);
        if let Some(v) = vs.as_mut() {
            ohne_vorsteuer_fuer_ku(ctx, felder, v).await?;
            if let Some(h) = origin {
                v.herkunft = h;
                v.grund = crate::kategorie_vorschlag::vorschlag_grund(v, ctx.sprache);
            }
            if let Some(a) = &pruefung.e_invoice_answer {
                crate::rechnungspruefung::apply_e_invoice_answer(&mut v.erfassung, a);
            }
        }
        if crate::reading::apply_tip_recipient(ctx, beleg, vs.as_mut().map(|v| &mut v.erfassung)).await? {
            held.retain(|h| h != crate::reading::FindingCode::TipRecipientMissing.as_str());
        }
        vs
    };
    let hat_vorschlag = vorschlag.is_some();
    let zustand = match vorschlag {
        Some(vs) => {
            sqlx::query("update vorgang set vorschlag = $2 where id = $1")
                .bind(v)
                .bind(json(&vs)?)
                .execute(ctx.db())
                .await?;
            zustand_mit_vorschlag(felder)
        }
        None => {
            // One made beside the question does not outlive the Belegdaten it rested on.
            sqlx::query("update vorgang set vorschlag = null where id = $1")
                .bind(v)
                .execute(ctx.db())
                .await?;
            "gelesen"
        }
    };
    zustand_setzen(ctx, v, zustand).await?;
    if kein_vorschlag && hat_vorschlag && crate::reading::open_own_supply_date_question(ctx, v, beleg, felder).await? {
        held.push(crate::reading::OWN_SUPPLY_DATE.into());
    }
    let asset = match kein_vorschlag {
        true => crate::anlage::withdraw(ctx, v).await?,
        false => crate::anlage::asset_guard(ctx, v).await?,
    };
    if asset.is_some() {
        held.push(crate::anlage::ASSET_QUESTION.into());
    }
    if !kein_vorschlag {
        crate::reading::open_defect_question(ctx, v, beleg, flags).await?;
    }
    if ohne_grundlage {
        crate::kategorie_vorschlag::steuerschuld_fragen(ctx, v, felder).await?;
    }
    if let Some(andere) = inhaltsdublette(ctx, beleg, felder).await? {
        rueckfrage_dublette(ctx, v, andere).await?;
        held.push("duplicate".into());
    }
    // A question of the date step holds the case until a person answers it (kb Nummer 5).
    if crate::reading::open_date_question_of(ctx, beleg).await?.is_some() {
        held.push(crate::reading::QUESTION.into());
        zustand_setzen(ctx, v, "rueckfrage").await?;
    }
    held.sort();
    held.dedup();
    set_held(ctx, v, &held).await?;
    if held.is_empty() {
        ctx.emit("case.ready", json!({ "vorgang_id": v, "beleg_id": beleg }));
    }
    Ok(())
}

/// The codes that hold a case only until its question is answered: with no question of the case
/// open any more they release it (`case.get` `held`). The capture gates (reading::flag_hold) stay;
/// a code without a question (a finding, image_part_differs, useful_life_choice, a credit note)
/// holds on.
const QUESTION_HELD: [&str; 10] = [
    crate::reading::QUESTION,
    crate::reading::NOT_A_BELEG,
    crate::reading::OWN_SUPPLY_DATE,
    "other_recipient",
    "duplicate",
    "tax_shown_without_basis",
    "invoice_to_request",
    "description_too_vague",
    crate::rechnungspruefung::E_INVOICE_REQUIRED,
    crate::anlage::ASSET_QUESTION,
];

fn released_by_answers(codes: Vec<String>, question_open: bool) -> Vec<String> {
    if question_open {
        return codes;
    }
    codes
        .into_iter()
        .filter(|c| !QUESTION_HELD.contains(&c.as_str()))
        .collect()
}

/// Drops the codes that held a case only until its question was answered; true when none is left.
async fn release_held(ctx: &mut Ctx, v: Uuid) -> Result<bool, Error> {
    let held: Option<Value> = sqlx::query_scalar("select held from vorgang where id = $1")
        .bind(v)
        .fetch_one(ctx.db())
        .await?;
    let held = held.and_then(|h| serde_json::from_value(h).ok()).unwrap_or_default();
    let held = released_by_answers(held, false);
    set_held(ctx, v, &held).await?;
    Ok(held.is_empty())
}

/// `case.ready` for a case whose last question was answered, when nothing else holds it.
async fn ready_after_answer(ctx: &mut Ctx, v: Uuid) -> Result<(), Error> {
    if offene_rueckfragen(ctx, v).await? > 0 || !release_held(ctx, v).await? {
        return Ok(());
    }
    let beleg: Option<Uuid> = sqlx::query_scalar("select id from beleg where vorgang_id = $1 order by nummer limit 1")
        .bind(v)
        .fetch_optional(ctx.db())
        .await?;
    if let Some(beleg) = beleg {
        ctx.emit("case.ready", json!({ "vorgang_id": v, "beleg_id": beleg }));
    }
    Ok(())
}

/// Keeps the codes that hold a case for the person (`case.get` `held`); none releases it.
pub(crate) async fn set_held(ctx: &mut Ctx, v: Uuid, codes: &[String]) -> Result<(), Error> {
    sqlx::query("update vorgang set held = $2 where id = $1")
        .bind(v)
        .bind((!codes.is_empty()).then(|| json!(codes)))
        .execute(ctx.db())
        .await?;
    Ok(())
}

/// A Kleinunternehmer has no Vorsteuerabzug (§ 15 Abs. 2 Satz 1 Nr. 1, § 19 Abs. 1 UStG; kb
/// umsatzsteuer/kleinunternehmer-19-ustg.md, "Vorsteuer, § 15 UStG"): a tax the invoice shows is
/// part of the expense, the gross amount of that line is booked with VST_KEINE. A line whose tax
/// he owes as the recipient (§ 13b UStG, Erwerb) keeps its key: the tax stands in Kennzahl 46/47
/// or 84/85 without Kennzahl 67 (kb, "Folgen für die Software" 5 and "Anwendung"; Abschnitt 13b.1
/// Abs. 1 Satz 3 UStAE; journal::zulassen books it without the Vorsteuer side).
pub(crate) async fn ohne_vorsteuer_fuer_ku(ctx: &mut Ctx, felder: &Felder, v: &mut Vorschlag) -> Result<(), Error> {
    let Some(d) = felder.belegdatum.as_ref().map(|d| d.wert) else {
        return Ok(());
    };
    let alle: Vec<usize> = (0..v.erfassung.belegdaten.zeilen.len()).collect();
    crate::erfassung::ask_fee_or_tax_free(ctx, d, &mut v.erfassung.belegdaten.zeilen, &alle).await?;
    let regeln = crate::erfassung::zeilen_regeln(ctx, d, &v.erfassung.belegdaten.zeilen).await?;
    // A line without tax whose tax he owes carries the key, not the rate 0 the invoice shows; goods
    // from another member state carry no rate until the person chose it (§ 12 UStG).
    for (z, r) in v.erfassung.belegdaten.zeilen.iter_mut().zip(&regeln) {
        if let Some(r) = r.as_ref().filter(|r| crate::category_offer::recipient_owes(r))
            && z.steuersatz.is_none_or(|s| s.is_zero())
            && z.steuer.is_none_or(|s| s.is_zero())
        {
            (z.steuerschluessel, z.steuersatz, z.steuer) = (Some(r.schluessel.clone()), None, None);
        }
        if r.is_none()
            && z.kategorie.as_deref() == Some(crate::kategorie_vorschlag::GOODS_FROM_EU)
            && z.steuersatz.is_some_and(|s| s.is_zero())
        {
            (z.steuersatz, z.steuer) = (None, None);
        }
    }
    if !crate::regeln::status(ctx, d).await?.kleinunternehmer {
        return Ok(());
    }
    for (z, r) in v.erfassung.belegdaten.zeilen.iter_mut().zip(regeln) {
        let empfaenger = r.is_some_and(|r| r.steuer_schuldet.as_deref() == Some("empfaenger"));
        if z.steuersatz.is_some_and(|s| s > Betrag::ZERO) && !empfaenger {
            crate::reading::line_without_vorsteuer(z);
        }
    }
    Ok(())
}

/// A read Steuernummer that has the format of a USt-IdNr. (rule data `ustid/format`, kb
/// umsatzsteuer/ust-idnr-pruefung.md) is the USt-IdNr.: it moves to `issuer_ust_idnr`, normalised.
async fn ust_idnr_trennen(ctx: &mut Ctx, f: &mut Felder) -> Result<(), Error> {
    let Some(st) = f
        .aussteller_steuernummer
        .as_ref()
        .filter(|_| f.issuer_ust_idnr.is_none())
    else {
        return Ok(());
    };
    let formate = crate::partner::ustid_formate(ctx).await?;
    if crate::partner::format_gueltig(&st.wert, &formate) {
        let st = f.aussteller_steuernummer.take().expect("checked");
        f.issuer_ust_idnr = Some(Feld {
            wert: crate::partner::normalisieren(&st.wert),
            zustand: st.zustand,
        });
    }
    Ok(())
}

/// Whether `beleg.read_again` may still read a Beleg: every answer or failure of the port is an
/// Event; the first is the delivery's reading, each further one a re-read without a result (the
/// Beleg is still unread).
async fn reread_left(ctx: &mut Ctx, beleg: Uuid) -> Result<bool, Error> {
    let max = ctx.services.get::<Grenzen>().map(|g| g.read_again_max).unwrap_or(5);
    Ok(readings(ctx, beleg).await? <= max)
}

async fn readings(ctx: &mut Ctx, beleg: Uuid) -> Result<i64, Error> {
    Ok(sqlx::query_scalar(
        "select count(*) from event where type in ('beleg.reading_failed', 'beleg.reading_outcome')
           and payload->>'beleg_id' = $1",
    )
    .bind(beleg.to_string())
    .fetch_one(ctx.db())
    .await?)
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReadAgainPayload {
    pub beleg_id: Uuid,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct ReadAgain {
    pub beleg_id: Uuid,
    #[serde(rename = "case_id")]
    pub vorgang_id: Option<Uuid>,
    /// The state of the Vorgang after the reading (unchanged `neu` when it failed again).
    #[serde(rename = "state")]
    pub zustand: Option<String>,
    /// The Belegdaten read; none when the reading failed again (the warning says why).
    pub belegdaten: Option<Belegdaten>,
}

/// Reads a stored Beleg again through the reading port: for a Beleg that is still unread, whose
/// reading failed (the provider was busy or unreachable) or found nothing. A resend of the same
/// file is a duplicate; this is the way to have it read.
pub struct BelegReadAgain;

impl Command for BelegReadAgain {
    const NAME: &'static str = "beleg.read_again";
    const DESCRIPTION: &'static str = "Read a Beleg again (neu einlesen, OCR) whose reading failed or found nothing (still unread): through the reading port as at the delivery; the case is then gelesen or has its proposal. A value read wrong is corrected with beleg_data.correct instead. A new reading by a program keeps the holds of the earlier one; only a person releases them.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = ReadAgainPayload;
    type Output = ReadAgain;
    async fn handle(p: ReadAgainPayload, ctx: &mut Ctx) -> Result<ReadAgain, Error> {
        let Some((seiten, vorgang, eigen)): Option<(Vec<Vec<u8>>, Option<Uuid>, bool)> =
            sqlx::query_as("select seiten, vorgang_id, eigenbeleg is not null from beleg where id = $1")
                .bind(p.beleg_id)
                .fetch_optional(ctx.db())
                .await?
        else {
            return Err(not_found("Beleg", "Diesen Beleg"));
        };
        let Ok(port) = ctx.services.get::<Lesung>() else {
            return Err(Error::new(Code::Validation, "this installation has no reading port")
                .de("Diese Installation liest Belege nicht automatisch.")
                .next("Enter the data of the Beleg (buchung.record).")
                .next_de("Erfasse die Daten des Belegs."));
        };
        let gelesen: bool = sqlx::query_scalar("select exists(select 1 from belegdaten where beleg_id = $1)")
            .bind(p.beleg_id)
            .fetch_one(ctx.db())
            .await?;
        if gelesen || eigen || seiten.is_empty() {
            return Err(Error::new(Code::Conflict, "this Beleg has its Belegdaten already")
                .de("Dieser Beleg hat schon Belegdaten.")
                .next("Correct them with beleg_data.correct.")
                .next_de("Korrigiere sie, wenn etwas nicht stimmt."));
        }
        if !reread_left(ctx, p.beleg_id).await? {
            return Err(Error::new(
                Code::Conflict,
                "this Beleg was read again without a result as often as allowed",
            )
            .de("Dieser Beleg wurde so oft wie erlaubt ohne Ergebnis erneut gelesen.")
            .next("Enter the data of the Beleg by hand (beleg_data.correct).")
            .next_de("Daten von Hand erfassen."));
        }
        let belegdaten = mit_port_lesen(ctx, &port, p.beleg_id, vorgang, &seiten, true).await?;
        let zustand = match vorgang {
            Some(v) => {
                sqlx::query_scalar("select zustand from vorgang where id = $1")
                    .bind(v)
                    .fetch_optional(ctx.db())
                    .await?
            }
            None => None,
        };
        Ok(ReadAgain {
            beleg_id: p.beleg_id,
            vorgang_id: vorgang,
            zustand,
            belegdaten,
        })
    }
}

pub async fn vorgang_anlegen(ctx: &mut Ctx, betrieb: Uuid) -> Result<Uuid, Error> {
    let id = Uuid::new_v4();
    sqlx::query(
        "insert into vorgang (mandant_id, id, betrieb_id, zustand, erstellt_am, erstellt_von, geaendert_am)
         values ($1, $2, $3, 'neu', $4, $5, $4)",
    )
    .bind(ctx.target.id())
    .bind(id)
    .bind(betrieb)
    .bind(ctx.now)
    .bind(actor_json(ctx)?)
    .execute(ctx.db())
    .await?;
    Ok(id)
}

/// The Vorschlag a reading allows: a Belegdatum and a Kategorie per line. "Wie bezahlt?" stays
/// open (the person answers it, or it is booked as noch offen). A field still "bitte prüfen" keeps
/// the Vorgang `gelesen` (`zustand_mit_vorschlag`): the Vorschlag preselects, the person checks.
pub fn vorschlag_aus(beleg: Uuid, f: &Felder) -> Option<Vorschlag> {
    if f.zeilen.is_empty() || f.belegdatum.is_none() || keine_buchung(f.belegart.as_ref().map(|b| b.wert)) {
        return None;
    }
    let mut zeilen = f
        .zeilen
        .iter()
        .map(|z| {
            Some(crate::erfassung::ZeileErfassung {
                kategorie: Some(z.kategorie.as_ref()?.wert.clone()),
                netto: z.netto.as_ref().map(|x| x.wert),
                steuersatz: z.steuersatz.as_ref().map(|x| x.wert),
                steuer: z.steuer.as_ref().map(|x| x.wert),
                brutto: z.brutto.as_ref().map(|x| x.wert),
                steuerschluessel: None,
                kostenstelle_id: None,
                leistungsdatum: z.leistungsdatum.as_ref().map(|x| x.wert),
                supply_from: z.supply_from.as_ref().map(|x| x.wert),
                supply_to: z.supply_to.as_ref().map(|x| x.wert),
                mitbenutzung: None,
                wirtschaftsgut: None,
                ..Default::default()
            })
        })
        .collect::<Option<Vec<_>>>()?;
    // A tip is no Entgelt: no Vorsteuer, split like the Bewirtung it belongs to (kb
    // umsatzsteuer/bewirtung-und-gemischt-genutzte-kosten.md, "Buchung mit Trinkgeld").
    if let Some(tip) = f.tip.as_ref().map(|t| t.wert).filter(|t| *t > Betrag::ZERO) {
        zeilen.push(crate::erfassung::ZeileErfassung {
            kategorie: Some(
                zeilen
                    .iter()
                    .find_map(|z| z.kategorie.clone().filter(|k| k == "bewirtung"))
                    .or_else(|| zeilen.first()?.kategorie.clone())?,
            ),
            brutto: Some(tip),
            steuerschluessel: Some("VST_KEINE".into()),
            ..Default::default()
        });
    }
    let bewirtung = match (&f.occasion, &f.participants) {
        (Some(o), Some(p)) if !o.wert.trim().is_empty() && !p.wert.trim().is_empty() => {
            Some(crate::erfassung::Bewirtung {
                anlass: o.wert.clone(),
                teilnehmer: p.wert.split(',').map(|t| t.trim().to_string()).collect(),
                only_drinks: false,
            })
        }
        _ => None,
    };
    let satz = satz(
        f.aussteller.as_ref().map(|a| a.wert.as_str()),
        f.brutto_gesamt(),
        f.waehrung.as_ref().map(|w| w.wert.as_str()),
    );
    // A day read in doubt is not proposed: confirming the Vorschlag runs into the check of the
    // capture, which asks for a look at the Beleg (kb buchfuehrung/belegfunktion-und-aufbewahrung.md,
    // "Datum, dessen Lesart der Beleg nicht festlegt"; Abschnitt 15.2a Abs. 1a Satz 11 UStAE).
    let read = |x: &Option<Feld<NaiveDate>>| x.as_ref().filter(|x| x.zustand == Zustand::Gelesen).map(|x| x.wert);
    Some(Vorschlag {
        satz,
        grund: None,
        herkunft: vec![],
        belegdaten_id: None,
        erfassung: Erfassung {
            auf_berichtigung_warten: false,
            berichtigung_zugang: None,
            prepayment_for: None,
            prepayments: None,
            deducted_on_invoice: None,
            e_rechnung_weg: None,
            self_billing_tax: None,
            input_tax_share: None,
            not_paid_before: false,
            beleg_id: Some(beleg),
            eigenbeleg: None,
            vorgang_id: None,
            betrieb_id: None,
            belegdaten: crate::erfassung::BelegdatenEingabe {
                belegart: f.belegart.as_ref().map(|x| x.wert),
                aussteller: f.aussteller.as_ref().map(|x| x.wert.clone()),
                belegdatum: read(&f.belegdatum),
                // A section over the turn of the year: its day is derived, or asked, at the capture.
                leistungsdatum: read(&f.leistungsdatum).filter(|_| !over_the_year(f)),
                supply_from: read(&f.supply_from),
                // Half a period gives no day (a printed one that does has its Leistungsdatum).
                supply_to: read(&f.supply_to).filter(|_| f.leistungsdatum.is_some() || f.supply_from.is_some()),
                supply_precision: f.supply_precision.as_ref().map(|x| x.wert),
                supply_text: f.supply_text.as_ref().map(|x| x.wert.clone()),
                whole_month: f.whole_month.as_ref().map(|x| x.wert),
                advance_invoice: f.advance_invoice.as_ref().map(|x| x.wert),
                prepaid_credit: f.prepaid_credit.as_ref().map(|x| x.wert),
                issuer_answer: f.issuer_answer.as_ref().map(|x| x.wert),
                rechnungsnummer: f.rechnungsnummer.as_ref().map(|x| x.wert.clone()),
                rechnung_erhalten_am: None,
                received_latest: None,
                brutto: f
                    .brutto
                    .as_ref()
                    .map(|x| x.wert + f.tip.as_ref().map_or(Betrag::ZERO, |t| t.wert.max(Betrag::ZERO))),
                waehrung: f.waehrung.as_ref().map(|x| x.wert.clone()),
                skonto: f.skonto.as_ref().map(|x| x.wert.clone()),
                aussteller_anschrift: f.aussteller_anschrift.as_ref().map(|x| x.wert.clone()),
                aussteller_steuernummer: f.aussteller_steuernummer.as_ref().map(|x| x.wert.clone()),
                issuer_ust_idnr: f.issuer_ust_idnr.as_ref().map(|x| x.wert.clone()),
                issuer_country: f.issuer_country.as_ref().map(|x| x.wert.clone()),
                recipient_ust_idnr: f.recipient_ust_idnr.as_ref().map(|x| x.wert.clone()),
                empfaenger: f.empfaenger.as_ref().map(|x| x.wert.clone()),
                empfaenger_anschrift: f.empfaenger_anschrift.as_ref().map(|x| x.wert.clone()),
                leistung: f.leistung.as_ref().map(|x| x.wert.clone()),
                zeilen,
                positions: None,
                supply_sections: f.supply_sections.clone(),
                read_period_end: None,
                read_period_open: false,
                read_sections: vec![],
                read_by_time: false,
                read_units: vec![],
            },
            erstattung: false,
            refunded_on: None,
            bezahlt: None,
            text: None,
            geschaeftspartner_id: None,
            bewirtung,
            gift: None,
            typical_work_clothing: None,
            gesellschafter_id: None,
            erstattet: None,
            prepaid_period: None,
            paid_in_advance: false,
        },
    })
}

fn over_the_year(f: &Felder) -> bool {
    use chrono::Datelike;
    matches!((&f.supply_from, &f.supply_to), (Some(a), Some(b)) if a.wert.year() != b.wert.year())
}

/// A kind of Beleg the reading proposes no Buchung for: a Mahnung is no invoice and no new
/// claim (kb buchfuehrung/mahnung-und-verzug.md, "Umsatzsteuer"), a credit note corrects an
/// invoice and is recorded with it.
pub fn keine_buchung(b: Option<Belegart>) -> bool {
    matches!(b, Some(Belegart::DunningNotice | Belegart::CreditNote))
}

/// The state of a Vorgang with a Vorschlag: `vorgeschlagen` once no field needs a look, else
/// `gelesen` (the person checks the fields; the Vorschlag preselects the capture).
pub(crate) fn zustand_mit_vorschlag(f: &Felder) -> &'static str {
    if f.zu_pruefen() { "gelesen" } else { "vorgeschlagen" }
}

/// The sentence of a Vorschlag: "Muster GmbH, 34,90 € brutto" in the shared German format (a
/// foreign currency keeps its code).
pub(crate) fn satz(aussteller: Option<&str>, brutto: Option<Betrag>, waehrung: Option<&str>) -> String {
    let betrag = match (brutto, waehrung.filter(|w| *w != "EUR")) {
        (None, _) => return aussteller.unwrap_or("Beleg").to_string(),
        (Some(b), None) => crate::DE.eur(b),
        (Some(b), Some(w)) => crate::DE.eur(b).replace('€', w),
    };
    format!("{}, {betrag} brutto", aussteller.unwrap_or("Beleg"))
}

/// A Vorschlag: the sentence, and the capture that "Passt" books.
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[schemars(rename = "EingangVorschlag")]
pub struct Vorschlag {
    pub satz: String,
    /// Why this is proposed, in one plain line; none for a Vorschlag from the reading alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(rename = "reason")]
    pub grund: Option<String>,
    pub erfassung: Erfassung,
    /// The Belegdaten record the decided Kategorien rest on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub belegdaten_id: Option<Uuid>,
    // Internal: decision port, ADR 0045
    /// Where the Kategorie of each line came from (decision port); `grund` is written from it in
    /// the reader's language. Empty for a Vorschlag from the reading alone.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[serde(rename = "origin")]
    pub herkunft: Vec<Herkunft>,
}

/// Where the Kategorie of a line of a Vorschlag came from.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "quelle", rename_all = "snake_case")]
pub enum Herkunft {
    /// As read from the Beleg.
    Gelesen,
    /// Proposed by the decision port, with the reason codes it named (`gegenpartei`, `text`,
    /// `betrag`).
    Entscheidung {
        #[serde(rename = "reasons")]
        gruende: Vec<String>,
    },
    /// Chosen by the person in the Rückfrage `kategorie_waehlen`.
    Gewaehlt,
    /// The one Kategorie persons booked for this issuer before.
    AsBooked,
}

// ---------- settings ----------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Dubletten {
    Ablehnen,
    Zulassen,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct EingangEinstellungen {
    /// The same pages again: ablehnen (default; no second Beleg) or zulassen (a second, marked).
    pub dubletten: Dubletten,
    /// "Rechnungen liegen mir in der Regel am Rechnungsdatum vor" (default on): a Beleg uploaded
    /// later takes its Belegdatum as the day the invoice reached you, except where that period is
    /// transmitted or the possible periods lie in two calendar years; off, the day is asked
    /// (invoice_receipt.pending). Every change is logged with person and time.
    pub invoice_held_from_invoice_date: bool,
    /// Show the one-time notice on the inbox: the setting gave a Beleg its day and the notice is not
    /// dismissed yet.
    pub invoice_held_notice: bool,
    /// The protocol of invoice_held_from_invoice_date, oldest first: the default at the creation of
    /// the Mandant (or when the setting came, for a Mandant that existed before) and every change.
    pub invoice_held_log: Vec<InvoiceHeldLog>,
}

/// One entry of the protocol of invoice_held_from_invoice_date.
#[derive(Serialize, schemars::JsonSchema, sqlx::FromRow)]
pub struct InvoiceHeldLog {
    pub at: DateTime<Utc>,
    /// Who: the person, or the system for the default set when the setting came.
    pub actor: Value,
    pub value: bool,
    /// default_at_creation, default_at_introduction or changed.
    pub source: String,
}

#[derive(Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EingangEinstellungenSetzen {
    #[serde(default)]
    pub dubletten: Option<Dubletten>,
    #[serde(default)]
    pub invoice_held_from_invoice_date: Option<bool>,
    /// true dismisses the one-time notice of invoice_held_from_invoice_date.
    #[serde(default)]
    pub invoice_held_notice_seen: Option<bool>,
}

pub use decuma_commands::chain::Leer;

async fn einstellungen(ctx: &mut Ctx) -> Result<EingangEinstellungen, Error> {
    let d = dubletten_einstellung(ctx).await?;
    let (on, notice): (bool, bool) = sqlx::query_as(
        "select coalesce((select invoice_held_from_invoice_date from eingang_einstellung), true),
                coalesce((select invoice_held_from_invoice_date and invoice_held_notice_seen_at is null from eingang_einstellung), true)
                  and exists(select 1 from rechnungsbesitz where by_setting)",
    )
    .fetch_one(ctx.db())
    .await?;
    let invoice_held_log = sqlx::query_as("select at, actor, value, source from invoice_held_setting_log order by nr")
        .fetch_all(ctx.db())
        .await?;
    Ok(EingangEinstellungen {
        dubletten: serde_json::from_value(Value::String(d)).map_err(internal)?,
        invoice_held_from_invoice_date: on,
        invoice_held_notice: notice,
        invoice_held_log,
    })
}

pub struct Einstellungen;

impl Command for Einstellungen {
    const NAME: &'static str = "inbox.settings";
    const DESCRIPTION: &'static str = "The settings of the inbox: what happens to the same file sent twice, and whether invoices are held from their invoice date (invoice_held_from_invoice_date) with its one-time notice.";
    const KIND: Kind = Kind::Query;
    type Payload = Leer;
    type Output = EingangEinstellungen;
    async fn handle(_: Leer, ctx: &mut Ctx) -> Result<EingangEinstellungen, Error> {
        einstellungen(ctx).await
    }
}

pub struct EinstellungenSetzen;

impl Command for EinstellungenSetzen {
    const NAME: &'static str = "inbox.set_settings";
    const FREIGABEKLASSE: Option<decuma_commands::Freigabeklasse> =
        Some(decuma_commands::Freigabeklasse::Administration);
    const DESCRIPTION: &'static str = "Set the inbox settings; a field left out keeps its value. dubletten: ablehnen (no second Beleg) or zulassen (a second Beleg, marked). invoice_held_from_invoice_date: the standing declaration that invoices are held from their invoice date (off: the day is asked for every Beleg uploaded later; a day already given stays). invoice_held_notice_seen: true dismisses its one-time notice.";
    type Payload = EingangEinstellungenSetzen;
    type Output = EingangEinstellungen;
    async fn handle(p: EingangEinstellungenSetzen, ctx: &mut Ctx) -> Result<EingangEinstellungen, Error> {
        let dubletten = match &p.dubletten {
            Some(d) => Some(json(d)?.as_str().unwrap_or("ablehnen").to_string()),
            None => None,
        };
        // A change of invoice_held_from_invoice_date is logged with person and time (GoBD Rz. 111).
        if let Some(v) = p.invoice_held_from_invoice_date
            && v != crate::rechnungsbesitz::held_from_invoice_date(ctx).await?
        {
            sqlx::query(
                "insert into invoice_held_setting_log (mandant_id, at, actor, value, source) values ($1, $2, $3, $4, 'changed')",
            )
            .bind(ctx.target.id())
            .bind(ctx.now)
            .bind(crate::actor_json(ctx)?)
            .bind(v)
            .execute(ctx.db())
            .await?;
        }
        sqlx::query(
            "insert into eingang_einstellung (mandant_id, dubletten, geaendert_am, invoice_held_from_invoice_date, invoice_held_notice_seen_at)
             values ($1, coalesce($2, 'ablehnen'), $3, coalesce($4, true), case when $5 then $3 end)
             on conflict (mandant_id) do update set
               dubletten = coalesce($2, eingang_einstellung.dubletten),
               invoice_held_from_invoice_date = coalesce($4, eingang_einstellung.invoice_held_from_invoice_date),
               invoice_held_notice_seen_at = case when $5 then coalesce(eingang_einstellung.invoice_held_notice_seen_at, $3)
                                                  else eingang_einstellung.invoice_held_notice_seen_at end,
               geaendert_am = excluded.geaendert_am",
        )
        .bind(ctx.target.id())
        .bind(dubletten)
        .bind(ctx.now)
        .bind(p.invoice_held_from_invoice_date)
        .bind(p.invoice_held_notice_seen == Some(true))
        .execute(ctx.db())
        .await?;
        einstellungen(ctx).await
    }
}

// ---------- reading the Eingang ----------

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
#[schemars(rename = "EingangSchritt")]
pub struct Schritt {
    /// erfassen, pruefen, buchen, beantworten, korrigieren, retire_duplicate (case.get: the
    /// Vorgang's line was read twice, `duplicate_of`) or keiner.
    pub code: String,
    pub text: String,
}

pub(crate) fn naechster_schritt(zustand: &str, s: Sprache) -> Schritt {
    let (code, en, de) = match zustand {
        "neu" => ("erfassen", "Capture the Beleg.", "Erfasse den Beleg."),
        "gelesen" => ("pruefen", "Check the fields read.", "Prüfe die gelesenen Felder."),
        "vorgeschlagen" => (
            "buchen",
            "Check the Vorschlag and book it.",
            "Prüfe den Vorschlag und buche ihn.",
        ),
        "rueckfrage" => ("beantworten", "Answer the Rückfrage.", "Beantworte die Rückfrage."),
        "gebucht" => (
            "korrigieren",
            "Booked; correct it if something is wrong.",
            "Gebucht; korrigiere, wenn etwas nicht stimmt.",
        ),
        _ => ("keiner", "Nothing to do.", "Nichts zu tun."),
    };
    Schritt {
        code: code.into(),
        text: s.pick(en, de).into(),
    }
}

/// The open Rückfrage of a row: answered with `command` (question.answer takes `question_id` and
/// one of `answers`; bank_transaction.clarify the Bankumsatz and one of `answers`).
#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct OpenQuestion {
    pub question_id: Uuid,
    pub kind: String,
    /// The answer codes.
    pub answers: Vec<String>,
    pub command: String,
}

/// The Command that answers an open Rückfrage of this kind: question.answer, unless another
/// Command takes the details of the answer.
pub(crate) fn answered_by(art: &str) -> &'static str {
    match art {
        "bankumsatz_ohne_beleg" => "bank_transaction.clarify",
        "kurs_fehlt" => "exchange_rate.record",
        "buchungstag_fehlt" => "bank_transaction.set_posting_date",
        "anfangsdatum_fehlt" => "bank_import.set_start_date",
        "bankumsaetze_vorgelegt" => "bank_transaction.decide_held_back",
        "fixkosten_betrag_weicht_ab" => "recurring_expense.clarify_deviation",
        "fixkosten_angabe_fehlt" => "recurring_expense.supplement_inputs",
        _ => "question.answer",
    }
}

/// An open Rückfrage as SQL hands it over: `jsonb_build_object('id', r.id, 'art', r.art,
/// 'antworten', r.antworten)`.
pub(crate) fn open_question(v: Option<Value>) -> Option<OpenQuestion> {
    let v = v?;
    let art = v["art"].as_str()?.to_string();
    Some(OpenQuestion {
        question_id: v["id"].as_str()?.parse().ok()?,
        answers: v["antworten"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|a| a.as_str().map(String::from))
            .collect(),
        command: answered_by(&art).into(),
        kind: art,
    })
}

/// The SQL of [`open_question`] for the oldest open Rückfrage of the Vorgang `vorgang`, of the same
/// instant the one with the smallest id, the question about an asset last (the recipient decides first
/// whether the Beleg counts at all). `hidden`: an SQL array of question ids the caller does not see.
pub(crate) fn open_question_sql(vorgang: &str, hidden: &str) -> String {
    format!(
        "(select jsonb_build_object('id', r.id, 'art', r.art, 'antworten', r.antworten) from rueckfrage r
           where r.vorgang_id = {vorgang} and r.zustand = 'offen' and not r.id = any({hidden}) order by r.erstellt_am, r.art = 'asset_or_consumption', r.id limit 1)"
    )
}

#[derive(Clone, Serialize, schemars::JsonSchema)]
pub struct Vorgangszeile {
    #[serde(rename = "case_id")]
    pub vorgang_id: Uuid,
    #[serde(rename = "state")]
    pub zustand: String,
    /// One line: Aussteller and Belegdatum, or the day the Beleg arrived.
    pub zeile: String,
    #[serde(rename = "amount")]
    pub betrag: Option<Betrag>,
    /// ISO 4217 code of `betrag` where the Beleg is not in euro (the amount stays in its currency).
    #[serde(rename = "currency", alias = "waehrung")]
    pub waehrung: Option<String>,
    #[serde(rename = "next_step")]
    pub naechster_schritt: Schritt,
    #[serde(rename = "created_at")]
    pub erstellt_am: DateTime<Utc>,
    #[serde(rename = "question_open")]
    pub rueckfrage_offen: bool,
    /// The open Rückfrage, the oldest of several: its id, answer codes and the Command that answers it.
    pub question: Option<OpenQuestion>,
    pub beleg_ids: Vec<Uuid>,
    #[serde(rename = "created_by")]
    pub erstellt_von: Value,
    /// The Kategorie of the first line of the Belegdaten, else of the Vorschlag (category.list
    /// names it).
    #[serde(rename = "category")]
    pub kategorie: Option<String>,
    /// How it came in: upload (the app), email, bank (a Bankumsatz or a bank file), api (API or
    /// webhook), created (made in Decuma itself, such as an issued Rechnung).
    pub quelle: Option<String>,
    /// Of a proposal: the fingerprint of it and of the Belegdaten it rests on, for `seen` of an item
    /// of command.batch with buchung.record.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seen: Option<String>,
}

const EINGANG: Spalten = Spalten {
    text: &["zeile"],
    datum: Some("created_at"),
    kategorien: &["state", "quelle", "category"],
    sortierbar: &["created_at", "amount", "state"],
    csv: Some(&[
        "case_id",
        "state",
        "zeile",
        "amount",
        "currency",
        "created_at",
        "question_open",
        "category",
        "quelle",
    ]),
};

type VorgangRow = (
    Uuid,
    String,
    DateTime<Utc>,
    Value,
    Option<Vec<Uuid>>,
    Option<Value>,
    Option<DateTime<Utc>>,
    bool,
    Option<Value>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<Betrag>,
    Option<Value>,
    Option<Value>,
);

impl Felder {
    /// The gross amount: as read for the whole Beleg, else the sum of its lines. A line with a net
    /// amount and a rate but no tax counts with the tax the Buchung computes: per Beleg and rate,
    /// not per line (Abschnitt 14.5 Abs. 20 Satz 2 and 3 UStAE; `journal::je_rechnung`); none where
    /// the recipient owes it. A line that names no rate counts net. None when no line says more.
    pub fn brutto_gesamt(&self) -> Option<Betrag> {
        if let Some(b) = &self.brutto {
            return Some(b.wert);
        }
        let (mut total, mut stated) = (Betrag::ZERO, false);
        let mut net: BTreeMap<Betrag, Betrag> = BTreeMap::new();
        for z in &self.zeilen {
            let w = |f: &Option<Feld<Betrag>>| f.as_ref().map(|x| x.wert);
            let owed = z
                .kategorie
                .as_ref()
                .is_some_and(|k| crate::regeln::recipient_owes(&k.wert));
            total += match (w(&z.brutto), w(&z.netto), w(&z.steuer), w(&z.steuersatz)) {
                (Some(b), ..) => b,
                (None, Some(n), Some(s), _) => n + s,
                (None, Some(n), None, _) if owed => n,
                (None, Some(n), None, Some(rate)) => {
                    *net.entry(rate).or_default() += n;
                    n
                }
                (None, n, ..) => {
                    total += n.unwrap_or_default();
                    continue;
                }
            };
            stated = true;
        }
        total += net
            .iter()
            .map(|(rate, n)| crate::regeln::steuer_aus_netto(*n, *rate))
            .sum::<Betrag>();
        stated.then_some(total)
    }
}

/// What a Vorgang about a Bankumsatz says about it: payer or payee, amount and day, as the
/// Rückfrage recorded them (`wer`, `betrag`, `datum`); older rows carry only the finished line.
fn umsatz_bezug(bezug: &Value) -> Option<(String, Betrag, chrono::NaiveDate)> {
    Some((
        bezug["wer"].as_str()?.to_string(),
        bezug["betrag"].as_str()?.parse().ok()?,
        bezug["datum"].as_str()?.parse().ok()?,
    ))
}

/// "Musterbank, -50,00 € vom 27.02.2026", in the language of the caller.
fn umsatz_zeile(s: Sprache, wer: &str, betrag: Betrag, tag: chrono::NaiveDate) -> String {
    format!("{wer}, {} {} {}", s.eur(betrag), s.pick("of", "vom"), s.tag(tag))
}

/// What waits for a person comes first: Rückfrage, new, read, Vorschlag; booked and closed last.
fn rang(zustand: &str) -> u8 {
    match zustand {
        "rueckfrage" => 0,
        "neu" => 1,
        "gelesen" => 2,
        "vorgeschlagen" => 3,
        "gebucht" => 4,
        _ => 5,
    }
}

/// Read once per query: attention.list reads the Rückfragen and the open Belege (#31).
async fn vorgangszeilen(ctx: &mut Ctx) -> Result<Vec<Vorgangszeile>, Error> {
    const KEY: &str = "decuma_buchhaltung::eingang::vorgangszeilen";
    if let Some(z) = ctx.memo::<Vec<Vorgangszeile>>(KEY) {
        return Ok((*z).clone());
    }
    let z = vorgangszeilen_lesen(ctx).await?;
    ctx.memo_put(KEY.into(), z.clone());
    Ok(z)
}

async fn vorgangszeilen_lesen(ctx: &mut Ctx) -> Result<Vec<Vorgangszeile>, Error> {
    // Of a payroll Beleg or Buchung in a case, and of a bank statement (`auszuege`: what was read from
    // it), nothing shows without "Sieht Lohn".
    let verborgen: Vec<Uuid> = decuma_mandant::richtlinie::lohn_verborgen(ctx)
        .await?
        .into_keys()
        .collect();
    let auszuege: Vec<Uuid> = decuma_mandant::richtlinie::auszuege_verborgen(ctx)
        .await?
        .into_iter()
        .collect();
    // The Belege of a Vorgang as case.get reads them: delivered to it, or cited by its Buchung.
    let rows: Vec<VorgangRow> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "with alle_belege as (select vorgang_id as vorgang, id from beleg where vorgang_id is not null
           union select b.vorgang_id, bb.beleg_id from buchung_beleg bb join buchung b on b.id = bb.buchung_id where b.vorgang_id is not null),
         vorgang_beleg as (select vorgang, id from alle_belege where not id = any($1))
         select v.id, v.zustand, v.erstellt_am, v.erstellt_von,
           (select array_agg(b.id order by b.nummer) from beleg b where b.id in (select vb.id from vorgang_beleg vb where vb.vorgang = v.id)),
           (select d.felder from beleg b join belegdaten d on d.beleg_id = b.id where b.id in (select vb.id from vorgang_beleg vb where vb.vorgang = v.id)
             and not b.id = any($2) order by d.erfasst_am desc, d.nr desc limit 1),
           (select min(b.eingang_am) from beleg b where b.id in (select vb.id from vorgang_beleg vb where vb.vorgang = v.id)),
           exists(select 1 from rueckfrage r where r.vorgang_id = v.id and r.zustand = 'offen'),
           (select r.bezug from rueckfrage r where r.vorgang_id = v.id and r.bezug is not null and not r.id = any($1 || $2) order by r.erstellt_am limit 1),
           (select b.text from buchung b where b.vorgang_id = v.id and b.storno_von is null and not b.id = any($1) order by b.nummer limit 1),
           case when exists(select 1 from bankumsatz_vorgang u where u.vorgang_id = v.id) then 'bank' else
             (select case when e.id is null then 'created' when e.kanal = 'app' then 'upload' when e.kanal = 'email' then 'email'
                when e.kanal = 'datei_import' then 'bank' else 'api' end
              from beleg b left join einlieferung e on e.id = b.einlieferung_id where b.id in (select vb.id from vorgang_beleg vb where vb.vorgang = v.id) order by b.nummer limit 1) end,
           case when v.vorschlag is not null and cardinality($1 || $2) > 0
               and coalesce((v.vorschlag->'erfassung'->>'beleg_id')::uuid = any($1 || $2),
                 exists(select 1 from alle_belege a where a.vorgang = v.id and a.id = any($1 || $2))) then null
             else coalesce(v.vorschlag->'erfassung'->'belegdaten'->'rows'->0->>'category', v.vorschlag->'erfassung'->'belegdaten'->'zeilen'->0->>'kategorie') end,
           -- The gross amount where the Belegdaten carry none (lines typed net): the lines of the first
           -- standing Buchung without a tax role are the Gegenkonto, the amount owed or paid (also under
           -- reverse charge); a Buchung without roles counts its Soll side.
           (select case when bool_or(z.rolle is not null) then sum(z.betrag) filter (where z.rolle is null)
      else sum(z.betrag) filter (where z.seite = 'soll') end
    from buchungszeile z where z.buchung_id = (select b.id from buchung b where b.vorgang_id = v.id and b.storno_von is null and not b.id = any($1)
      and not exists (select 1 from buchung s where s.storno_von = b.id) order by b.nummer limit 1)),
           {}, {}
         from vorgang v order by v.erstellt_am desc, v.id",
        open_question_sql("v.id", "$1 || $2"),
        crate::batch::SEEN
    )))
    .bind(&verborgen)
    .bind(&auszuege)
    .fetch_all(ctx.db())
    .await?;
    let s = ctx.sprache;
    let zone = ctx.zeitzone();
    let mut zeilen: Vec<Vorgangszeile> = rows
        .into_iter()
        .map(
            |(
                id,
                zustand,
                erstellt_am,
                erstellt_von,
                belege,
                felder,
                eingang,
                offen,
                bezug,
                buchungstext,
                quelle,
                vorgeschlagen,
                gebucht_brutto,
                frage,
                shown,
            )| {
                let f: Felder = felder.and_then(|v| serde_json::from_value(v).ok()).unwrap_or_default();
                let tag = zone.tag(eingang.unwrap_or(erstellt_am));
                let bz = bezug.unwrap_or(Value::Null);
                let um = umsatz_bezug(&bz);
                let zeile = match (&f.aussteller, &f.belegdatum) {
                    (Some(a), Some(d)) => format!("{}, {}", a.wert, s.tag(d.wert)),
                    (Some(a), None) => a.wert.clone(),
                    _ if buchungstext.is_some() => buchungstext.clone().unwrap_or_default(),
                    _ if um.is_some() => um
                        .as_ref()
                        .map(|(w, b, d)| umsatz_zeile(s, w, *b, *d))
                        .unwrap_or_default(),
                    _ if bz["zeile"].is_string() => bz["zeile"].as_str().unwrap_or_default().to_string(),
                    _ => s
                        .pick(
                            &format!("Beleg of {}", s.tag(tag)),
                            &format!("Beleg vom {}", s.tag(tag)),
                        )
                        .to_string(),
                };
                Vorgangszeile {
                    vorgang_id: id,
                    naechster_schritt: naechster_schritt(&zustand, s),
                    zustand,
                    zeile,
                    betrag: f
                        .brutto_gesamt()
                        .or_else(|| bz["betrag"].as_str().and_then(|b| b.parse().ok()))
                        .or(gebucht_brutto),
                    waehrung: f.waehrung.map(|w| w.wert).filter(|w| w != "EUR"),
                    erstellt_am,
                    rueckfrage_offen: offen,
                    question: open_question(frage),
                    beleg_ids: belege.unwrap_or_default(),
                    erstellt_von,
                    kategorie: f
                        .zeilen
                        .first()
                        .and_then(|z| z.kategorie.as_ref())
                        .map(|k| k.wert.clone())
                        .or(vorgeschlagen),
                    quelle,
                    seen: shown.as_ref().map(decuma_commands::batch::seen),
                }
            },
        )
        .collect();
    // A case of nothing but payroll, and that of a Bankumsatz paying it, only with "Sieht Lohn" (the
    // filter of every read).
    let hidden = decuma_mandant::richtlinie::lohn_verborgen(ctx).await?;
    zeilen.retain(|z| !hidden.contains_key(&z.vorgang_id));
    // Stable: within a state the newest Vorgang stays first.
    zeilen.sort_by_key(|z| rang(&z.zustand));
    Ok(zeilen)
}

pub struct EingangListe;

impl Command for EingangListe {
    const NAME: &'static str = "inbox.list";
    const DESCRIPTION: &'static str = "The inbox: the cases with state, one line, amount and the next step; unless sorted, what waits for a person comes first (question, new, read, proposal), then booked and closed, the newest first within each.";
    const KIND: Kind = Kind::Query;
    const COLUMNS: Option<&'static decuma_commands::liste::Spalten> = Some(&EINGANG);
    type Payload = Listenabfrage;
    type Output = Liste<Vorgangszeile>;
    async fn handle(q: Listenabfrage, ctx: &mut Ctx) -> Result<Liste<Vorgangszeile>, Error> {
        betrieb(ctx, None).await?;
        let z = vorgangszeilen(ctx).await?;
        q.anwenden(z, &EINGANG)
    }
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Zahlen {
    /// Vorgänge neither gebucht nor erledigt.
    pub offen: i64,
    /// Of those, the ones with an open Rückfrage.
    #[serde(rename = "questions")]
    pub rueckfragen: i64,
}

pub struct Zaehler;

impl Command for Zaehler {
    const NAME: &'static str = "inbox.count";
    const DESCRIPTION: &'static str = "The count of the inbox: open cases and those with an open question.";
    const KIND: Kind = Kind::Query;
    type Payload = Leer;
    type Output = Zahlen;
    async fn handle(_: Leer, ctx: &mut Ctx) -> Result<Zahlen, Error> {
        // The cases inbox.list shows.
        let verborgen: Vec<Uuid> = decuma_mandant::richtlinie::lohn_verborgen(ctx)
            .await?
            .into_keys()
            .collect();
        let (offen, rueckfragen): (i64, i64) = sqlx::query_as(
            "select count(*), count(*) filter (where exists(select 1 from rueckfrage r where r.vorgang_id = v.id and r.zustand = 'offen'))
             from vorgang v where zustand not in ('gebucht', 'erledigt_ohne_buchung') and not v.id = any($1)",
        )
        .bind(verborgen)
        .fetch_one(ctx.db())
        .await?;
        Ok(Zahlen { offen, rueckfragen })
    }
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct SeiteInfo {
    pub hash: String,
    #[serde(rename = "media_type")]
    pub medientyp: String,
    #[serde(rename = "size")]
    pub groesse: i64,
    /// SHA-256 of the prepared copy the reading port receives, hex; the page's own
    /// hash when nothing was prepared.
    pub content_hash: String,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Beleg {
    pub beleg_id: Uuid,
    #[serde(rename = "number")]
    pub nummer: i64,
    /// SHA-256 over the ordered page hashes, hex.
    pub identitaet: String,
    pub eingang_am: DateTime<Utc>,
    #[serde(rename = "pages")]
    pub seiten: Vec<SeiteInfo>,
    pub eigenbeleg: Option<Value>,
    pub dublette_von: Option<Uuid>,
    #[serde(rename = "replaced")]
    pub ersetzt: Vec<Uuid>,
    #[serde(rename = "case_id")]
    pub vorgang_id: Option<Uuid>,
    /// The current record.
    pub belegdaten: Option<Belegdaten>,
    /// Every record, newest first.
    #[serde(rename = "history")]
    pub verlauf: Vec<Belegdaten>,
    /// The day the invoice reached the Unternehmer, where one is decided: by an answer or by the
    /// setting invoice_held_from_invoice_date, with the earlier day after a change and the period.
    pub receipt_day: Option<crate::rechnungsbesitz::ReceiptDay>,
    pub buchungen: Vec<Uuid>,
    /// Booked without Vorsteuer, waiting for the corrected invoice: the missing details.
    pub wartet_auf_berichtigung: Option<String>,
    /// Still unread while the installation has a reading port: `beleg.read_again` may read it.
    pub can_read_again: bool,
    /// How the last reading failed, while the Beleg is unread: `retryable` (the provider could not
    /// answer then; reading it again may succeed) or `final`.
    pub reading_failure: Option<String>,
    /// What the last reading of the port told beside the fields (`filled`, `question`,
    /// `not_a_beleg`, `recapture`, `flagged`); null without a reading.
    pub reading_outcome: Option<crate::reading::ReadingOutcome>,
    /// The Hinweise of a read Beleg: the flags of its reading and the findings of the checks on
    /// its current Belegdaten.
    pub hints: Vec<crate::reading::Hint>,
    /// Whether the Beleg is an E-Rechnung (read from structured data of a standard profile) or a
    /// sonstige Rechnung, with the profile of a structured file and the validation report of a
    /// file that failed the syntax or schema check.
    pub e_invoice: crate::erechnung_lesen::EInvoice,
    /// A received credit note: its kind and the invoice it corrects; null for any other Beleg.
    pub credit_note: Option<crate::gutschrift::CreditNoteInfo>,
}

/// The Event that keeps the E-Rechnung status of a Beleg read from a structured file.
pub const E_INVOICE_EVENT: &str = "beleg.e_invoice";

type BelegRow = (
    Uuid,
    i64,
    Vec<u8>,
    DateTime<Utc>,
    Vec<Vec<u8>>,
    Option<Value>,
    Option<Uuid>,
    Vec<Uuid>,
    Option<Uuid>,
    Option<Value>,
    Option<Value>,
);

/// Extension point: whether `beleg.read_again` would read for this caller now. A build that
/// installs its reading port per Command (behind a feature flag, a balance or a limit) answers it;
/// without one, the installation reads when it has a reading port.
pub trait ReadingCheck: Send + Sync {
    fn offered<'a>(&'a self, ctx: &'a mut Ctx) -> BoxFuture<'a, Result<bool, Error>>;
}

/// The service that carries a build's `ReadingCheck`.
#[derive(Clone)]
pub struct ReadingOffered(pub std::sync::Arc<dyn ReadingCheck>);

/// Whether reading a Beleg again is offered: `can_read_again` and the hint on a duplicate.
async fn reading_offered(ctx: &mut Ctx) -> Result<bool, Error> {
    match ctx.services.get::<ReadingOffered>() {
        Ok(c) => c.0.offered(ctx).await,
        Err(_) => Ok(ctx.services.get::<Lesung>().is_ok()),
    }
}

pub(crate) async fn beleg_lesen(ctx: &mut Ctx, id: Uuid) -> Result<Beleg, Error> {
    let verborgen = decuma_mandant::richtlinie::lohn_verborgen(ctx).await?;
    if verborgen.contains_key(&id) {
        return Err(not_found("Beleg", "Diesen Beleg"));
    }
    let row: Option<BelegRow> = sqlx::query_as(
        "select id, nummer, identitaet, eingang_am, seiten, eigenbeleg, dublette_von, ersetzt, vorgang_id,
           (select payload->'outcome' from event where type = 'beleg.reading_outcome' and payload->>'beleg_id' = $1::text
            order by seq desc limit 1),
           coalesce((select payload->'e_invoice' from event where type = 'beleg.e_invoice' and payload->>'beleg_id' = $1::text
            order by seq desc limit 1),
             case when exists(select 1 from belegdaten where beleg_id = $1 and quelle = 'struktur')
               then jsonb_build_object('is_e_invoice', true, 'classification', 'e_rechnung') end)
         from beleg where id = $1",
    )
    .bind(id)
    .fetch_optional(ctx.db())
    .await?;
    let (
        beleg_id,
        nummer,
        identitaet,
        eingang_am,
        seiten,
        eigenbeleg,
        dublette_von,
        ersetzt,
        vorgang_id,
        outcome,
        status,
    ) = row.ok_or_else(|| not_found("Beleg", "Diesen Beleg"))?;
    let e_invoice = status
        .and_then(|s| serde_json::from_value(s).ok())
        .unwrap_or_else(crate::erechnung_lesen::EInvoice::none);
    let reading_outcome: Option<crate::reading::ReadingOutcome> = outcome.and_then(|o| serde_json::from_value(o).ok());
    let mut info = vec![];
    for h in &seiten {
        let (medientyp, groesse, prepared): (String, i64, Option<Vec<u8>>) =
            sqlx::query_as("select medientyp, groesse, prepared_hash from datei where hash = $1")
                .bind(h)
                .fetch_one(ctx.db())
                .await?;
        info.push(SeiteInfo {
            hash: hex::encode(h),
            medientyp,
            groesse,
            content_hash: hex::encode(prepared.as_ref().unwrap_or(h)),
        });
    }
    let verlauf = verlauf(ctx, beleg_id).await?;
    let mut buchungen: Vec<Uuid> =
        sqlx::query_scalar("select buchung_id from buchung_beleg where beleg_id = $1 order by hinzugefuegt_am")
            .bind(beleg_id)
            .fetch_all(ctx.db())
            .await?;
    buchungen.retain(|b| !verborgen.contains_key(b));
    let wartet_auf_berichtigung: Option<String> =
        sqlx::query_scalar("select fehlend from berichtigung_erwartet where beleg_id = $1 and zugang is null")
            .bind(beleg_id)
            .fetch_optional(ctx.db())
            .await?;
    let unread = verlauf.is_empty() && eigenbeleg.is_none() && !seiten.is_empty();
    let reading_failure: Option<bool> = if unread {
        sqlx::query_scalar(
            "select (payload->>'retryable')::boolean from event
             where type = 'beleg.reading_failed' and payload->>'beleg_id' = $1 order by seq desc limit 1",
        )
        .bind(beleg_id.to_string())
        .fetch_optional(ctx.db())
        .await?
    } else {
        None
    };
    let gelesen = verlauf.iter().any(|d| d.quelle != "person");
    let findings = match verlauf.first() {
        Some(d) if gelesen => crate::reading::findings(ctx, &d.felder).await?,
        _ => vec![],
    };
    let mut hints = crate::reading::hints(
        reading_outcome.as_ref(),
        verlauf.first().map(|d| &d.felder),
        &findings,
        ctx.sprache,
    );
    if let Some(d) = verlauf.first()
        && let Ok(f) = serde_json::to_value(&d.felder)
        && crate::supply_date::stored_span(&f) == crate::supply_date::Span::Month
    {
        for paid in crate::zahlung::assumed_periods(ctx, &buchungen).await? {
            let (en, de) = crate::supply_date::assumed_period_text(paid);
            hints.push(crate::reading::Hint {
                code: "supply_period_assumed".into(),
                field: Some("leistungsdatum".into()),
                text: ctx.sprache.pick(&en, &de).into(),
            });
        }
    }
    // What was read from a bank statement may hold its payroll lines (as its file does): the Beleg says
    // that it is withheld.
    let auszug = decuma_mandant::richtlinie::auszuege_verborgen(ctx)
        .await?
        .contains(&beleg_id);
    let (verlauf, reading_outcome, hints) = if auszug {
        info.clear();
        let hint = crate::reading::Hint {
            code: "payroll_withheld".into(),
            field: None,
            text: ctx
                .sprache
                .pick(
                    "This bank statement may hold payroll; its pages and data need the right \"Sees payroll\". Its lines are the Bankumsätze.",
                    "Dieser Kontoauszug kann Lohn enthalten; seine Seiten und Daten brauchen das Recht „Sieht Lohn“. Seine Zeilen stehen bei den Bankumsätzen.",
                )
                .into(),
        };
        (vec![], None, vec![hint])
    } else {
        (verlauf, reading_outcome, hints)
    };
    let credit_note = match verlauf.first() {
        Some(d) if d.felder.belegart.as_ref().map(|b| b.wert) == Some(Belegart::CreditNote) => {
            Some(crate::gutschrift::info(ctx, beleg_id, vorgang_id, &d.felder).await?)
        }
        _ => None,
    };
    Ok(Beleg {
        reading_outcome,
        hints,
        e_invoice,
        credit_note,
        can_read_again: unread && reading_offered(ctx).await? && reread_left(ctx, beleg_id).await?,
        reading_failure: reading_failure.map(|r| if r { "retryable" } else { "final" }.into()),
        wartet_auf_berichtigung,
        beleg_id,
        nummer,
        identitaet: hex::encode(identitaet),
        eingang_am,
        seiten: info,
        eigenbeleg,
        dublette_von,
        ersetzt,
        vorgang_id,
        belegdaten: verlauf.first().cloned(),
        verlauf,
        receipt_day: crate::rechnungsbesitz::receipt_day(ctx, beleg_id).await?,
        buchungen,
    })
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BelegId {
    pub beleg_id: Uuid,
}

pub struct BelegLesen;

impl Command for BelegLesen {
    const NAME: &'static str = "beleg.get";
    const DESCRIPTION: &'static str = "Read a Beleg: its pages, its Belegdaten with every earlier reading, whether it is an E-Rechnung (with the report of a failed check), a credit note's kind and the invoice it corrects, its case and Buchungen.";
    const KIND: Kind = Kind::Query;
    type Payload = BelegId;
    type Output = Beleg;
    async fn handle(p: BelegId, ctx: &mut Ctx) -> Result<Beleg, Error> {
        beleg_lesen(ctx, p.beleg_id).await
    }
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "EingangRueckfrage")]
pub struct Rueckfrage {
    #[serde(rename = "question_id")]
    pub rueckfrage_id: Uuid,
    #[serde(rename = "kind")]
    pub art: String,
    #[serde(rename = "question")]
    pub frage: String,
    pub antworten: Vec<Schritt>,
    /// The Command that answers it (question.answer with question_id and an answer code, or the
    /// Command that takes the details of the answer).
    pub command: String,
    /// offen, beantwortet or zurueckgezogen.
    #[serde(rename = "state")]
    pub zustand: String,
    #[serde(rename = "answer")]
    pub antwort: Option<String>,
    pub andere_beleg_id: Option<Uuid>,
    /// The lines held back by an import (Rückfrage `bankumsaetze_vorgelegt`).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[serde(rename = "rows")]
    pub zeilen: Vec<crate::bank::VorgelegteZeile>,
    /// kurs_fehlt: the currency and month (YYYY-MM) whose rate is missing; answered with
    /// exchange_rate.record and this rueckfrage_id.
    #[serde(rename = "currency", alias = "waehrung")]
    pub waehrung: Option<String>,
    #[serde(rename = "month")]
    pub monat: Option<String>,
    // Internal: the decision port of ADR 0045.
    /// bankumsatz_ohne_beleg and kategorie_waehlen: the answer the decision port proposes
    /// with its reason in the reader's language; it takes effect only when the person
    /// answers with it (bank_transaction.clarify with the Eigenbeleg, question.answer).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(rename = "proposal")]
    pub vorschlag: Option<AntwortVorschlag>,
    /// reading_question: the Belegdaten field the answer is written to.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
    /// reading_question: the answer is typed in (`question.answer` with the text as `answer`).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub free_text: bool,
    /// reading_question: the answer the reading proposes, to preselect.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub proposed_answer: Option<String>,
    /// A question whose answers are choices: each answer code with the inputs it takes
    /// (`question.answer` `inputs`).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub choices: Vec<ChoiceOut>,
    /// What the proposal of an input holds for.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// A warning that stays at the Beleg whatever the answer.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct ChoiceOut {
    pub code: String,
    pub text: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub inputs: Vec<crate::reading::ChoiceInput>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct AntwortVorschlag {
    /// The answer code to preselect: kein_beleg or beleg_folgt (bankumsatz_ohne_beleg), a
    /// Kategorie key (kategorie_waehlen).
    #[serde(rename = "answer")]
    pub antwort: String,
    #[serde(rename = "category")]
    pub kategorie: String,
    /// The Kategorie's sentence.
    pub kategorie_text: Option<String>,
    #[serde(rename = "reason")]
    pub grund: String,
}

/// The text of an answer as its question stores it, else the general one.
pub(crate) fn answer_text(code: &str, bezug: &Value, s: Sprache) -> String {
    bezug[s.pick("antwort_texte_en", "antwort_texte_de")][code]
        .as_str()
        .or(bezug["antwort_texte"][code].as_str())
        .map_or_else(|| antwort_text(code, s), String::from)
}

fn antwort_text(code: &str, s: Sprache) -> String {
    match code {
        "derselbe" => s.pick("Yes, the same Beleg", "Ja, derselbe Beleg"),
        "for_us" => s.pick("Yes, it was for us", "Ja, es war für uns"),
        "konto_neu" => s.pick("The account is new", "Das Konto ist neu"),
        "jahr_ab_beginn" => s.pick(
            "I record the year from its start (opening values from the Schlussbilanz, then every statement since January)",
            "Ich erfasse das Jahr ab Beginn (Eröffnungswerte aus der Schlussbilanz, danach alle Auszüge seit Jahresbeginn)",
        ),
        "salden_uebernehmen" => s.pick(
            "I take over the balances at the cut-off date from my previous books",
            "Ich übernehme die Salden zum Stichtag aus meiner bisherigen Buchführung",
        ),
        "nicht_derselbe" => s.pick("No, another Beleg", "Nein, ein anderer Beleg"),
        "anzahlung_gehoert_dazu" => s.pick("Yes, it belongs to this invoice", "Ja, sie gehört zu dieser Rechnung"),
        "anzahlung_gehoert_nicht_dazu" => s.pick("No, it belongs to another order", "Nein, sie gehört zu einem anderen Auftrag"),
        "beleg_folgt" => s.pick("Upload the Beleg", "Beleg hochladen"),
        "nachtrag" => s.pick("There is a Nachtrag", "Nachtrag liegt vor"),
        "einmalig" => s.pick("A one-off deviation", "Einmalige Abweichung"),
        "gehoert_nicht_dazu" => s.pick("Not part of the series", "Gehört nicht zur Serie"),
        "ergaenzt" => s.pick("Record the document", "Dokument erfassen"),
        "kein_beleg" => s.pick(
            "No Beleg (Eigenbeleg with a reason)",
            "Kein Beleg (Eigenbeleg mit Begründung)",
        ),
        "privat" => s.pick("Private money", "Privates Geld"),
        "wird_erstattet" => s.pick("The excess is paid back", "Der Mehrbetrag wird erstattet"),
        "wird_verrechnet" => s.pick("The excess is set off", "Der Mehrbetrag wird verrechnet"),
        "regelbesteuerung" => s.pick(
            "Limit exceeded: regular taxation applies from this turnover",
            "Grenze überschritten: ab diesem Umsatz gilt die Regelbesteuerung",
        ),
        "zaehlt_nicht" => s.pick(
            "This payment does not count toward the Gesamtumsatz",
            "Dieser Zahlungseingang zählt nicht zum Gesamtumsatz",
        ),
        "finanzamt_vierteljaehrlich" => s.pick(
            "The Finanzamt set quarterly: keep it",
            "Das Finanzamt hat vierteljährlich festgelegt: so lassen",
        ),
        "wird_geaendert" => s.pick(
            "I change it under Steuern > Einstellungen",
            "Ich ändere es unter Steuern > Einstellungen",
        ),
        "nicht_ueberschritten" => s.pick(
            "The previous year did not exceed the limit",
            "Der Vorjahresumsatz lag nicht über der Grenze",
        ),
        "wir_sind_gemeint" => s.pick(
            "We are meant; only spelling or address differ",
            "Wir sind gemeint, nur Schreibweise oder Anschrift weichen ab",
        ),
        "fuer_uns_anderer_empfaenger" => s.pick(
            "The service was for us; the invoice names someone else",
            "Die Leistung war für uns, die Rechnung nennt jemand anderen",
        ),
        "nicht_fuer_uns" => s.pick("The service was not for us", "Die Leistung war nicht für uns"),
        "inland" => s.pick(
            "In Germany, or through a German establishment with German tax",
            "Im Inland, oder über eine inländische Niederlassung mit deutscher Steuer",
        ),
        "eu" => s.pick("In another EU member state", "In einem anderen EU-Staat"),
        "drittland" => s.pick("Outside the EU", "Außerhalb der EU"),
        "sofortabzug" => s.pick("Immediate write-off", "Sofortabzug"),
        "customer_payment" => s.pick("The day the customer paid the provider", "Der Tag, an dem der Kunde an den Zahlungsdienstleister zahlte"),
        "available_balance" => s.pick("The day the amount was available at the provider", "Der Tag, an dem der Betrag beim Zahlungsdienstleister verfügbar war"),
        "bank_credit" => s.pick("The day of the credit to the Bankkonto", "Der Tag der Gutschrift auf dem Bankkonto"),
        "tax_free" => s.pick("Tax-free payment service", "Steuerfrei als Zahlungsverkehr"),
        "reverse_charge" => s.pick("Taxable, I owe the tax (§ 13b UStG)", "Steuerpflichtig, ich schulde die Steuer (§ 13b UStG)"),
        "payment_stands" => s.pick("The card payment stands as recorded", "Die Kartenzahlung stimmt so"),
        "capture_corrected" => s.pick("I correct the capture", "Ich korrigiere die Erfassung"),
        "sammelposten" => s.pick("Sammelposten (pool)", "Sammelposten"),
        "dieselbe_zahlung" => s.pick("Yes, the same payment read twice", "Ja, dieselbe Zahlung, zweimal eingelesen"),
        "zwei_zahlungen" => s.pick("No, two payments", "Nein, zwei Zahlungen"),
        "book" => s.pick("Book it", "Buchen"),
        "assign" => s.pick("Assign it to a Buchung", "Einer Buchung zuordnen"),
        "erledigt" => s.pick("Done", "Erledigt"),
        other => other,
    }
    .into()
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct BuchungVerweis {
    pub buchung_id: Uuid,
    #[serde(rename = "number")]
    pub nummer: i64,
    pub storno_id: Option<Uuid>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Erledigt {
    #[serde(rename = "reason")]
    pub grund: String,
    #[serde(rename = "note")]
    pub notiz: Option<String>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Vorgang {
    #[serde(rename = "case_id")]
    pub vorgang_id: Uuid,
    #[serde(rename = "state")]
    pub zustand: String,
    #[serde(rename = "created_at")]
    pub erstellt_am: DateTime<Utc>,
    #[serde(rename = "created_by")]
    pub erstellt_von: Value,
    /// Its Belege, and further Belege of its Buchungen.
    pub belege: Vec<Beleg>,
    #[serde(rename = "proposal")]
    pub vorschlag: Option<Vorschlag>,
    #[serde(rename = "questions")]
    pub rueckfragen: Vec<Rueckfrage>,
    pub buchungen: Vec<BuchungVerweis>,
    #[serde(rename = "posted_by")]
    pub gebucht_von: Option<Value>,
    #[serde(rename = "posted_at")]
    pub gebucht_am: Option<DateTime<Utc>>,
    #[serde(rename = "done")]
    pub erledigt: Option<Erledigt>,
    #[serde(rename = "next_step")]
    pub naechster_schritt: Schritt,
    /// The Bankumsatz this Vorgang asks about (Rückfrage `bankumsatz_ohne_beleg`), else null.
    #[serde(rename = "bank_transaction_id", alias = "umsatz_id")]
    pub umsatz_id: Option<Uuid>,
    /// With next step `retire_duplicate`: the line `bank_transaction_id` repeats (the Rückfrage
    /// `bankumsatz_doppelt` answered `dieselbe_zahlung`), for bank_transaction.retire_duplicate.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duplicate_of: Option<Uuid>,
    /// The Bankumsätze of the case: the one it asks about and those linked to its Buchungen (its
    /// payments), oldest first.
    pub bank_transactions: Vec<CaseBankLine>,
    // Internal: Books 4
    /// The conversion of its current Buchung from a foreign currency, else null.
    pub umrechnung: Option<Value>,
    /// What the Vorgang is about: the Aussteller of its Beleg, or the payer or payee of the
    /// Bankumsatz it asks about; null while nothing is known (an unread Beleg).
    #[serde(rename = "title")]
    pub titel: Option<String>,
    /// Its amount: the gross amount of the Beleg, or the Bankumsatz.
    #[serde(rename = "amount")]
    pub betrag: Option<Betrag>,
    /// The Hinweise of its Belege (`belege[].hints`), each once.
    pub hints: Vec<crate::reading::Hint>,
    /// Whether the case waits for the person after its reading, and why; null when its reading
    /// released it (`case.ready`) or it is booked or closed.
    pub held: Option<Held>,
}

#[derive(Serialize, schemars::JsonSchema, sqlx::FromRow)]
pub struct CaseBankLine {
    pub bank_transaction_id: Uuid,
    pub posting_date: chrono::NaiveDate,
    pub amount: Betrag,
    pub name: Option<String>,
    pub remittance_info: String,
}

/// Why a case waits for the person: the codes of the checks, flags and questions that hold it
/// (a finding code such as `sum_mismatch`, a reading flag such as `tax_shown_without_basis`,
/// `e_invoice_required`, `invoice_detail_missing`, `not_an_invoice`, `reading_question`, `not_a_beleg`,
/// `other_recipient`, `duplicate`). Nothing that holds it is booked by a Regel.
#[derive(Clone, Debug, PartialEq, Serialize, schemars::JsonSchema)]
pub struct Held {
    pub codes: Vec<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[schemars(rename = "EingangVorgangId")]
#[serde(deny_unknown_fields)]
pub struct VorgangId {
    #[serde(rename = "case_id")]
    pub vorgang_id: Uuid,
}

pub(crate) async fn vorgang(ctx: &mut Ctx, id: Uuid) -> Result<Vorgang, Error> {
    <VorgangLesen as Command>::handle(VorgangId { vorgang_id: id }, ctx).await
}

type VorgangVoll = (
    String,
    DateTime<Utc>,
    Value,
    Option<Value>,
    Option<Value>,
    Option<DateTime<Utc>>,
    Option<String>,
    Option<String>,
    Option<Value>,
);

type RueckfrageRow = (Uuid, String, Value, String, Option<String>, Option<Uuid>, Option<Value>);

pub struct VorgangLesen;

impl Command for VorgangLesen {
    const NAME: &'static str = "case.get";
    const DESCRIPTION: &'static str = "Read a case: its title and amount, its Belege with Belegdaten, the proposal, why it waits for a person (held) and its questions with the Command that answers each, its Buchungen and the next step.";
    const KIND: Kind = Kind::Query;
    type Payload = VorgangId;
    type Output = Vorgang;
    async fn handle(p: VorgangId, ctx: &mut Ctx) -> Result<Vorgang, Error> {
        betrieb(ctx, None).await?;
        let verborgen = decuma_mandant::richtlinie::lohn_verborgen(ctx).await?;
        let auszuege = decuma_mandant::richtlinie::auszuege_verborgen(ctx).await?;
        if verborgen.contains_key(&p.vorgang_id) {
            return Err(not_found("Vorgang", "Diesen Vorgang"));
        }
        let row: Option<VorgangVoll> = sqlx::query_as(
            "select zustand, erstellt_am, erstellt_von, vorschlag, gebucht_von, gebucht_am, erledigt_grund, erledigt_notiz, held
             from vorgang where id = $1",
        )
        .bind(p.vorgang_id)
        .fetch_optional(ctx.db())
        .await?;
        let (zustand, erstellt_am, erstellt_von, vorschlag, gebucht_von, gebucht_am, grund, notiz, held) =
            row.ok_or_else(|| not_found("Vorgang", "Diesen Vorgang"))?;
        let offen: bool =
            sqlx::query_scalar("select exists(select 1 from rueckfrage where vorgang_id = $1 and zustand = 'offen')")
                .bind(p.vorgang_id)
                .fetch_one(ctx.db())
                .await?;
        let held = held
            .and_then(|h| serde_json::from_value::<Vec<String>>(h).ok())
            .map(|c| released_by_answers(c, offen))
            .filter(|c| !c.is_empty() && !matches!(zustand.as_str(), "gebucht" | "erledigt_ohne_buchung"))
            .map(|codes| Held { codes });
        let ids: Vec<Uuid> = sqlx::query_scalar(
            "select id from beleg where vorgang_id = $1
             union select bb.beleg_id from buchung_beleg bb join buchung b on b.id = bb.buchung_id where b.vorgang_id = $1",
        )
        .bind(p.vorgang_id)
        .fetch_all(ctx.db())
        .await?;
        // Of what the case holds beside payroll, the payroll part does not show.
        let mut belege = vec![];
        for id in ids.iter().filter(|id| !verborgen.contains_key(id)) {
            belege.push(beleg_lesen(ctx, *id).await?);
        }
        belege.sort_by_key(|b| b.nummer);
        let rf: Vec<RueckfrageRow> = sqlx::query_as(
            "select id, art, antworten, zustand, antwort, andere_beleg_id, bezug from rueckfrage where vorgang_id = $1 order by erstellt_am, art = 'asset_or_consumption', id",
        )
        .bind(p.vorgang_id)
        .fetch_all(ctx.db())
        .await?
        .into_iter()
        .filter(|r: &RueckfrageRow| !auszuege.contains(&r.0) && !verborgen.contains_key(&r.0))
        .collect::<Vec<_>>();
        let s = ctx.sprache;
        let doppelt_von: Option<Uuid> = rf
            .iter()
            .find(|r| r.1 == "bankumsatz_doppelt" && r.4.as_deref() == Some("dieselbe_zahlung"))
            .and_then(|r| r.6.as_ref()?["erster_umsatz_id"].as_str()?.parse().ok());
        let bezug0 = rf.iter().find_map(|r| r.6.clone()).unwrap_or(Value::Null);
        let um = umsatz_bezug(&bezug0);
        let ibans = decuma_mandant::richtlinie::lohn_ibans_verborgen(ctx).await?;
        let rueckfragen = rf
            .into_iter()
            .map(|(id, art, antworten, zustand, antwort, andere, bezug)| {
                let bank = art == "bankumsatz_ohne_beleg";
                Rueckfrage {
                    rueckfrage_id: id,
                    command: answered_by(&art).into(),
                    frage: match art.as_str() {
                        "dublette_inhalt" => s.pick("Is this the same Beleg?", "Ist das derselbe Beleg?").into(),
                        "bankumsatz_ohne_beleg" if bezug.as_ref().and_then(umsatz_bezug).is_some() => {
                            let z = bezug
                                .as_ref()
                                .and_then(umsatz_bezug)
                                .map(|(w, b, d)| umsatz_zeile(s, &w, b, d))
                                .unwrap_or_default();
                            s.pick(
                            &format!("This Bankumsatz ({z}) has no Beleg and no Offener Posten. What is it?"),
                            &format!(
                                "Zu diesem Bankumsatz ({z}) gibt es keinen Beleg und keinen offenen Posten. Was ist es?"
                            ),
                        )
                        .to_string()
                        }
                        _ => bezug
                            .as_ref()
                            .and_then(|b| b[s.pick("frage_en", "frage_de")].as_str())
                            .unwrap_or_default()
                            .to_string(),
                    },
                    art,
                    antworten: antworten
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|a| a.as_str())
                        .map(|c| Schritt {
                            code: c.into(),
                            text: answer_text(c, bezug.as_ref().unwrap_or(&Value::Null), s),
                        })
                        .collect(),
                    zustand,
                    antwort,
                    andere_beleg_id: andere.filter(|b| !verborgen.contains_key(b)),
                    zeilen: bezug
                        .as_ref()
                        .and_then(|b| {
                            serde_json::from_value::<Vec<crate::bank::VorgelegteZeile>>(b["zeilen"].clone()).ok()
                        })
                        .unwrap_or_default()
                        .into_iter()
                        .map(|z| z.ohne_lohn(&ibans))
                        .collect(),
                    field: bezug.as_ref().and_then(|b| b["field"].as_str()).map(String::from),
                    free_text: bezug.as_ref().is_some_and(|b| b["free_text"] == true),
                    proposed_answer: bezug.as_ref().and_then(|b| b["proposed"].as_str()).map(String::from),
                    choices: bezug
                        .as_ref()
                        .and_then(|b| serde_json::from_value::<Vec<crate::reading::Choice>>(b["choices"].clone()).ok())
                        .unwrap_or_default()
                        .into_iter()
                        .map(|c| ChoiceOut {
                            text: s.pick(&c.text_en, &c.text_de).to_string(),
                            code: c.code,
                            inputs: c.inputs,
                        })
                        .collect(),
                    note: bezug
                        .as_ref()
                        .and_then(|b| b[s.pick("note_en", "note_de")].as_str())
                        .map(String::from),
                    warning: bezug
                        .as_ref()
                        .and_then(|b| b[s.pick("warning_en", "warning_de")].as_str())
                        .map(String::from),
                    waehrung: bezug.as_ref().and_then(|b| b["waehrung"].as_str()).map(String::from),
                    monat: bezug.as_ref().and_then(|b| b["monat"].as_str()).map(String::from),
                    vorschlag: bezug.as_ref().and_then(|b| {
                        use crate::kategorie_vorschlag::{Gegenstand, antwort_grund};
                        let v = &b["vorschlag"];
                        let codes: Vec<String> = serde_json::from_value(v["gruende"].clone()).unwrap_or_default();
                        let antwort = v["antwort"].as_str()?;
                        let kategorie_text = v["kategorie_text"].as_str();
                        let g = if bank {
                            Gegenstand::Bankumsatz
                        } else {
                            Gegenstand::Beleg
                        };
                        Some(AntwortVorschlag {
                            antwort: antwort.into(),
                            kategorie: v["kategorie"].as_str()?.into(),
                            kategorie_text: kategorie_text.map(String::from),
                            grund: antwort_grund(g, antwort, kategorie_text, &codes, s),
                        })
                    }),
                }
            })
            .collect();
        let buchungen: Vec<(Uuid, i64, Option<Uuid>)> = sqlx::query_as(
            "select b.id, b.nummer, (select s.id from buchung s where s.storno_von = b.id)
             from buchung b where b.vorgang_id = $1 and b.storno_von is null order by b.nummer",
        )
        .bind(p.vorgang_id)
        .fetch_all(ctx.db())
        .await?
        .into_iter()
        .filter(|b: &(Uuid, i64, Option<Uuid>)| !verborgen.contains_key(&b.0))
        .collect();
        let umsatz_id: Option<Uuid> =
            sqlx::query_scalar("select umsatz_id from bankumsatz_vorgang where vorgang_id = $1")
                .bind(p.vorgang_id)
                .fetch_optional(ctx.db())
                .await?;
        let bank_transactions: Vec<CaseBankLine> = sqlx::query_as(
            "select u.id as bank_transaction_id, u.buchungstag as posting_date, u.betrag as amount, u.name,
                    u.verwendungszweck as remittance_info
               from bankumsatz u
              where (u.id in (select umsatz_id from bankumsatz_vorgang where vorgang_id = $1)
                  or u.id in (select z.umsatz_id from zuordnung z join buchung b on b.id = z.buchung_id
                               where b.vorgang_id = $1
                                 and not exists (select 1 from zuordnung_loesung l where l.zuordnung_id = z.id)))
                and (u.beleg_id is null or not u.beleg_id = any($2))
              order by u.buchungstag, u.position",
        )
        .bind(p.vorgang_id)
        .bind(auszuege.iter().copied().collect::<Vec<_>>())
        .fetch_all(ctx.db())
        .await?;
        // A payroll line stays hidden without "Sieht Lohn", as in the bank lists.
        let bank_transactions: Vec<CaseBankLine> = bank_transactions
            .into_iter()
            .filter(|u| !verborgen.contains_key(&u.bank_transaction_id))
            .collect();
        let aktuell = buchungen.iter().rev().find(|b| b.2.is_none()).map(|b| b.0);
        let umrechnung = match aktuell {
            Some(b) => crate::waehrung::der_buchung(ctx, b).await?,
            None => None,
        };
        let kopf = belege.iter().find_map(|b| b.belegdaten.as_ref()).map(|d| &d.felder);
        let buchungstext: Option<String> = sqlx::query_scalar(
            "select text from buchung where vorgang_id = $1 and storno_von is null and not id = any($2) order by nummer limit 1",
        )
        .bind(p.vorgang_id)
        .bind(verborgen.keys().copied().collect::<Vec<_>>())
        .fetch_optional(ctx.db())
        .await?;
        let titel = kopf
            .and_then(|f| f.aussteller.as_ref().map(|a| a.wert.clone()))
            .or_else(|| um.as_ref().map(|u| u.0.clone()))
            .or(buchungstext);
        let betrag = kopf
            .and_then(|f| f.brutto_gesamt())
            .or_else(|| um.as_ref().map(|u| u.1));
        let mut hints: Vec<crate::reading::Hint> = vec![];
        for h in belege.iter().flat_map(|b| &b.hints) {
            if !hints.contains(h) {
                hints.push(h.clone());
            }
        }
        // Answered "the same payment" and the line still counts (a retired line is not read):
        // retiring it is the next step (#44).
        let duplicate_of = match (doppelt_von, umsatz_id) {
            (Some(d), Some(u)) => {
                sqlx::query_scalar::<_, bool>("select exists(select 1 from bankumsatz where id = $1)")
                    .bind(u)
                    .fetch_one(ctx.db())
                    .await?
                    .then_some(d)
            }
            _ => None,
        };
        let naechster = match duplicate_of {
            Some(_) => Schritt {
                code: "retire_duplicate".into(),
                text: s
                    .pick(
                        "The second line still counts in the balance: retire it as a duplicate; it stays stored as evidence.",
                        "Der zweite Umsatz zählt noch im Kontostand: Lege ihn als doppelt still; er bleibt als Nachweis gespeichert.",
                    )
                    .into(),
            },
            None => naechster_schritt(&zustand, s),
        };
        let versteckt = |b: &Uuid| verborgen.contains_key(b) || auszuege.contains(b);
        Ok(Vorgang {
            duplicate_of,
            hints,
            held,
            titel,
            betrag,
            umrechnung,
            umsatz_id,
            bank_transactions,
            vorgang_id: p.vorgang_id,
            naechster_schritt: naechster,
            zustand,
            erstellt_am,
            erstellt_von,
            belege,
            vorschlag: vorschlag
                .and_then(|v| serde_json::from_value::<Vorschlag>(v).ok())
                .filter(|v| {
                    v.erfassung
                        .beleg_id
                        .map_or(!ids.iter().any(versteckt), |b| !versteckt(&b))
                })
                .map(|mut v| {
                    if !v.herkunft.is_empty() {
                        v.grund = crate::kategorie_vorschlag::vorschlag_grund(&v, s);
                    }
                    v
                }),
            rueckfragen,
            buchungen: buchungen
                .into_iter()
                .map(|(buchung_id, nummer, storno_id)| BuchungVerweis {
                    buchung_id,
                    nummer,
                    storno_id,
                })
                .collect(),
            gebucht_von,
            gebucht_am,
            erledigt: grund.map(|grund| Erledigt { grund, notiz }),
        })
    }
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Belegzeile {
    pub beleg_id: Uuid,
    #[serde(rename = "number")]
    pub nummer: i64,
    pub eingang_am: DateTime<Utc>,
    pub belegart: Option<Belegart>,
    #[serde(rename = "issuer", alias = "aussteller")]
    pub aussteller: Option<String>,
    pub belegdatum: Option<NaiveDate>,
    pub rechnungsnummer: Option<String>,
    /// The gross amount of the Belegdaten.
    pub brutto: Option<Betrag>,
    /// A booked Beleg (not an Eigenbeleg or Kontoauszug): what its Buchung moves on Bank, Kasse,
    /// Forderungen, Verbindlichkeiten or the Gesellschafter; the amount to show where the
    /// Belegdaten carry no gross amount (read as net lines).
    #[serde(rename = "amount_posted")]
    pub betrag_gebucht: Option<Betrag>,
    /// A booked Beleg: bezahlt, teilweise or offen (its Offener Posten; booked without one it was
    /// paid at once). None for a Beleg not booked, an Eigenbeleg or a Kontoauszug.
    #[serde(rename = "payment")]
    pub zahlung: Option<String>,
    /// gebucht, ohne_buchung, erledigt or abgelegt (a Mandant without Betrieb).
    pub status: String,
    /// For ohne_buchung: noch_nicht_erfasst, rueckfrage_offen or vorschlag_wartet.
    pub warum_offen: Option<String>,
    /// For ohne_buchung: buchen, zuordnen, nicht_relevant.
    #[serde(rename = "next_steps")]
    pub naechste_schritte: Vec<String>,
    #[serde(rename = "case_id")]
    pub vorgang_id: Option<Uuid>,
    pub buchung_ids: Vec<Uuid>,
    /// The Betrieb of its Vorgang or Buchung (filter `betrieb_id`); none while it has neither.
    pub betrieb_id: Option<Uuid>,
}

const BELEGE: Spalten = Spalten {
    text: &["issuer", "rechnungsnummer", "number"],
    datum: Some("eingang_am"),
    kategorien: &["status", "belegart", "payment", "betrieb_id"],
    sortierbar: &["eingang_am", "belegdatum", "brutto", "number"],
    csv: Some(&[
        "number",
        "eingang_am",
        "belegart",
        "issuer",
        "belegdatum",
        "rechnungsnummer",
        "brutto",
        "amount_posted",
        "payment",
        "status",
        "warum_offen",
    ]),
};

type BelegListeRow = (
    Uuid,
    i64,
    DateTime<Utc>,
    Option<Uuid>,
    Option<Value>,
    Option<Value>,
    Option<String>,
    Vec<Uuid>,
    Option<Uuid>,
);

pub struct BelegeListe;

impl Command for BelegeListe {
    const NAME: &'static str = "beleg.list";
    const DESCRIPTION: &'static str = "Every Beleg of the Mandant with its Belegdaten and status; the tab \"Ohne Buchung\" is the filter status ohne_buchung, with why it is open and the next steps. The filter betrieb_id keeps the Belege of one Betrieb.";
    const KIND: Kind = Kind::Query;
    const COLUMNS: Option<&'static decuma_commands::liste::Spalten> = Some(&BELEGE);
    type Payload = Listenabfrage;
    type Output = Liste<Belegzeile>;
    async fn handle(q: Listenabfrage, ctx: &mut Ctx) -> Result<Liste<Belegzeile>, Error> {
        // Payroll Belege and Buchungen only with "Sieht Lohn" (the filter of every read).
        let verborgen: Vec<Uuid> = decuma_mandant::richtlinie::lohn_verborgen(ctx)
            .await?
            .into_keys()
            .collect();
        let auszuege = decuma_mandant::richtlinie::auszuege_verborgen(ctx).await?;
        // A Beleg counts as gebucht while a Buchung cites it that is neither a Storno nor reversed.
        let rows: Vec<BelegListeRow> = sqlx::query_as(
            "select b.id, b.nummer, b.eingang_am, b.vorgang_id, b.eigenbeleg,
               (select d.felder from belegdaten d where d.beleg_id = b.id order by d.erfasst_am desc, d.nr desc limit 1),
               v.zustand,
               coalesce((select array_agg(x.id order by x.nummer) from buchung_beleg bb join buchung x on x.id = bb.buchung_id
                 where bb.beleg_id = b.id and x.storno_von is null
                   and not exists(select 1 from buchung s where s.storno_von = x.id)), '{}'),
               coalesce(v.betrieb_id, (select x.betrieb_id from buchung_beleg bb join buchung x on x.id = bb.buchung_id
                 where bb.beleg_id = b.id order by x.nummer limit 1))
             from beleg b left join vorgang v on v.id = b.vorgang_id where not b.id = any($1) order by b.nummer",
        )
        .bind(&verborgen)
        .fetch_all(ctx.db())
        .await?;
        // The money side of the Buchungen: what the Beleg was about; the Posten say whether it is paid.
        // A payroll Buchung shows nothing without "Sieht Lohn".
        let gebucht: Vec<Uuid> = rows
            .iter()
            .filter_map(|r| r.7.iter().find(|b| !verborgen.contains(b)).copied())
            .collect();
        let mut geld = Default::default();
        let mut posten = vec![];
        if !gebucht.is_empty() {
            geld = crate::zahlung::geldseite(ctx, &gebucht).await?;
            posten = crate::zahlung::alle(ctx, NaiveDate::MAX, None).await?;
        }
        let zeilen = rows
            .into_iter()
            .map(
                |(id, nummer, eingang_am, vorgang_id, eigen, felder, zustand, buchungen, betrieb_id)| {
                    let mut f: Felder = felder.and_then(|v| serde_json::from_value(v).ok()).unwrap_or_default();
                    if auszuege.contains(&id) {
                        f = Felder {
                            belegart: f.belegart,
                            belegdatum: f.belegdatum,
                            ..Default::default()
                        };
                    }
                    let art = if eigen.is_some() {
                        Some(Belegart::Eigenbeleg)
                    } else {
                        f.belegart.as_ref().map(|x| x.wert)
                    };
                    let rechnungsartig = !matches!(art, Some(Belegart::Eigenbeleg | Belegart::Kontoauszug));
                    let buchung = buchungen
                        .iter()
                        .find(|b| !verborgen.contains(b))
                        .filter(|_| rechnungsartig);
                    let bewegt = buchung.and_then(|b| geld.get(b));
                    let brutto = f.brutto_gesamt();
                    let betrag_gebucht = bewegt.map(|g| g.0.max(g.1)).filter(|b| !b.is_zero());
                    let zahlung = buchung.and_then(|b| match posten.iter().find(|p| p.buchung_id == *b) {
                        Some(p) if p.rest <= Betrag::ZERO => Some("bezahlt"),
                        Some(p) if p.rest < p.betrag => Some("teilweise"),
                        Some(_) => Some("offen"),
                        None => bewegt.filter(|g| g.2).map(|_| "bezahlt"),
                    });
                    let status = if !buchungen.is_empty() {
                        "gebucht"
                    } else if vorgang_id.is_none() && eigen.is_none() {
                        "abgelegt"
                    } else if zustand.as_deref() == Some("erledigt_ohne_buchung") {
                        "erledigt"
                    } else {
                        "ohne_buchung"
                    };
                    let warum_offen = (status == "ohne_buchung").then(|| {
                        match zustand.as_deref() {
                            Some("rueckfrage") => "rueckfrage_offen",
                            Some("vorgeschlagen") => "vorschlag_wartet",
                            _ => "noch_nicht_erfasst",
                        }
                        .to_string()
                    });
                    Belegzeile {
                        beleg_id: id,
                        nummer,
                        eingang_am,
                        belegart: art,
                        zahlung: zahlung.map(String::from),
                        aussteller: f.aussteller.map(|x| x.wert),
                        belegdatum: f.belegdatum.map(|x| x.wert),
                        rechnungsnummer: f.rechnungsnummer.map(|x| x.wert),
                        brutto,
                        betrag_gebucht,
                        naechste_schritte: if status == "ohne_buchung" {
                            ["buchen", "zuordnen", "nicht_relevant"].map(String::from).to_vec()
                        } else {
                            vec![]
                        },
                        status: status.into(),
                        warum_offen,
                        vorgang_id,
                        buchung_ids: buchungen.into_iter().filter(|b| !verborgen.contains(b)).collect(),
                        betrieb_id,
                    }
                },
            )
            .collect();
        q.anwenden(zeilen, &BELEGE)
    }
}

// ---------- closing, joining, assigning ----------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[schemars(rename = "EingangGrund")]
#[serde(rename_all = "snake_case")]
pub enum Grund {
    KeinGeschaeftsvorfall,
    Privat,
    Doppelt,
    KeinBeleg,
    Sonstiges,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ErledigenPayload {
    #[serde(rename = "case_id")]
    pub vorgang_id: Uuid,
    /// Why it is closed without a Buchung; required.
    #[serde(default)]
    #[serde(rename = "reason")]
    pub grund: Option<Grund>,
    /// Required with reason sonstiges.
    #[serde(default)]
    #[serde(rename = "note")]
    pub notiz: Option<String>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct VorgangZustand {
    #[serde(rename = "case_id")]
    pub vorgang_id: Uuid,
    #[serde(rename = "state")]
    pub zustand: String,
}

pub async fn erledigen(ctx: &mut Ctx, vorgang: Uuid, grund: &str, notiz: Option<&str>) -> Result<(), Error> {
    let zustand: Option<String> = sqlx::query_scalar("select zustand from vorgang where id = $1")
        .bind(vorgang)
        .fetch_optional(ctx.db())
        .await?;
    match zustand.as_deref() {
        None => return Err(not_found("Vorgang", "Diesen Vorgang")),
        Some("gebucht") => {
            return Err(Error::new(
                Code::Conflict,
                "this Vorgang is booked; it is not closed without a Buchung",
            )
            .de("Dieser Vorgang ist gebucht; er wird nicht ohne Buchung erledigt.")
            .next("Reverse the Buchung first (buchung.storno), then close the Vorgang.")
            .next_de("Storniere zuerst die Buchung, dann erledige den Vorgang."));
        }
        Some("erledigt_ohne_buchung") => {
            return Err(
                Error::new(Code::Conflict, "this Vorgang is closed already").de("Dieser Vorgang ist schon erledigt.")
            );
        }
        _ => {}
    }
    if let Some(e) = crate::anlage::hold_closing(ctx, vorgang).await? {
        return Err(e);
    }
    // Closing withdraws the date question and ends its hold: as the asset question, not by a
    // program (kb belegfunktion-und-aufbewahrung.md, "Datum, dessen Lesart der Beleg nicht festlegt").
    if !matches!(ctx.actor, decuma_commands::Actor::System { .. })
        && let Some(e) = crate::reading::hold_date(ctx, Some(vorgang), &[]).await?
    {
        return Err(e);
    }
    sqlx::query(
        "update vorgang set zustand = 'erledigt_ohne_buchung', erledigt_grund = $2, erledigt_notiz = $3, geaendert_am = $4 where id = $1",
    )
    .bind(vorgang)
    .bind(grund)
    .bind(notiz)
    .bind(ctx.now)
    .execute(ctx.db())
    .await?;
    sqlx::query("update rueckfrage set zustand = 'zurueckgezogen' where vorgang_id = $1 and zustand = 'offen'")
        .bind(vorgang)
        .execute(ctx.db())
        .await?;
    Ok(())
}

/// The own case of a Beleg booked into another case (the case of its payment) ends with that Buchung; its Storno
/// opens it again ([`reopen_own_cases`]).
pub(crate) async fn close_own_case(ctx: &mut Ctx, beleg: Uuid, booked: Uuid, note: &str) -> Result<(), Error> {
    let own: Option<Uuid> = sqlx::query_scalar(
        "update vorgang set vorher = zustand where id = (select vorgang_id from beleg where id = $1) and id <> $2
            and zustand not in ('gebucht', 'erledigt_ohne_buchung') returning id",
    )
    .bind(beleg)
    .bind(booked)
    .fetch_optional(ctx.db())
    .await?;
    match own {
        Some(v) => erledigen(ctx, v, FURTHER_BELEG, Some(note)).await,
        None => Ok(()),
    }
}

/// The cases [`close_own_case`] ended with a Buchung that is reversed now.
pub(crate) async fn reopen_own_cases(ctx: &mut Ctx, buchung: Uuid, number: i64) -> Result<(), Error> {
    sqlx::query(
        "update vorgang set zustand = case when vorher <> 'rueckfrage' then vorher when vorschlag is null then 'gelesen' else 'vorgeschlagen' end,
           vorher = null, erledigt_grund = null, erledigt_notiz = null, geaendert_am = $4
          where id in (select b.vorgang_id from buchung_beleg bb join beleg b on b.id = bb.beleg_id where bb.buchung_id = $1)
            and zustand = 'erledigt_ohne_buchung' and erledigt_grund = $2 and erledigt_notiz = $3 and vorher is not null",
    )
    .bind(buchung)
    .bind(FURTHER_BELEG)
    .bind(format!("Buchung {number}"))
    .bind(ctx.now)
    .execute(ctx.db())
    .await?;
    Ok(())
}

/// The cases of open questions on the difference between a payment and the invoice `buchung` end with its Storno
/// (buchung.storno only: a correction moves them to the new Buchung, journal::buchen).
pub(crate) async fn end_over_payment_questions(ctx: &mut Ctx, buchung: Uuid) -> Result<(), Error> {
    let open: Vec<Uuid> = sqlx::query_scalar(
        "select vorgang_id from rueckfrage where zustand = 'offen' and bezug->>'over_payment_of' = $1",
    )
    .bind(buchung.to_string())
    .fetch_all(ctx.db())
    .await?;
    if open.is_empty() {
        return Ok(());
    }
    let number: i64 = sqlx::query_scalar("select nummer from buchung where id = $1")
        .bind(buchung)
        .fetch_one(ctx.db())
        .await?;
    for v in open {
        erledigen(ctx, v, "sonstiges", Some(&format!("Storno von Buchung {number}"))).await?;
    }
    Ok(())
}

/// The reason of a case closed because its Beleg belongs to a Buchung of another case.
pub(crate) const FURTHER_BELEG: &str = "weiterer_beleg";

/// "Ohne Buchung erledigen" and "Nicht relevant": closes a Vorgang with a reason; it counts nowhere.
pub struct OhneBuchungErledigen;

impl Command for OhneBuchungErledigen {
    const NAME: &'static str = "case.resolve_without_buchung";
    const DESCRIPTION: &'static str =
        "Close a case without a Buchung (not relevant), with a reason from a short list and a note; it counts nowhere.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = ErledigenPayload;
    type Output = VorgangZustand;
    async fn handle(p: ErledigenPayload, ctx: &mut Ctx) -> Result<VorgangZustand, Error> {
        betrieb(ctx, None).await?;
        let Some(grund) = p.grund else {
            return Err(validation(
                "say why the Vorgang is closed without a Buchung (reason)",
                "Gib an, warum der Vorgang ohne Buchung erledigt wird (reason).",
            )
            .next("Give reason: kein_geschaeftsvorfall, privat, doppelt, kein_beleg or sonstiges with a note.")
            .next_de(
                "Gib einen Grund an: kein_geschaeftsvorfall, privat, doppelt, kein_beleg oder sonstiges mit Notiz.",
            ));
        };
        let notiz = p.notiz.as_deref().map(str::trim).filter(|n| !n.is_empty());
        if grund == Grund::Sonstiges && notiz.is_none() {
            return Err(validation(
                "with reason sonstiges, a note says why",
                "Beim Grund sonstiges sagt eine Notiz, warum.",
            ));
        }
        use crate::zahlungsdienstleister::{BEFORE_SUPPLY_QUESTION, CONTRACT_QUESTION};
        let provider: bool = sqlx::query_scalar(
            "select exists(select 1 from rueckfrage where vorgang_id = $1 and art = any($2) and zustand = 'offen')",
        )
        .bind(p.vorgang_id)
        .bind([CONTRACT_QUESTION, BEFORE_SUPPLY_QUESTION])
        .fetch_one(ctx.db())
        .await?;
        if provider {
            return Err(Error::new(Code::Conflict, "the question about a payment provider is answered, not closed")
                .de("Die Frage zu einem Zahlungsdienstleister wird beantwortet, nicht geschlossen.")
                .next("A person answers it (question.answer, payment_provider.set_contract or payment_provider.set_facts); a credit that is no payout is unmarked (bank_transaction.unmark_payout).")
                .next_de("Beantworte die Frage, oder nimm die Markierung als Auszahlung zurück."));
        }
        let g = json(&grund)?;
        erledigen(ctx, p.vorgang_id, g.as_str().unwrap_or_default(), notiz).await?;
        Ok(VorgangZustand {
            vorgang_id: p.vorgang_id,
            zustand: "erledigt_ohne_buchung".into(),
        })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[schemars(rename = "EingangZuordnenPayload")]
#[serde(deny_unknown_fields)]
pub struct ZuordnenPayload {
    pub beleg_id: Uuid,
    pub buchung_id: Uuid,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "EingangZugeordnet")]
pub struct Zugeordnet {
    pub beleg_id: Uuid,
    pub buchung_id: Uuid,
}

/// "Zu einer Buchung hinzufügen": the Beleg becomes further evidence of an existing Buchung.
pub struct Zuordnen;

impl Command for Zuordnen {
    const NAME: &'static str = "beleg.assign";
    const DESCRIPTION: &'static str =
        "Add a Beleg as further evidence to an existing Buchung (no second Buchung); its own case is closed.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = ZuordnenPayload;
    type Output = Zugeordnet;
    async fn handle(p: ZuordnenPayload, ctx: &mut Ctx) -> Result<Zugeordnet, Error> {
        betrieb(ctx, None).await?;
        let vorgang: Option<Option<Uuid>> = sqlx::query_scalar("select vorgang_id from beleg where id = $1")
            .bind(p.beleg_id)
            .fetch_optional(ctx.db())
            .await?;
        let vorgang = vorgang.ok_or_else(|| not_found("Beleg", "Diesen Beleg"))?;
        let buchung: Option<(i64, Option<Uuid>)> =
            sqlx::query_as("select nummer, storno_von from buchung where id = $1")
                .bind(p.buchung_id)
                .fetch_optional(ctx.db())
                .await?;
        let (nummer, storno) = buchung.ok_or_else(|| not_found("Buchung", "Diese Buchung"))?;
        if storno.is_some() {
            return Err(Error::new(Code::Conflict, "a Storno takes no further Beleg")
                .de("Ein Storno bekommt keinen weiteren Beleg."));
        }
        // Already evidence of this Buchung (api-run H3): idempotent, and its open Vorgang is booked.
        let neu = sqlx::query(
            "insert into buchung_beleg (mandant_id, buchung_id, beleg_id, hinzugefuegt_am) values ($1, $2, $3, $4)
             on conflict do nothing",
        )
        .bind(ctx.target.id())
        .bind(p.buchung_id)
        .bind(p.beleg_id)
        .bind(ctx.now)
        .execute(ctx.db())
        .await?
        .rows_affected()
            == 1;
        match vorgang {
            Some(v) if neu => erledigen(ctx, v, FURTHER_BELEG, Some(&format!("Buchung {nummer}"))).await?,
            Some(v) => {
                let offen: bool = sqlx::query_scalar(
                    "select zustand not in ('gebucht', 'erledigt_ohne_buchung') from vorgang where id = $1",
                )
                .bind(v)
                .fetch_one(ctx.db())
                .await?;
                if offen {
                    als_gebucht(ctx, v).await?;
                }
            }
            None => {}
        }
        Ok(Zugeordnet {
            beleg_id: p.beleg_id,
            buchung_id: p.buchung_id,
        })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ZusammenPayload {
    /// Two or more Belege, in page order.
    pub beleg_ids: Vec<Uuid>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Zusammengefuehrt {
    pub beleg_id: Uuid,
    #[serde(rename = "case_id")]
    pub vorgang_id: Option<Uuid>,
}

type FuehrenRow = (Vec<Vec<u8>>, Option<Uuid>, bool, bool);

/// Joins Belege into a new one that names those it replaces; both stay.
pub struct Zusammenfuehren;

impl Command for Zusammenfuehren {
    const NAME: &'static str = "beleg.merge";
    const DESCRIPTION: &'static str = "Join two or more Belege into a new Beleg with all their pages, naming those it replaces; both stay, their cases are closed.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = ZusammenPayload;
    type Output = Zusammengefuehrt;
    async fn handle(p: ZusammenPayload, ctx: &mut Ctx) -> Result<Zusammengefuehrt, Error> {
        if p.beleg_ids.len() < 2 {
            return Err(validation(
                "join at least two Belege",
                "Führe mindestens zwei Belege zusammen.",
            ));
        }
        let mut seiten = vec![];
        let mut vorgaenge = vec![];
        for id in &p.beleg_ids {
            let row: Option<FuehrenRow> = sqlx::query_as(
                "select seiten, vorgang_id, eigenbeleg is not null,
                   exists(select 1 from buchung_beleg bb join buchung x on x.id = bb.buchung_id where bb.beleg_id = beleg.id
                     and x.storno_von is null and not exists(select 1 from buchung s where s.storno_von = x.id))
                 from beleg where id = $1",
            )
            .bind(id)
            .fetch_optional(ctx.db())
            .await?;
            let (s, v, eigen, gebucht) = row.ok_or_else(|| not_found("Beleg", "Diesen Beleg"))?;
            if gebucht || eigen {
                return Err(
                    Error::new(Code::Conflict, "a booked Beleg or an Eigenbeleg is not joined")
                        .de("Ein gebuchter Beleg oder ein Eigenbeleg wird nicht zusammengeführt.")
                        .next("Reverse its Buchung first, or add the Beleg to the Buchung (beleg.assign).")
                        .next_de("Storniere zuerst die Buchung oder ordne den Beleg der Buchung zu."),
                );
            }
            seiten.extend(s);
            vorgaenge.extend(v);
        }
        let grenzen = ctx.services.get::<Grenzen>().map(|g| (*g).clone()).unwrap_or_default();
        if seiten.len() > grenzen.max_seiten {
            return Err(validation(
                format!(
                    "together they have {} pages; a Beleg has at most {}",
                    seiten.len(),
                    grenzen.max_seiten
                ),
                format!(
                    "Zusammen haben sie {} Seiten; ein Beleg hat höchstens {}.",
                    seiten.len(),
                    grenzen.max_seiten
                ),
            ));
        }
        let betrieb: Option<Uuid> = match vorgaenge.first() {
            Some(v) => {
                sqlx::query_scalar("select betrieb_id from vorgang where id = $1")
                    .bind(v)
                    .fetch_optional(ctx.db())
                    .await?
            }
            None => None,
        };
        let vorgang = match betrieb {
            Some(b) => Some(vorgang_anlegen(ctx, b).await?),
            None => None,
        };
        let beleg = neuer_beleg(ctx, &seiten, None, vorgang, None, &p.beleg_ids, None).await?;
        for v in vorgaenge {
            let z: String = sqlx::query_scalar("select zustand from vorgang where id = $1")
                .bind(v)
                .fetch_one(ctx.db())
                .await?;
            if z != "erledigt_ohne_buchung" {
                erledigen(ctx, v, "zusammengefuehrt", None).await?;
            }
        }
        Ok(Zusammengefuehrt {
            beleg_id: beleg,
            vorgang_id: vorgang,
        })
    }
}

// ---------- Rückfrage ----------

#[derive(Deserialize, schemars::JsonSchema)]
#[schemars(rename = "EingangAntwortPayload")]
#[serde(deny_unknown_fields)]
pub struct AntwortPayload {
    #[serde(rename = "question_id")]
    pub rueckfrage_id: Uuid,
    /// One of the Rückfrage's answer codes.
    #[serde(rename = "answer")]
    pub antwort: String,
    /// The inputs of the chosen answer, one per `choices[].inputs[].field`, when it takes any.
    #[serde(default, deserialize_with = "inputs_lesen")]
    #[schemars(with = "Vec<AnswerInput>")]
    pub inputs: std::collections::BTreeMap<String, String>,
}

/// One input of an answer: the field of the chosen answer's input and its value.
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AnswerInput {
    pub field: String,
    pub value: String,
}

/// The inputs as a list of {field, value}; the earlier map of field to value is still read.
fn inputs_lesen<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<std::collections::BTreeMap<String, String>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Form {
        List(Vec<AnswerInput>),
        Map(std::collections::BTreeMap<String, String>),
    }
    let liste = match Form::deserialize(d)? {
        Form::Map(m) => return Ok(m),
        Form::List(l) => l,
    };
    let mut m = std::collections::BTreeMap::new();
    for i in liste {
        if m.insert(i.field.clone(), i.value).is_some() {
            return Err(serde::de::Error::custom(format!(
                "the input {} is given twice",
                i.field
            )));
        }
    }
    Ok(m)
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Beantwortet {
    #[serde(rename = "question_id")]
    pub rueckfrage_id: Uuid,
    #[serde(rename = "case_id")]
    pub vorgang_id: Uuid,
    #[serde(rename = "state")]
    pub zustand: String,
    /// When the answer completed the Vorschlag and it was booked at once.
    pub buchung_id: Option<Uuid>,
}

pub(crate) async fn offene_rueckfrage(ctx: &mut Ctx, id: Uuid) -> Result<(Uuid, String, Value), Error> {
    let row: Option<(Uuid, String, Value, String)> =
        sqlx::query_as("select vorgang_id, art, antworten, zustand from rueckfrage where id = $1")
            .bind(id)
            .fetch_optional(ctx.db())
            .await?;
    let (v, art, antworten, zustand) = row.ok_or_else(|| {
        Error::new(Code::NotFound, "no such Rückfrage")
            .de("Diese Rückfrage gibt es nicht.")
            .next("Take the question_id from case.get (questions) or from the inbox row (inbox.list, question); a case_id is no question_id.")
            .next_de("Nimm die Id der Rückfrage aus dem Vorgang (case.get, questions) oder aus dem Eingang; die Id des Vorgangs ist es nicht.")
    })?;
    if zustand != "offen" {
        return Err(
            Error::new(Code::Conflict, format!("this Rückfrage is {zustand} already"))
                .de(format!("Diese Rückfrage ist schon {zustand}.")),
        );
    }
    Ok((v, art, antworten))
}

/// The state a Vorgang goes back to when nothing holds it: vorgeschlagen with a Vorschlag,
/// gelesen with Belegdaten, else neu.
/// The open Rückfragen of a Vorgang.
async fn offene_rueckfragen(ctx: &mut Ctx, vorgang: Uuid) -> Result<i64, Error> {
    Ok(
        sqlx::query_scalar("select count(*) from rueckfrage where vorgang_id = $1 and zustand = 'offen'")
            .bind(vorgang)
            .fetch_one(ctx.db())
            .await?,
    )
}

async fn ruhezustand(ctx: &mut Ctx, vorgang: Uuid) -> Result<&'static str, Error> {
    // A case with a Buchung that stands is booked, whatever question it had.
    let booked: bool = sqlx::query_scalar(
        "select exists(select 1 from buchung b where b.vorgang_id = $1 and b.storno_von is null
           and not exists (select 1 from buchung s where s.storno_von = b.id))",
    )
    .bind(vorgang)
    .fetch_one(ctx.db())
    .await?;
    if booked {
        return Ok("gebucht");
    }
    let asset: bool = sqlx::query_scalar(
        "select exists(select 1 from rueckfrage where vorgang_id = $1 and art = $2 and zustand = 'offen')",
    )
    .bind(vorgang)
    .bind(crate::anlage::ASSET_QUESTION)
    .fetch_one(ctx.db())
    .await?;
    if asset {
        return Ok("rueckfrage");
    }
    let (vorschlag, daten): (bool, Option<Value>) = sqlx::query_as(
        "select vorschlag is not null, (select d.felder from beleg b join belegdaten d on d.beleg_id = b.id
           where b.vorgang_id = v.id order by d.erfasst_am desc, d.nr desc limit 1)
         from vorgang v where id = $1",
    )
    .bind(vorgang)
    .fetch_one(ctx.db())
    .await?;
    let felder: Option<Felder> = daten.and_then(|d| serde_json::from_value(d).ok());
    Ok(if vorschlag {
        felder.as_ref().map_or("vorgeschlagen", zustand_mit_vorschlag)
    } else if felder.is_some() {
        "gelesen"
    } else {
        "neu"
    })
}

pub struct RueckfrageBeantworten;

impl Command for RueckfrageBeantworten {
    const NAME: &'static str = "question.answer";
    const DESCRIPTION: &'static str = "Answer a question (Rückfrage) of a case with one of its answer codes, such as whether a second file is the same Beleg (a duplicate); an answer that completes the proposal books it at once. An answer by a program to the question who changed an amount by hand, or whether a line is an asset (asset_or_consumption), is saved and logged; only a person releases that hold, or an API-Schlüssel the Inhaber granted the class decision, with a rationale. question_id and the answer codes: inbox.list rows (`question`) or case.get (`questions`); a case_id is no question_id. A question about a Bankumsatz is answered with bank_transaction.clarify.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    const BOOKS_BELEGE: bool = true;
    const BATCH: bool = true;
    type Payload = AntwortPayload;
    type Output = Beantwortet;
    async fn batch_check(p: AntwortPayload, ctx: &mut Ctx) -> Result<decuma_commands::batch::Checked, Error> {
        crate::batch::answer(p, ctx).await
    }
    async fn handle(p: AntwortPayload, ctx: &mut Ctx) -> Result<Beantwortet, Error> {
        let (vorgang, art, antworten) = offene_rueckfrage(ctx, p.rueckfrage_id).await?;
        let (line, amount) = crate::batch::case_item(ctx, vorgang).await?;
        ctx.decision_item(line, amount);
        ctx.decision_target("case_id", vorgang);
        if art == "kurs_fehlt" {
            return Err(
                Error::new(Code::Conflict, "this Rückfrage is answered by entering the rate")
                    .de("Diese Rückfrage beantwortest du, indem du den Kurs erfasst.")
                    .next(format!(
                        "Enter the rate of the official publication (exchange_rate.record with rueckfrage_id {})",
                        p.rueckfrage_id
                    ))
                    .next_de("Trag den Kurs der amtlichen Veröffentlichung in dieser Rückfrage ein."),
            );
        }
        if art == crate::reading::QUESTION {
            crate::reading::answer(ctx, p.rueckfrage_id, vorgang, &p.antwort, &p.inputs).await?;
            let zustand = sqlx::query_scalar("select zustand from vorgang where id = $1")
                .bind(vorgang)
                .fetch_one(ctx.db())
                .await?;
            return Ok(Beantwortet {
                rueckfrage_id: p.rueckfrage_id,
                vorgang_id: vorgang,
                zustand,
                buchung_id: None,
            });
        }
        if let Some(c) = match art.as_str() {
            "buchungstag_fehlt" => Some((
                "a booking day per line (bank_transaction.set_posting_date)",
                "einem Buchungstag je Umsatz",
            )),
            "anfangsdatum_fehlt" => Some((
                "the day of the opening balance (bank_import.set_start_date)",
                "dem Tag des Anfangssaldos (bank_import.set_start_date)",
            )),
            "bankumsaetze_vorgelegt" => Some((
                "an answer per line (bank_transaction.decide_held_back)",
                "einer Antwort je Umsatz (bank_transaction.decide_held_back)",
            )),
            _ => None,
        } {
            return Err(validation(
                format!("this Rückfrage is answered with {}", c.0),
                format!("Diese Rückfrage beantwortest du mit {}.", c.1),
            ));
        }
        if art == "fixkosten_betrag_weicht_ab" || art == "fixkosten_angabe_fehlt" {
            let (en, de) = if art == "fixkosten_angabe_fehlt" {
                (
                    "this Rückfrage is answered by recording the document that supplies the statement (recurring_expense.supplement_inputs, or recurring_expense.update with the Nachtrag)",
                    "Diese Rückfrage beantwortest du, indem du das Dokument erfasst, das die Angabe nachreicht.",
                )
            } else {
                (
                    "this Rückfrage is answered with recurring_expense.clarify_deviation, which takes the Nachtrag",
                    "Diese Rückfrage beantwortest du mit recurring_expense.clarify_deviation; es nimmt den Nachtrag auf.",
                )
            };
            return Err(validation(en, de));
        }
        if art == "bankumsatz_ohne_beleg" {
            return Err(validation(
                "this Rückfrage is answered with bank_transaction.clarify, which takes the details of the answer",
                "Diese Rückfrage beantwortest du unter Bank beim Bankumsatz, mit den Angaben zur Antwort.",
            )
            .next("Send bank_transaction.clarify with bank_transaction_id and answer.")
            .next_de("Öffne den Bankumsatz und wähle dort die Antwort."));
        }
        let codes: Vec<&str> = antworten
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|a| a.as_str())
            .collect();
        if !codes.contains(&p.antwort.as_str()) {
            return Err(validation(
                format!(
                    "{} is no answer to this Rückfrage; answers: {}",
                    p.antwort,
                    codes.join(", ")
                ),
                format!(
                    "{} ist keine Antwort auf diese Rückfrage; Antworten: {}",
                    p.antwort,
                    codes.join(", ")
                ),
            ));
        }
        let bezug: Value = sqlx::query_scalar("select coalesce(bezug, '{}'::jsonb) from rueckfrage where id = $1")
            .bind(p.rueckfrage_id)
            .fetch_one(ctx.db())
            .await?;
        crate::reading::check_inputs(&bezug, &p.antwort, &p.inputs)?;
        // An overpayment of a Rechnung with a line without own tax and with a Kennzahl (41, 21, 43,
        // 48, 45, 60): the kb names no period of the excess, so no answer settles it here; the
        // open Rückfrage keeps the period blocked (ADR 0039, audit 2026-11-24).
        // The excess may be the German tax shown on a reverse-charge invoice: refunded, it stays an
        // overpayment the refund settles; not refunded, the sources do not settle the base (kb
        // reverse-charge-eingangsleistungen.md, later payment with the tax amount): refused.
        let steuer_gezahlt = art == "ueberzahlung" && bezug[crate::abgleich::TAX_SHOWN_PAID] == json!(true);
        if steuer_gezahlt && p.antwort == crate::abgleich::NOT_REFUNDED {
            return Err(validation(
                "if the issuer keeps the tax shown, the sources do not settle the base of the reverse charge; Decuma does not compute a changed base",
                "Behält der Aussteller die ausgewiesene Steuer, bestimmen die Quellen die Bemessungsgrundlage der Steuerschuld des Leistungsempfängers nicht; Decuma rechnet keine geänderte Bemessungsgrundlage.",
            )
            .next("Ask the issuer for a corrected invoice without German tax and the refund, or have the base settled by your tax advisor; the payment period stays open until then.")
            .next_de("Fordere beim Aussteller eine berichtigte Rechnung ohne deutsche Steuer und die Erstattung an, oder lass die Bemessungsgrundlage von deiner steuerlichen Beratung klären; der Zeitraum der Zahlung bleibt bis dahin offen."));
        }
        if art == "ueberzahlung" && !steuer_gezahlt {
            let sperrt: Option<bool> =
                sqlx::query_scalar("select coalesce((bezug->>'sperrt')::boolean, true) from rueckfrage where id = $1")
                    .bind(p.rueckfrage_id)
                    .fetch_one(ctx.db())
                    .await?;
            if sperrt != Some(false) {
                return Err(validation(
                    "the excess lies on a turnover without own tax (for example Kennzahl 41 or 43); in which period it is declared Decuma does not determine, so this answer is not taken",
                    "Der Mehrbetrag liegt auf einem Umsatz ohne eigene Steuer (zum Beispiel Kennzahl 41 oder 43); in welchem Zeitraum er anzumelden ist, bestimmt Decuma nicht, deshalb wird diese Antwort nicht übernommen.",
                )
                .next("Undo the link (bank_transaction.unassign) and link the open amount only, or file the Voranmeldung of this period by hand in Mein ELSTER and record it here as filed elsewhere.")
                .next_de("Löse die Zuordnung und ordne nur den offenen Betrag zu, oder gib die Voranmeldung dieses Zeitraums von Hand in Mein ELSTER ab und erfasse sie hier als extern abgegeben."));
            }
        }
        // ja-wechsel-017 nr 2: a new account starts at 0.00; the difference stays open.
        if art == "anfangssaldo" && p.antwort == "konto_neu" {
            let differenz: Option<Betrag> =
                sqlx::query_scalar("select (bezug->>'differenz')::numeric from rueckfrage where id = $1")
                    .bind(p.rueckfrage_id)
                    .fetch_one(ctx.db())
                    .await?;
            if differenz.is_some_and(|d| !crate::bank::konto_neu_zulaessig(d)) {
                return Err(validation(
                    "a new account starts at 0.00; the difference to the statement stays open",
                    "Ein neues Konto beginnt mit 0,00 €; die Differenz zum Auszug bleibt offen.",
                )
                .next("Correct the opening balance (bank_account.update) or choose another answer.")
                .next_de("Korrigiere den Anfangssaldo oder wähle eine andere Antwort."));
            }
        }
        // The answer decides the issuer's seat: a program's is kept for the person.
        if !crate::reading::by_person(ctx) && crate::kategorie_vorschlag::seat_question(ctx, p.rueckfrage_id).await? {
            sqlx::query("update rueckfrage set bezug = bezug || $2 where id = $1")
                .bind(p.rueckfrage_id)
                .bind(json!({ "proposed": p.antwort, "proposed_inputs": p.inputs }))
                .execute(ctx.db())
                .await?;
            ctx.warn(
                "hold_needs_person",
                "The answer is saved; it decides where the issuer sits, so a person answers the question.",
                "Die Antwort ist gespeichert; sie entscheidet den Sitz des Ausstellers, deshalb beantwortet eine Person die Frage.",
            );
            return Ok(Beantwortet {
                rueckfrage_id: p.rueckfrage_id,
                vorgang_id: vorgang,
                zustand: "rueckfrage".into(),
                buchung_id: None,
            });
        }
        if art == crate::anlage::ASSET_QUESTION && !crate::reading::by_person(ctx) {
            crate::anlage::propose_answer(ctx, p.rueckfrage_id, &p.antwort).await?;
            return Ok(Beantwortet {
                rueckfrage_id: p.rueckfrage_id,
                vorgang_id: vorgang,
                zustand: "rueckfrage".into(),
                buchung_id: None,
            });
        }
        sqlx::query("update rueckfrage set zustand = 'beantwortet', antwort = $2, beantwortet_am = $3 where id = $1")
            .bind(p.rueckfrage_id)
            .bind(&p.antwort)
            .bind(ctx.now)
            .execute(ctx.db())
            .await?;
        let mut buchung_id = None;
        if art == crate::erfassung::GWG_RUECKFRAGE {
            // The choice holds for every asset of the year (§ 6 Abs. 2a Satz 5 EStG); a choice made
            // meanwhile stays.
            sqlx::query(
                "insert into gwg_wahl (mandant_id, betrieb_id, jahr, wahl, erfasst_am)
                 select $1, (r.bezug->>'betrieb_id')::uuid, (r.bezug->>'jahr')::int, $3, $4 from rueckfrage r
                 where r.id = $2 and not exists (select 1 from gwg_wahl w
                   where w.betrieb_id = (r.bezug->>'betrieb_id')::uuid and w.jahr = (r.bezug->>'jahr')::int)",
            )
            .bind(ctx.target.id())
            .bind(p.rueckfrage_id)
            .bind(&p.antwort)
            .bind(ctx.now)
            .execute(ctx.db())
            .await?;
        }
        if art.starts_with("kleinunternehmer_") {
            crate::kleinunternehmer::beantworten(ctx, p.rueckfrage_id, &art, &p.antwort).await?;
            erledigen(ctx, vorgang, "rueckfrage_beantwortet", None).await?;
        } else if art == crate::zahlungsdienstleister::CONTRACT_QUESTION {
            crate::zahlungsdienstleister::answer_contract(ctx, p.rueckfrage_id, &p.antwort).await?;
            erledigen(ctx, vorgang, "rueckfrage_beantwortet", None).await?;
        } else if art == crate::zahlungsdienstleister::BEFORE_SUPPLY_QUESTION {
            crate::zahlungsdienstleister::answer_before_supply(ctx, p.rueckfrage_id, &p.antwort).await?;
            erledigen(ctx, vorgang, "rueckfrage_beantwortet", None).await?;
        } else if art == crate::zahlungsdienstleister::GEBUEHR_RUECKFRAGE {
            buchung_id = crate::zahlungsdienstleister::gebuehr_beantworten(ctx, p.rueckfrage_id, &p.antwort).await?;
            erledigen(ctx, vorgang, "rueckfrage_beantwortet", None).await?;
        } else if art == "ueberzahlung"
            || art.starts_with("card_payment_")
            || art == "voranmeldungszeitraum"
            || art == "serie_unvollstaendig"
            || art == "zahlung_vor_mahnung"
            || art == "anfangssaldo"
            || art == "bankumsatz_doppelt"
        {
            erledigen(ctx, vorgang, "rueckfrage_beantwortet", None).await?;
            if art == "bankumsatz_doppelt" && p.antwort == "dieselbe_zahlung" {
                // The second line still counts in the balance: retiring it is the next step (#44).
                let id = |k: &str| bezug[k].as_str().unwrap_or_default().to_owned();
                let (zweiter, erster) = (id("umsatz_id"), id("erster_umsatz_id"));
                ctx.warn(
                    "retire_duplicate",
                    &format!("The second line still counts in the balance. Next step: retire it with bank_transaction.retire_duplicate (bank_transaction_id {zweiter}, original_id {erster}, and your reason)."),
                    "Der zweite Umsatz zählt noch im Kontostand. Nächster Schritt: Lege ihn als doppelt still; er bleibt als Nachweis gespeichert.",
                );
            }
        } else if art == crate::reading::NOT_A_BELEG && p.antwort == crate::reading::CLOSE_NOT_RELEVANT {
            // The file stays filed with the person's reason; nothing is booked.
            erledigen(ctx, vorgang, "kein_beleg", p.inputs.get("reason").map(|r| r.trim())).await?;
        } else if art == crate::reading::NOT_A_BELEG && p.antwort == crate::reading::KEEP_AS_ATTACHMENT {
            // Further evidence of an existing Buchung (as beleg.assign); its own case is closed.
            let beleg: Option<Uuid> =
                sqlx::query_scalar("select id from beleg where vorgang_id = $1 order by nummer limit 1")
                    .bind(vorgang)
                    .fetch_optional(ctx.db())
                    .await?;
            let buchung_id = p
                .inputs
                .get("buchung_id")
                .and_then(|b| b.trim().parse().ok())
                .unwrap_or_default();
            Zuordnen::handle(
                ZuordnenPayload {
                    beleg_id: beleg.ok_or_else(|| not_found("Beleg", "Diesen Beleg"))?,
                    buchung_id,
                },
                ctx,
            )
            .await?;
        } else if art == crate::reading::NOT_A_BELEG {
            // A Beleg after all: the person enters its data.
            let z = ruhezustand(ctx, vorgang).await?;
            zustand_setzen(ctx, vorgang, z).await?;
        } else if art == "dublette_inhalt" && p.antwort == "derselbe" {
            // The file stays filed; the reason names the Beleg it repeats.
            let nr: Option<i64> = sqlx::query_scalar(
                "select b.nummer from rueckfrage r join beleg b on b.id = r.andere_beleg_id where r.id = $1",
            )
            .bind(p.rueckfrage_id)
            .fetch_optional(ctx.db())
            .await?;
            let notiz = nr.map(|n| format!("Derselbe Beleg wie Beleg {n}"));
            erledigen(ctx, vorgang, "doppelt", notiz.as_deref()).await?;
        } else if art == "dublette_inhalt" {
            // "Nein, ein anderer": a Beleg of its own; its Vorschlag waits for the person.
            let z = ruhezustand(ctx, vorgang).await?;
            zustand_setzen(ctx, vorgang, z).await?;
        } else if art == crate::rechnungspruefung::EMPFAENGER_RUECKFRAGE && p.antwort == "nicht_fuer_uns" {
            // No Beleg of the business (verdict 7a): closed without a Buchung.
            erledigen(ctx, vorgang, "kein_beleg_des_betriebs", None).await?;
        } else if art == crate::rechnungspruefung::SITZ_RUECKFRAGE && p.antwort != "inland" {
            // An issuer abroad: the capture with German Vorsteuer is not booked; the person books
            // again with the Kategorie of a service from abroad (§ 13b UStG).
            let z = ruhezustand(ctx, vorgang).await?;
            zustand_setzen(ctx, vorgang, z).await?;
            ctx.warn(
                "aussteller_im_ausland",
                "The issuer sits abroad: book the invoice again with the Kategorie for a service from abroad; German tax on it is no Vorsteuer.",
                "Der Aussteller sitzt im Ausland: Erfasse die Rechnung neu mit der Kategorie für eine Leistung aus dem Ausland; deutsche Steuer darauf ist keine Vorsteuer.",
            );
        } else if art == "credit_note_kind" || art == "credit_note_original" {
            // The kind, or the number of the corrected invoice, as the person gave it: the credit
            // note is settled again from the books (rules 1, 2 and 6), its Vorschlag once found.
            let beleg: Option<Uuid> = bezug["beleg_id"].as_str().and_then(|b| b.parse().ok());
            let beleg = beleg.ok_or_else(|| internal("credit note question without beleg_id"))?;
            let mut felder = verlauf(ctx, beleg)
                .await?
                .into_iter()
                .next()
                .map(|d| d.felder)
                .unwrap_or_default();
            if let Some(nr) = p.inputs.get("corrects_invoice_number") {
                felder = crate::reading::set_field(&felder, "corrects_invoice_number", nr.trim())?;
                let begruendung = ctx.begruendung().map(str::to_owned);
                belegdaten_schreiben(ctx, beleg, "person", &felder, begruendung.as_deref()).await?;
            }
            gutschrift_fragen(ctx, vorgang, beleg, &felder).await?;
            if offene_rueckfragen(ctx, vorgang).await? == 0 {
                let z = ruhezustand(ctx, vorgang).await?;
                zustand_setzen(ctx, vorgang, z).await?;
            }
        } else if art == "self_billing_agreement" && p.antwort == crate::gutschrift::NOT_AGREED {
            // No prior agreement: the document is no invoice (kb "Erhaltene Gutschrift", Nummer 5).
            let z = ruhezustand(ctx, vorgang).await?;
            zustand_setzen(ctx, vorgang, z).await?;
            let (en, de) = crate::gutschrift::NOT_AGREED_NEXT;
            ctx.warn("self_billing_not_agreed", en, de);
        } else if art == "kategorie_waehlen" && p.antwort == crate::kategorie_vorschlag::SEAT_CHANGE.0 {
            crate::kategorie_vorschlag::seat_forget(ctx, vorgang, p.rueckfrage_id).await?;
        } else if art == "kategorie_waehlen" && crate::kategorie_vorschlag::event_answer(&p.antwort) {
            crate::kategorie_vorschlag::event_answered(ctx, vorgang, &p.antwort).await?;
        } else if art == "kategorie_waehlen" && p.antwort == crate::kategorie_vorschlag::OTHER_SUPPLY.0 {
            crate::kategorie_vorschlag::other_supply(ctx, vorgang).await?;
        } else if art == crate::anlage::ASSET_QUESTION {
            crate::anlage::answer_asset(ctx, p.rueckfrage_id, vorgang, &p.antwort, &bezug).await?;
            if offene_rueckfragen(ctx, vorgang).await? == 0 {
                let z = ruhezustand(ctx, vorgang).await?;
                zustand_setzen(ctx, vorgang, z).await?;
                release_held(ctx, vorgang).await?;
            }
        } else if art == "kategorie_waehlen" && crate::kategorie_vorschlag::steuerschuld_antwort(&p.antwort) {
            crate::kategorie_vorschlag::seat_remember(ctx, vorgang, p.rueckfrage_id, &p.antwort, &[]).await?;
            crate::kategorie_vorschlag::steuerschuld_beantworten(ctx, vorgang, &p.antwort).await?;
            crate::anlage::asset_guard(ctx, vorgang).await?;
        } else if art == "kategorie_waehlen" {
            let mut gewaehlt: Vec<String> = p.inputs.values().cloned().collect();
            gewaehlt.push(p.antwort.clone());
            crate::kategorie_vorschlag::seat_remember(ctx, vorgang, p.rueckfrage_id, &p.antwort, &gewaehlt).await?;
            // The person's tap is the Kategorie; it becomes the Vorschlag, booked on "Passt".
            crate::kategorie_vorschlag::beantworten(ctx, p.rueckfrage_id, vorgang, &p.inputs).await?;
            crate::anlage::asset_guard(ctx, vorgang).await?;
        } else {
            let z = ruhezustand(ctx, vorgang).await?;
            zustand_setzen(ctx, vorgang, z).await?;
            let vorschlag: Option<Value> = sqlx::query_scalar("select vorschlag from vorgang where id = $1")
                .bind(vorgang)
                .fetch_one(ctx.db())
                .await?;
            let recipient_settled = art == crate::rechnungspruefung::EMPFAENGER_RUECKFRAGE
                && crate::rechnungspruefung::EmpfaengerAntwort::aus(&p.antwort).is_some_and(|a| {
                    crate::rechnungspruefung::empfaenger_wirkung(a)
                        == crate::rechnungspruefung::EmpfaengerWirkung::MitVorsteuer
                });
            // The recipient's question does not hide that the day of the supply is missing (re-eingang-037
            // Nr. 9): it is asked next, and nothing is booked before.
            let day_asked = recipient_settled && crate::reading::ask_missing_day(ctx, vorgang).await?;
            // Nothing proposed yet, or a Kategorie nobody confirmed: the case goes on as after a reading.
            let unconfirmed = vorschlag
                .as_ref()
                .is_none_or(|v| v["origin"].as_array().is_some_and(|o| !o.is_empty()));
            // A Kategorie proposed beside the question: once no question is left, the question about a
            // possible asset comes now, as after a reading (abschliessen); the proposal waits in it.
            let beside = vorschlag
                .as_ref()
                .is_some_and(|v| v["origin"].as_array().is_some_and(|o| !o.is_empty()));
            if beside
                && !day_asked
                && offene_rueckfragen(ctx, vorgang).await? == 0
                && crate::anlage::asset_guard(ctx, vorgang).await?.is_some()
            {
                let held: Option<Value> = sqlx::query_scalar("select held from vorgang where id = $1")
                    .bind(vorgang)
                    .fetch_one(ctx.db())
                    .await?;
                let mut held: Vec<String> = held.and_then(|h| serde_json::from_value(h).ok()).unwrap_or_default();
                held.push(crate::anlage::ASSET_QUESTION.into());
                set_held(ctx, vorgang, &held).await?;
            }
            if art == crate::rechnungspruefung::EMPFAENGER_RUECKFRAGE && unconfirmed && !day_asked {
                ready_after_answer(ctx, vorgang).await?;
            }
            if let Some(v) = vorschlag
                .filter(|_| !day_asked)
                .and_then(|v| serde_json::from_value::<Vorschlag>(v).ok())
                // A Kategorie proposed beside this question is not confirmed by its answer (ADR
                // 0045: nothing is booked before "Passt"); a capture that was asked has no Herkunft.
                .filter(|v| v.herkunft.is_empty())
            {
                let mut e = v.erfassung;
                e.vorgang_id = Some(vorgang);
                // The answer whether the open own Anzahlungen belong to this supplier's invoice.
                if art == crate::anzahlung::ZUGEHOERIG {
                    let k: Option<Value> =
                        sqlx::query_scalar("select bezug->'kandidaten' from rueckfrage where id = $1")
                            .bind(p.rueckfrage_id)
                            .fetch_one(ctx.db())
                            .await?;
                    e.prepayments = Some(if p.antwort == "anzahlung_gehoert_dazu" {
                        k.and_then(|k| serde_json::from_value(k).ok()).unwrap_or_default()
                    } else {
                        vec![]
                    });
                }
                // A gating flag of the reading holds the capture: the answer is kept, nothing is
                // booked (reading::flag_hold, the same gate as erfassen).
                if !held_capture(ctx, &e).await? {
                    buchung_id = crate::erfassung::erfassen(ctx, e, None, None, None)
                        .await
                        .map_err(Error::without_retry)?
                        .buchung_id;
                }
            }
        }
        let zustand = sqlx::query_scalar("select zustand from vorgang where id = $1")
            .bind(vorgang)
            .fetch_one(ctx.db())
            .await?;
        Ok(Beantwortet {
            rueckfrage_id: p.rueckfrage_id,
            vorgang_id: vorgang,
            zustand,
            buchung_id,
        })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RueckfrageId {
    #[serde(rename = "question_id")]
    pub rueckfrage_id: Uuid,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "EingangZurueckgezogen")]
pub struct Zurueckgezogen {
    #[serde(rename = "question_id")]
    pub rueckfrage_id: Uuid,
    #[serde(rename = "case_id")]
    pub vorgang_id: Uuid,
    #[serde(rename = "state")]
    pub zustand: String,
}

pub struct RueckfrageZurueckziehen;

impl Command for RueckfrageZurueckziehen {
    const NAME: &'static str = "question.withdraw";
    const DESCRIPTION: &'static str = "Withdraw an open question; the case returns to the state before it.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = RueckfrageId;
    type Output = Zurueckgezogen;
    async fn handle(p: RueckfrageId, ctx: &mut Ctx) -> Result<Zurueckgezogen, Error> {
        let (vorgang, art, _) = offene_rueckfrage(ctx, p.rueckfrage_id).await?;
        // Its lines count in the balance already: they are dated, not withdrawn.
        if art == "buchungstag_fehlt" || art == "anfangsdatum_fehlt" {
            return Err(validation(
                "this Rückfrage holds lines of a statement that count in the balance; give their booking day (bank_transaction.set_posting_date)",
                "Diese Rückfrage hält Umsätze eines Auszugs, die im Kontostand zählen; gib ihren Buchungstag an.",
            ));
        }
        if !crate::reading::by_person(ctx) && crate::kategorie_vorschlag::seat_question(ctx, p.rueckfrage_id).await? {
            return Err(Error::new(
                Code::NeedsHuman,
                "where the issuer sits only a person says: this question is withdrawn by a person",
            )
            .de("Wo der Aussteller sitzt, sagt eine Person: Diese Rückfrage zieht eine Person zurück.")
            .next("A person answers it (question.answer).")
            .next_de("Beantworte die Rückfrage selbst."));
        }
        if !crate::reading::by_person(ctx) && crate::reading::is_date_question(ctx, p.rueckfrage_id).await? {
            return Err(Error::new(
                Code::NeedsHuman,
                "the day of a Beleg in doubt only a person states: this question is withdrawn by a person",
            )
            .de("Ein zweifelhaftes Datum des Belegs bestimmt eine Person: Diese Rückfrage zieht eine Person zurück.")
            .next("A person looks at the Beleg and answers it (question.answer).")
            .next_de("Prüfe den Beleg und beantworte die Rückfrage selbst."));
        }
        // Proposed beside the question, before the checks its answer runs.
        crate::kategorie_vorschlag::drop_beside(ctx, vorgang).await?;
        if art == crate::anlage::ASSET_QUESTION {
            if !crate::reading::by_person(ctx) {
                return Err(Error::new(
                    Code::NeedsHuman,
                    "whether a line is an asset only a person states: this question is withdrawn by a person",
                )
                .de("Ob eine Zeile ein Wirtschaftsgut ist, sagt eine Person: Diese Rückfrage zieht eine Person zurück.")
                .next("A person answers it (question.answer).")
                .next_de("Beantworte die Rückfrage selbst."));
            }
            ctx.warn(
                "proposal_withdrawn",
                "The proposal that waited for this answer is withdrawn with the question: capture the Beleg (buchung.record).",
                "Der Vorschlag, der auf diese Antwort wartete, entfällt mit der Rückfrage: Erfasse den Beleg selbst.",
            );
        }
        sqlx::query("update rueckfrage set zustand = 'zurueckgezogen', beantwortet_am = $2 where id = $1")
            .bind(p.rueckfrage_id)
            .bind(ctx.now)
            .execute(ctx.db())
            .await?;
        let z = ruhezustand(ctx, vorgang).await?;
        zustand_setzen(ctx, vorgang, z).await?;
        Ok(Zurueckgezogen {
            rueckfrage_id: p.rueckfrage_id,
            vorgang_id: vorgang,
            zustand: "zurueckgezogen".into(),
        })
    }
}

/// One Einlieferung over a Kanal of Work 1 (`email`, `webhook`): `alle` are the hashes of every
/// stored file (an e-mail keeps the whole message too), `belege` those that become one Beleg
/// each, with a Vorgang where the Mandant has a Betrieb. `felder` (records delivered with their
/// fields) become the Belegdaten of each of these Belege, source `struktur`. A file that is a
/// Beleg already is not taken twice while the duplicates setting is `ablehnen`.
pub async fn einliefern_kanal(
    ctx: &mut Ctx,
    kanal: &str,
    schluessel: &str,
    alle: &[Vec<u8>],
    belege: &[Vec<u8>],
    felder: Option<&Felder>,
) -> Result<(Uuid, Vec<Uuid>), Error> {
    let einlieferung = Uuid::new_v4();
    sqlx::query(
        "insert into einlieferung (mandant_id, id, kanal, actor, schluessel, seiten, eingegangen_am)
         values ($1, $2, $3, $4, $5, $6, $7)",
    )
    .bind(ctx.target.id())
    .bind(einlieferung)
    .bind(kanal)
    .bind(actor_json(ctx)?)
    .bind(schluessel)
    .bind(alle)
    .bind(ctx.now)
    .execute(ctx.db())
    .await?;
    let betrieb = if hat_betrieb(ctx).await? {
        Some(betrieb(ctx, None).await?)
    } else {
        None
    };
    let ablehnen = dubletten_einstellung(ctx).await? == "ablehnen";
    let mut ids = vec![];
    for seite in belege {
        let seiten = vec![seite.clone()];
        let frueher: Option<Uuid> = sqlx::query_scalar(
            "select id from beleg where identitaet = $1 and dublette_von is null order by nummer limit 1",
        )
        .bind(sha256(&seiten.concat()))
        .fetch_optional(ctx.db())
        .await?;
        if let (Some(id), true) = (frueher, ablehnen) {
            ids.push(id);
            continue;
        }
        let vorgang = match betrieb {
            Some(b) => Some(vorgang_anlegen(ctx, b).await?),
            None => None,
        };
        let beleg = neuer_beleg(ctx, &seiten, Some(einlieferung), vorgang, frueher, &[], None).await?;
        if let Some(f) = felder {
            struktur_abschliessen(ctx, beleg, vorgang, f.clone()).await?;
        }
        ids.push(beleg);
    }
    Ok((einlieferung, ids))
}

/// A Vorgang without Beleg with an open Rückfrage (an e-mail that holds an invoice only as a
/// link); none for a Mandant without Betrieb.
pub async fn rueckfrage_ohne_beleg(
    ctx: &mut Ctx,
    art: &str,
    antworten: &[&str],
    bezug: Value,
) -> Result<Option<Uuid>, Error> {
    if !hat_betrieb(ctx).await? {
        return Ok(None);
    }
    let b = betrieb(ctx, None).await?;
    let v = vorgang_anlegen(ctx, b).await?;
    Ok(Some(rueckfrage_anlegen(ctx, v, art, antworten, bezug).await?))
}

/// Answers the Rückfrage `kurs_fehlt` once its rate exists: books the waiting Vorschlag.
pub(crate) async fn kurs_rueckfrage_beantworten(ctx: &mut Ctx, id: Uuid) -> Result<Option<Uuid>, Error> {
    ctx.check_books_belege()?;
    let (vorgang, art, _) = offene_rueckfrage(ctx, id).await?;
    if art != "kurs_fehlt" {
        return Err(validation(
            "this Rückfrage does not ask for a rate",
            "Diese Rückfrage fragt nicht nach einem Kurs.",
        ));
    }
    sqlx::query(
        "update rueckfrage set zustand = 'beantwortet', antwort = 'kurs_erfasst', beantwortet_am = $2 where id = $1",
    )
    .bind(id)
    .bind(ctx.now)
    .execute(ctx.db())
    .await?;
    let z = ruhezustand(ctx, vorgang).await?;
    zustand_setzen(ctx, vorgang, z).await?;
    let vorschlag: Option<Value> = sqlx::query_scalar("select vorschlag from vorgang where id = $1")
        .bind(vorgang)
        .fetch_one(ctx.db())
        .await?;
    let Some(v) = vorschlag.and_then(|v| serde_json::from_value::<Vorschlag>(v).ok()) else {
        return Ok(None);
    };
    let mut e = v.erfassung;
    e.vorgang_id = Some(vorgang);
    // The rate is kept, the Beleg waits.
    if held_capture(ctx, &e).await? {
        return Ok(None);
    }
    Ok(crate::erfassung::erfassen(ctx, e, None, None, None)
        .await
        .map_err(Error::without_retry)?
        .buchung_id)
}

/// Whether a gate holds the capture an answer would book (reading::flag_hold, anlage::hold_capture):
/// the answer is kept, nothing is booked, and the warning says why.
async fn held_capture(ctx: &mut Ctx, e: &Erfassung) -> Result<bool, Error> {
    let halt = match e.beleg_id {
        Some(b) => crate::reading::flag_hold(ctx, b, crate::reading::Booking::Capture(e), None).await?,
        None => None,
    };
    let halt = match halt {
        Some(x) => Some(x),
        None => crate::anlage::hold_capture(ctx, e, None).await?,
    };
    let Some(halt) = halt else { return Ok(false) };
    let (en, de) = crate::reading::HELD_BY_READING;
    if halt.code == Code::NeedsHuman {
        let en = format!("Your answer is kept; the Beleg is not booked yet: {}.", halt.message);
        let de = halt.message_de.unwrap_or_else(|| de.into());
        ctx.warn(
            "needs_human",
            &en,
            &format!("Deine Antwort ist gespeichert; gebucht wird der Beleg noch nicht. {de}"),
        );
    } else {
        ctx.warn("held_by_reading", en, de);
    }
    Ok(true)
}

/// The Belegdaten of the first page that is a structured E-Rechnung (an XML file, or a PDF with
/// an embedded `factur-x.xml`); a structured file of a profile that does not meet the standard
/// warns `no_e_invoice_profile` and is kept as an ordinary document.
async fn strukturiert_lesen(
    ctx: &mut Ctx,
    seiten: &[Vec<u8>],
) -> Result<(Option<Felder>, Option<crate::erechnung_lesen::EInvoice>), Error> {
    use crate::erechnung_lesen::{EInvoice, Gelesen};
    let decuma_commands::Target::Mandant(m) = ctx.target else {
        return Ok((None, None));
    };
    let ablage = ctx.services.get::<Ablage>()?;
    let mut status = None;
    let mut files = vec![];
    let mut wanted: Vec<(String, decuma_commands::ask::Fetch<Gelesen>)> = vec![];
    let mut only_xml = true;
    for h in seiten {
        let hash: [u8; 32] = h.as_slice().try_into().map_err(internal)?;
        let d = ablage.metadata(ctx.db(), m, &hash).await?;
        let xml = d.medientyp == "application/xml";
        only_xml &= xml;
        if xml || d.medientyp == "application/pdf" {
            let a = ablage.clone();
            files.push(h);
            wanted.push((
                hex::encode(h),
                Box::new(move || {
                    Box::pin(async move {
                        let b = a.content(m, &hash).await?;
                        Ok(if xml {
                            crate::erechnung_lesen::xml(&String::from_utf8_lossy(&b))
                        } else {
                            crate::erechnung_lesen::pdf(&b)
                        })
                    })
                }),
            ));
        }
    }
    let read = ctx
        .fetch(wanted, move |v| {
            only_xml || v.iter().any(|g| matches!(**g, Gelesen::ERechnung { .. }))
        })
        .await?;
    for (h, g) in files.into_iter().zip(read) {
        let s = EInvoice::of(&g, &hex::encode(h));
        match &*g {
            Gelesen::ERechnung { felder, .. } => return Ok((Some((**felder).clone()), s)),
            Gelesen::KeinStandard { kennung } => ctx.warn(
                "no_e_invoice_profile",
                &format!("The file carries invoice data of the profile {kennung:?}, which is no E-Rechnung under § 14 Abs. 1 UStG; it is kept as an ordinary document and its data are not read."),
                &format!("Die Datei enthält Rechnungsdaten des Profils {kennung:?}, das keine E-Rechnung nach § 14 Abs. 1 UStG ist; sie wird als gewöhnlicher Beleg abgelegt, ihre Daten werden nicht gelesen."),
            ),
            Gelesen::Fehlerhaft { .. } => ctx.warn(
                "e_invoice_malformed",
                "The invoice file fails the syntax or schema check: it is no E-Rechnung but another invoice (sonstige Rechnung); its validation report is kept with the Beleg (beleg.get e_invoice).",
                "Die Rechnungsdatei besteht die Prüfung von Syntax oder Schema nicht: Sie ist keine E-Rechnung, sondern eine sonstige Rechnung; ihr Prüfbericht wird beim Beleg aufbewahrt.",
            ),
            Gelesen::Keine => {}
        }
        status = status.or(s);
    }
    Ok((None, status))
}
