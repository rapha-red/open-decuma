//! Normalisers of bank statement files: camt.053.001.08, MT940 and CSV by a mapping profile, each
//! into one `Auszug` (balances and lines). Formats and fields from the kb document
//! `banking/kontoauszugsformate-camt-und-mt940.md` (DK Anlage 3, Version 26.11, Kapitel 7, and
//! Version 3.8, Kapitel 8 for MT940). A file is read as data only: nothing in it is executed,
//! resolved or fetched; an XML file with a DOCTYPE or an unknown entity is refused.

use chrono::{Datelike, NaiveDate};
use decuma_commands::Error;
use decuma_core::Betrag;
use quick_xml::events::Event;
use serde::{Deserialize, Serialize};

use crate::{DE, validation};

pub const CAMT_053_08: &str = "urn:iso:std:iso:20022:tech:xsd:camt.053.001.08";
pub const FORMATE: &str = "camt.053.001.08, MT940, CSV mit Zuordnungsprofil";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Saldo {
    #[serde(rename = "amount")]
    pub betrag: Betrag,
    #[serde(rename = "date")]
    pub datum: NaiveDate,
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Line {
    pub buchungstag: NaiveDate,
    pub valuta: Option<NaiveDate>,
    /// Credit positive, debit negative.
    pub betrag: Betrag,
    pub name: Option<String>,
    pub iban: Option<String>,
    pub verwendungszweck: String,
    pub bankreferenz: Option<String>,
    /// A reversal (camt `RvslInd`): the sign stays that of the credit or debit mark.
    pub storno: bool,
    /// The end-to-end reference: camt `Refs/EndToEndId` (not `NOTPROVIDED`), MT940 `EREF+`.
    pub ende_zu_ende_referenz: Option<String>,
    /// For an item of a batch entry (several `TxDtls`): the entry's total; its bank reference is
    /// `bankreferenz`.
    pub eintrag_betrag: Option<Betrag>,
    /// The reason of a returned payment as the bank gives it (camt `TxDtls/RtrInf`: the code of
    /// `Rsn`, else `AddtlInf`).
    pub return_reason: Option<String>,
    /// The amount of the payment in the currency it was made in, as the statement names it.
    pub original: Option<Original>,
    /// MT940: the booking date as the file gives it, month and day without a year.
    pub buchungstag_ohne_jahr: Option<(u32, u32)>,
    /// MT940 without booking date: the date of the closing balance of a one-day statement.
    pub buchungstag_abgeleitet: bool,
    /// MT940 without booking date over several days: `buchungstag` is unknown (it holds the value
    /// date as a hint only); the line waits for a Rückfrage and is neither booked nor counted.
    pub buchungstag_offen: bool,
    /// The structured field `:86:` of MT940 beyond reference text, name and IBAN; read, not stored.
    pub mt86: Option<Mt86>,
}

/// The original amount of a line (a card payment abroad), evidence for the Abgleich.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[schemars(rename = "BankOriginalAmount")]
pub struct Original {
    /// Without sign.
    pub amount: Betrag,
    pub currency: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exchange_rate: Option<Betrag>,
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Mt86 {
    pub geschaeftsvorfallcode: String,
    pub buchungstext: Option<String>,
    pub primanota: Option<String>,
    pub ende_zu_ende_referenz: Option<String>,
    pub bic: Option<String>,
}

#[derive(Debug)]
pub struct Auszug {
    pub format: &'static str,
    /// The account the file names, if it names an IBAN.
    pub iban: Option<String>,
    /// The account as the file names it (camt `Acct/Id`, MT940 `:25:`).
    pub konto: Option<String>,
    /// The statement number (camt `ElctrncSeqNb`, MT940 `:28C:`).
    pub nummer: Option<u32>,
    /// The opening and closing balance; none for a CSV file without a balance column.
    pub salden: Option<Salden>,
    /// MT940 whose opening balance has no date (`000000`): every line waits for it.
    pub anfangsdatum_fehlt: bool,
    pub zeilen: Vec<Line>,
    /// The currency of the account as the file states it (camt `Acct/Ccy`, MT940 the balances);
    /// none for CSV, which states none.
    pub waehrung: Option<String>,
    /// Read from the bank by a sync (`bank_transaction.deliver` with `source` fetch, ADR 0060): a
    /// line without bank reference is paired with held lines by counterparty, never held back.
    pub abgerufen: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct Salden {
    pub anfang: Saldo,
    pub ende: Saldo,
}

impl Auszug {
    /// The day of the last line, else of the closing balance.
    pub fn bis(&self) -> Option<NaiveDate> {
        self.zeilen
            .iter()
            .map(|z| z.buchungstag)
            .max()
            .or(self.salden.map(|s| s.ende.datum))
    }
}

// ---------- mapping profile ----------

impl Kodierung {
    pub fn name(self) -> &'static str {
        match self {
            Kodierung::Utf8 => "UTF-8",
            Kodierung::Latin1 => "ISO 8859-1",
            Kodierung::Windows1252 => "Windows-1252",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub enum Kodierung {
    #[serde(rename = "utf-8")]
    Utf8,
    #[serde(rename = "iso-8859-1")]
    Latin1,
    #[serde(rename = "windows-1252")]
    Windows1252,
}

/// The date formats a CSV mapping profile can name, as data: the name and its chrono pattern.
/// A new format is one line here.
pub const DATUMSFORMATE: &[(&str, &str)] = &[
    ("TT.MM.JJJJ", "%d.%m.%Y"),
    ("JJJJ-MM-TT", "%Y-%m-%d"),
    ("TT.MM.JJ", "%d.%m.%y"),
    ("TT-MM-JJJJ", "%d-%m-%Y"),
    ("TT-MM-JJ", "%d-%m-%y"),
    ("TT/MM/JJJJ", "%d/%m/%Y"),
    ("TT/MM/JJ", "%d/%m/%y"),
    ("JJJJ/MM/TT", "%Y/%m/%d"),
    ("JJJJ.MM.TT", "%Y.%m.%d"),
    ("MM/TT/JJJJ", "%m/%d/%Y"),
];

fn datumsformat_namen() -> Vec<&'static str> {
    DATUMSFORMATE.iter().map(|(n, _)| *n).collect()
}

/// One of [`DATUMSFORMATE`] by name.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct Datumsformat(String);

impl Datumsformat {
    /// A date in this format.
    /// Exactly in this format (four digits for JJJJ, two for TT and MM); JJ is a year of 2000 to 2099.
    pub fn lesen(&self, s: &str) -> Option<NaiveDate> {
        let s = s.trim();
        let mut d = NaiveDate::parse_from_str(s, self.muster()).ok()?;
        if self.muster().contains("%y") && d.year() < 2000 {
            d = d.with_year(d.year() + 100)?;
        }
        (d.format(self.muster()).to_string() == s).then_some(d)
    }
    fn muster(&self) -> &'static str {
        DATUMSFORMATE
            .iter()
            .find(|(n, _)| *n == self.0)
            .map(|(_, m)| *m)
            .expect("checked when read")
    }
}

impl<'de> Deserialize<'de> for Datumsformat {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        if datumsformat_namen().contains(&s.as_str()) {
            Ok(Self(s))
        } else {
            Err(serde::de::Error::custom(format!(
                "unknown variant `{s}`, expected one of {}",
                datumsformat_namen()
                    .iter()
                    .map(|n| format!("`{n}`"))
                    .collect::<Vec<_>>()
                    .join(", ")
            )))
        }
    }
}

impl schemars::JsonSchema for Datumsformat {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "Datumsformat".into()
    }
    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({ "type": "string", "enum": datumsformat_namen() })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Spalten {
    #[serde(rename = "posting_date", alias = "buchungstag")]
    pub buchungstag: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(rename = "value_date", alias = "valuta")]
    pub valuta: Option<usize>,
    #[serde(rename = "amount")]
    pub betrag: usize,
    /// The balance after the line; without it the import cannot check the balances of the file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub saldo: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub iban: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(rename = "remittance_info", alias = "verwendungszweck")]
    pub verwendungszweck: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(rename = "bank_reference", alias = "bankreferenz")]
    pub bankreferenz: Option<usize>,
    /// The amount in the currency the payment was made in, its currency and the rate, where the
    /// statement names them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub original_amount: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub original_currency: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub original_rate: Option<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Vorzeichen {
    /// The amount carries its sign (`-200,00` is a debit).
    ImBetrag,
    /// A column says debit or credit; the amount has no sign.
    Kennzeichen {
        #[serde(rename = "column")]
        spalte: usize,
        soll: String,
        haben: String,
    },
}

impl Vorzeichen {
    /// The signed amount: as it stands, or by the mark of the mark column (an amount without sign).
    pub fn gerichtet(&self, b: Betrag, kennzeichen: Option<&str>) -> Option<Betrag> {
        match self {
            Vorzeichen::ImBetrag => Some(b),
            Vorzeichen::Kennzeichen { soll, haben, .. } => {
                let k = kennzeichen?.trim();
                match () {
                    _ if b.is_sign_negative() => None,
                    _ if k == soll => Some(-b),
                    _ if k == haben => Some(b),
                    _ => None,
                }
            }
        }
    }
}

/// Which column holds which field, date and number format, sign convention, lines to skip and
/// the text encoding. Columns count from 1.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Profil {
    pub trennzeichen: char,
    #[serde(rename = "encoding", alias = "kodierung")]
    pub kodierung: Kodierung,
    pub kopfzeilen: usize,
    /// The headings of the last skipped line, word for word; a file with others is refused.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ueberschriften: Option<Vec<String>>,
    /// The file has no header row; stated instead of `ueberschriften`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ohne_ueberschriften: bool,
    #[serde(default)]
    pub fusszeilen: usize,
    pub datumsformat: Datumsformat,
    pub dezimaltrenner: char,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tausendertrenner: Option<char>,
    #[serde(rename = "columns")]
    pub spalten: Spalten,
    pub vorzeichen: Vorzeichen,
    /// The currency the account of the file is kept in (ISO 4217); none: EUR. A file read with
    /// this profile is imported only into a Bankkonto of that currency.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub currency: Option<String>,
}

impl Profil {
    pub fn pruefen(&self) -> Result<(), Error> {
        let s = &self.spalten;
        let mut n = vec![s.buchungstag, s.betrag];
        n.extend(
            [
                s.saldo,
                s.valuta,
                s.name,
                s.iban,
                s.verwendungszweck,
                s.bankreferenz,
                s.original_amount,
                s.original_currency,
                s.original_rate,
            ]
            .into_iter()
            .flatten(),
        );
        if s.original_amount.is_some() != s.original_currency.is_some() {
            return Err(validation(
                "original_amount and original_currency are mapped together",
                "Ursprungsbetrag und Ursprungswährung werden zusammen zugeordnet.",
            ));
        }
        if let Vorzeichen::Kennzeichen { spalte, .. } = &self.vorzeichen {
            n.push(*spalte);
        }
        if n.contains(&0) {
            return Err(validation("columns count from 1", "Spalten zählen ab 1."));
        }
        if let Some(w) = &self.currency {
            crate::waehrung::waehrung_pruefen(w)?;
        }
        if self.ueberschriften.is_some() == self.ohne_ueberschriften {
            return Err(validation(
                "a profile names the headings of the file word for word (ueberschriften) or states that it has no header row (ohne_ueberschriften)",
                "Ein Profil nennt die Überschriften der Datei wörtlich (ueberschriften) oder sagt, dass sie keine Überschriftenzeile hat (ohne_ueberschriften).",
            ));
        }
        if self.ueberschriften.is_some() && self.kopfzeilen == 0 {
            return Err(validation(
                "headings are the last of the skipped lines; kopfzeilen is 0",
                "Die Überschriften sind die letzte der übersprungenen Zeilen; kopfzeilen ist 0.",
            ));
        }
        if self.dezimaltrenner == self.trennzeichen || Some(self.dezimaltrenner) == self.tausendertrenner {
            return Err(validation(
                "the decimal separator equals the delimiter or the thousands separator",
                "Das Dezimalzeichen gleicht dem Trennzeichen oder dem Tausendertrennzeichen.",
            ));
        }
        Ok(())
    }
}

// ---------- detection ----------

pub(crate) fn ohne_bom(b: &[u8]) -> &[u8] {
    b.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(b)
}

fn unbekannt() -> Error {
    validation(
        format!("the format of the file is not recognised; accepted: {FORMATE}"),
        format!("Das Format der Datei ist unbekannt; angenommen werden: {FORMATE}."),
    )
    .next("Export the statement as camt.053 (version 08) or MT940; for a CSV file create a mapping profile (template: the example profile) and give it with the import.")
    .next_de("Exportiere den Auszug als camt.053 (Version 08) oder MT940; für eine CSV-Datei lege ein Zuordnungsprofil an (Vorlage: Beispielprofil) und gib es beim Import an.")
}

fn ist_xml(b: &[u8]) -> bool {
    let start = b.iter().position(|c| !c.is_ascii_whitespace()).unwrap_or(b.len());
    b[start..].starts_with(b"<")
}

fn ist_mt940(b: &[u8]) -> bool {
    let mut zeilen = b.split(|&c| c == b'\n');
    zeilen.clone().any(|l| l.starts_with(b":20:")) && zeilen.any(|l| l.starts_with(b":60F:") || l.starts_with(b":60M:"))
}

/// Neither camt nor MT940: a file read by a mapping profile.
pub fn ist_csv(bytes: &[u8]) -> bool {
    let b = ohne_bom(bytes);
    !ist_xml(b) && !ist_mt940(b)
}

/// Reads a bank file: camt by its root namespace, MT940 by its fields `:20:` and `:60F:`/`:60M:`,
/// else CSV by `profil`. Without a profile a file of neither kind is of an unknown format. Each
/// statement is returned with its balance check done; `kodierung` is the encoding of an MT940 file.
pub fn lesen(bytes: &[u8], profil: Option<&Profil>, kodierung: Option<Kodierung>) -> Result<Vec<Auszug>, Error> {
    let b = ohne_bom(bytes);
    let v = if ist_xml(b) {
        vec![camt(b)?]
    } else if ist_mt940(b) {
        // The encoding of an MT940 file is not predictable (Kapitel 8.1 Nr. 9): as set, invalid
        // bytes refused rather than replaced; unset, UTF-8 if valid, else ISO 8859-1.
        let text = match kodierung {
            Some(k) => dekodieren(b, k).ok_or_else(|| {
                kaputt(
                    format!("the file holds bytes that are not {}", k.name()),
                    format!("Die Datei enthält Bytes, die nicht {} sind.", k.name()),
                )
                .next("Choose the encoding the bank names for its MT940 export, or load the statement as camt.053.")
                .next_de("Wähle den Zeichensatz, den die Bank für ihren MT940-Export nennt, oder lade den Auszug als camt.053.")
            })?,
            None => latin1_oder_utf8(b),
        };
        let zeilen: Vec<&str> = text.lines().map(str::trim_end).collect();
        mt940(&zeilen)?
    } else {
        match profil {
            Some(p) => vec![csv(bytes, p)?],
            None => return Err(unbekannt()),
        }
    };
    for a in &v {
        saldenprobe(a)?;
    }
    Ok(v)
}

/// The statements of one file as one: they name one account and each opens where the one before
/// closed. Lines never move to a statement of another account.
pub fn ein_auszug(v: Vec<Auszug>) -> Result<Auszug, Error> {
    let mut konten: Vec<&str> = v.iter().filter_map(|a| a.konto.as_deref()).collect();
    konten.dedup();
    if konten.len() > 1 {
        let k = konten.join(", ");
        return Err(validation(
            format!("the file holds statements of several accounts ({k}); one import is one Bankkonto"),
            format!("Die Datei enthält Auszüge mehrerer Konten ({k}); ein Import gilt einem Bankkonto."),
        )
        .next("Export the statements of each account as a file of its own and import each into its Bankkonto.")
        .next_de("Exportiere die Auszüge jedes Kontos als eigene Datei und importiere jede in ihr Bankkonto."));
    }
    let mut it = v.into_iter();
    let mut a = it
        .next()
        .ok_or_else(|| kaputt("the file holds no statement", "Die Datei enthält keinen Auszug."))?;
    for (i, n) in it.enumerate() {
        let (Some(na), Some(aa)) = (n.salden, a.salden) else {
            return Err(kaputt("a statement has no balances", "Ein Auszug hat keine Salden."));
        };
        let (n_anfang, a_ende) = (na.anfang, aa.ende);
        if n_anfang.betrag != a_ende.betrag {
            return Err(kaputt(
                format!(
                    "statement {} opens with {} on {}, the statement before closed with {} on {}",
                    i + 2,
                    n_anfang.betrag,
                    n_anfang.datum,
                    a_ende.betrag,
                    a_ende.datum
                ),
                format!(
                    "Auszug {} beginnt mit {} zum {}, der vorige endete mit {} zum {}.",
                    i + 2,
                    DE.eur(n_anfang.betrag),
                    DE.tag(n_anfang.datum),
                    DE.eur(a_ende.betrag),
                    DE.tag(a_ende.datum)
                ),
            ));
        }
        a.salden = Some(Salden {
            anfang: aa.anfang,
            ende: na.ende,
        });
        a.anfangsdatum_fehlt |= n.anfangsdatum_fehlt;
        a.zeilen.extend(n.zeilen);
    }
    Ok(a)
}

/// The opening balance plus the lines is the closing balance.
/// The closing balance a person states for a file without balances: the opening balance is the
/// closing balance less the lines, so that the continuity checks of the import complete the check.
pub fn mit_endsaldo(a: &mut Auszug, endsaldo: Betrag) {
    let (Some(von), Some(bis)) = (
        a.zeilen.iter().map(|z| z.buchungstag).min(),
        a.zeilen.iter().map(|z| z.buchungstag).max(),
    ) else {
        return;
    };
    let summe: Betrag = a.zeilen.iter().map(|z| z.betrag).sum();
    a.salden = Some(Salden {
        anfang: Saldo {
            betrag: endsaldo - summe,
            datum: von,
        },
        ende: Saldo {
            betrag: endsaldo,
            datum: bis,
        },
    });
}

/// Without balances there is nothing to check here (the import marks it).
pub fn saldenprobe(a: &Auszug) -> Result<(), Error> {
    let Some(Salden { anfang, ende }) = a.salden else {
        return Ok(());
    };
    let summe: Betrag = a.zeilen.iter().map(|z| z.betrag).sum();
    if anfang.betrag + summe != ende.betrag {
        return Err(validation(
            format!(
                "the lines lead from {} ({}) to {}, the file states the closing balance {} ({})",
                anfang.betrag, anfang.datum, anfang.betrag + summe, ende.betrag, ende.datum
            ),
            format!(
                "Die Umsätze führen von {} ({}) zu {}, die Datei nennt als Schlusssaldo {} ({}).",
                DE.eur(anfang.betrag),
                DE.tag(anfang.datum),
                DE.eur(anfang.betrag + summe),
                DE.eur(ende.betrag),
                DE.tag(ende.datum)
            ),
        )
        .next("Load the statement from the bank again, unchanged; a file whose lines do not add up is not read.")
        .next_de("Lade den Auszug unverändert neu von der Bank; eine Datei, deren Umsätze nicht aufgehen, wird nicht eingelesen."));
    }
    Ok(())
}

/// A camt namespace: the version booked from, else refused.
pub fn camt_version(ns: &str) -> Result<(), Error> {
    if ns == CAMT_053_08 {
        return Ok(());
    }
    if ns.contains("camt.05") {
        return Err(validation(
            format!(
                "the file is {ns}; this version reads camt.053.001.08, the version of the Deutsche Kreditwirtschaft"
            ),
            format!("Die Datei ist {ns}; eingelesen wird camt.053.001.08, die Version der Deutschen Kreditwirtschaft."),
        )
        .next(format!(
            "Export the daily statement as camt.053.001.08; accepted: {FORMATE}."
        ))
        .next_de(format!(
            "Exportiere den Tagesauszug als camt.053.001.08; angenommen werden: {FORMATE}."
        )));
    }
    Err(unbekannt())
}

/// Text in the encoding of a profile.
pub fn dekodieren(b: &[u8], k: Kodierung) -> Option<String> {
    match k {
        Kodierung::Utf8 => std::str::from_utf8(b).ok().map(String::from),
        Kodierung::Latin1 => Some(b.iter().map(|&c| c as char).collect()),
        Kodierung::Windows1252 => b
            .iter()
            .map(|&c| match c {
                0x80..=0x9F => CP1252[usize::from(c - 0x80)],
                _ => Some(c as char),
            })
            .collect(),
    }
}

/// 0x80 to 0x9F of Windows-1252 (the other bytes are those of ISO 8859-1); `None` is undefined.
pub(crate) const CP1252: [Option<char>; 32] = [
    Some('€'),
    None,
    Some('‚'),
    Some('ƒ'),
    Some('„'),
    Some('…'),
    Some('†'),
    Some('‡'),
    Some('ˆ'),
    Some('‰'),
    Some('Š'),
    Some('‹'),
    Some('Œ'),
    None,
    Some('Ž'),
    None,
    None,
    Some('\u{2018}'),
    Some('\u{2019}'),
    Some('“'),
    Some('”'),
    Some('•'),
    Some('–'),
    Some('—'),
    Some('˜'),
    Some('™'),
    Some('š'),
    Some('›'),
    Some('œ'),
    None,
    Some('ž'),
    Some('Ÿ'),
];

/// An MT940 amount (format d of Kapitel 8.1).
/// Digits, the decimal comma (mandatory) and at most two decimals: no point, no thousands
/// separator, no sign.
pub fn mt940_betrag(s: &str) -> Option<Betrag> {
    let (ganz, nach) = s.split_once(',')?;
    let ziffern = |t: &str| t.bytes().all(|c| c.is_ascii_digit());
    if ganz.is_empty() || !ziffern(ganz) || !ziffern(nach) || nach.len() > 2 {
        return None;
    }
    betrag(&format!("{ganz},{}", if nach.is_empty() { "0" } else { nach }), ',')
}

/// A CSV amount by the separators of a profile.
/// A thousands separator stands only before groups of three digits.
pub fn csv_betrag(s: &str, dezimal: char, tausender: Option<char>) -> Option<Betrag> {
    let t: String = s.chars().filter(|c| !c.is_whitespace()).collect();
    if let Some(tz) = tausender.filter(|tz| t.contains(*tz)) {
        let ganz = t.split(dezimal).next().unwrap_or_default();
        let ganz = ganz.trim_start_matches(['-', '+']);
        let mut gruppen = ganz.split(tz);
        let erste = gruppen.next().unwrap_or_default();
        if !(1..=3).contains(&erste.len()) || gruppen.any(|g| g.len() != 3) {
            return None;
        }
    }
    let t: String = t.chars().filter(|c| Some(*c) != tausender).collect();
    betrag(&t, dezimal)
}

pub(crate) fn latin1_oder_utf8(b: &[u8]) -> String {
    match std::str::from_utf8(b) {
        Ok(s) => s.to_string(),
        Err(_) => b.iter().map(|&c| c as char).collect(),
    }
}

fn kaputt(en: impl Into<String>, de: impl Into<String>) -> Error {
    validation(en, de)
        .next("Load the statement from the bank again, unchanged; a changed file is not read.")
        .next_de("Lade den Auszug unverändert neu von der Bank; eine veränderte Datei wird nicht eingelesen.")
}

/// An amount with `.` or `,` as decimal mark, at most two decimals.
fn betrag(s: &str, komma: char) -> Option<Betrag> {
    let t = s.trim().replace(komma, ".");
    let t = t.strip_prefix('+').unwrap_or(&t);
    if t.is_empty() || !t.chars().all(|c| c.is_ascii_digit() || c == '.' || c == '-') {
        return None;
    }
    let mut d: Betrag = t.parse().ok()?;
    if d.scale() > 2 {
        return None;
    }
    d.rescale(2);
    Some(d)
}

// ---------- camt.053.001.08 ----------

#[derive(Default, Debug)]
struct Knoten {
    name: String,
    attrs: Vec<(String, String)>,
    text: String,
    kinder: Vec<Knoten>,
}

impl Knoten {
    fn kind(&self, n: &str) -> Option<&Knoten> {
        self.kinder.iter().find(|k| k.name == n)
    }
    fn alle<'a>(&'a self, n: &'a str) -> impl Iterator<Item = &'a Knoten> + 'a {
        self.kinder.iter().filter(move |k| k.name == n)
    }
    fn pfad(&self, p: &[&str]) -> Option<&Knoten> {
        p.iter().try_fold(self, |k, n| k.kind(n))
    }
    fn text(&self, p: &[&str]) -> Option<&str> {
        self.pfad(p).map(|k| k.text.trim()).filter(|t| !t.is_empty())
    }
    fn attr(&self, n: &str) -> Option<&str> {
        self.attrs.iter().find(|(k, _)| k == n).map(|(_, v)| v.as_str())
    }
}

fn xml_fehler(e: impl std::fmt::Display) -> Error {
    kaputt(
        format!("the XML of the file is not well-formed: {e}"),
        format!("Das XML der Datei ist nicht wohlgeformt: {e}"),
    )
}

fn nur_daten() -> Error {
    validation(
        "the file declares a DOCTYPE or an entity; a bank statement has neither, and the file is not read (nothing in it is resolved or fetched)",
        "Die Datei enthält eine DOCTYPE-Angabe oder eine Entität; ein Kontoauszug hat beides nicht, die Datei wird nicht gelesen (nichts darin wird aufgelöst oder abgerufen).",
    )
    .next("Load the statement from the bank again, unchanged.")
    .next_de("Lade den Auszug unverändert neu von der Bank.")
}

/// The element tree, refusing a DOCTYPE and every entity but the five of XML and character
/// references: nothing is resolved, included or fetched.
fn baum(b: &[u8]) -> Result<Knoten, Error> {
    let text =
        std::str::from_utf8(b).map_err(|_| kaputt("a camt file is UTF-8", "Eine camt-Datei ist UTF-8 kodiert."))?;
    let mut r = quick_xml::Reader::from_str(text);
    let mut stapel = vec![Knoten::default()];
    let neu = |e: &quick_xml::events::BytesStart| -> Result<Knoten, Error> {
        let mut attrs = vec![];
        for a in e.attributes() {
            let a = a.map_err(xml_fehler)?;
            let v = std::str::from_utf8(&a.value).map_err(xml_fehler)?;
            if v.contains('&') {
                return Err(nur_daten());
            }
            attrs.push((
                String::from_utf8_lossy(a.key.local_name().as_ref()).into_owned(),
                v.to_string(),
            ));
        }
        Ok(Knoten {
            name: String::from_utf8_lossy(e.local_name().as_ref()).into_owned(),
            attrs,
            ..Default::default()
        })
    };
    loop {
        match r.read_event().map_err(xml_fehler)? {
            Event::DocType(_) => return Err(nur_daten()),
            Event::Start(e) => stapel.push(neu(&e)?),
            Event::Empty(e) => {
                let k = neu(&e)?;
                stapel.last_mut().expect("root").kinder.push(k);
            }
            Event::End(_) => {
                let k = stapel.pop().expect("open element");
                stapel
                    .last_mut()
                    .ok_or_else(|| xml_fehler("unbalanced"))?
                    .kinder
                    .push(k);
            }
            Event::Text(t) => stapel
                .last_mut()
                .expect("root")
                .text
                .push_str(&t.decode().map_err(xml_fehler)?),
            Event::CData(t) => stapel
                .last_mut()
                .expect("root")
                .text
                .push_str(&t.decode().map_err(xml_fehler)?),
            Event::GeneralRef(g) => {
                let c = if g.is_char_ref() {
                    g.resolve_char_ref().map_err(xml_fehler)?.map(String::from)
                } else {
                    let n = g.decode().map_err(xml_fehler)?;
                    quick_xml::escape::resolve_predefined_entity(&n).map(String::from)
                };
                stapel
                    .last_mut()
                    .expect("root")
                    .text
                    .push_str(&c.ok_or_else(nur_daten)?);
            }
            Event::Eof => break,
            _ => {}
        }
    }
    let wurzel = stapel
        .pop()
        .filter(|_| stapel.is_empty())
        .ok_or_else(|| xml_fehler("unbalanced"))?;
    wurzel
        .kinder
        .into_iter()
        .next()
        .ok_or_else(|| xml_fehler("no root element"))
}

/// An amount in the currency of the account `ccy`; an amount in another one is refused.
fn eur(k: &Knoten, wo: &str, ccy: &str) -> Result<Betrag, Error> {
    let amt = k
        .kind("Amt")
        .ok_or_else(|| kaputt(format!("{wo}: no Amt"), format!("{wo}: kein Amt.")))?;
    if amt.attr("Ccy").is_some_and(|c| c != ccy) {
        return Err(fremdwaehrung(amt.attr("Ccy").unwrap_or_default(), ccy));
    }
    let b = betrag(&amt.text, '.').ok_or_else(|| {
        kaputt(
            format!("{wo}: Amt {:?} is no amount", amt.text),
            format!("{wo}: Amt {:?} ist kein Betrag.", amt.text),
        )
    })?;
    match k.text(&["CdtDbtInd"]) {
        Some("CRDT") => Ok(b),
        Some("DBIT") => Ok(-b),
        other => Err(kaputt(
            format!("{wo}: CdtDbtInd {other:?}"),
            format!("{wo}: CdtDbtInd {other:?}."),
        )),
    }
}

fn fremdwaehrung(c: &str, konto: &str) -> Error {
    validation(
        format!("the file has amounts in {c} for an account in {konto}; a statement is read in the currency of its account"),
        format!("Die Datei enthält Beträge in {c} für ein Konto in {konto}; ein Auszug wird in der Währung seines Kontos gelesen."),
    )
    .next("Check the file: every balance and line in the currency of the account.")
    .next_de("Prüfe die Datei: alle Salden und Umsätze in der Währung des Kontos.")
}

fn datum_xml(k: &Knoten, p: &str, wo: &str) -> Result<Option<NaiveDate>, Error> {
    let Some(d) = k.kind(p) else { return Ok(None) };
    let t = d
        .text(&["Dt"])
        .or_else(|| d.text(&["DtTm"]).map(|t| t.get(..10).unwrap_or(t)));
    t.map(|t| {
        t.parse().map_err(|_| {
            kaputt(
                format!("{wo}: {p} {t:?} is no date"),
                format!("{wo}: {p} {t:?} ist kein Datum."),
            )
        })
    })
    .transpose()
}

fn camt(b: &[u8]) -> Result<Auszug, Error> {
    let doc = baum(b)?;
    let ns = doc.attr("xmlns").unwrap_or_default();
    if doc.name != "Document" {
        return Err(unbekannt());
    }
    camt_version(ns)?;
    let stmts: Vec<&Knoten> = doc
        .kind("BkToCstmrStmt")
        .into_iter()
        .flat_map(|s| s.alle("Stmt"))
        .collect();
    let konten = stmts
        .iter()
        .filter_map(|s| {
            s.text(&["Acct", "Id", "IBAN"])
                .or_else(|| s.text(&["Acct", "Id", "Othr", "Id"]))
        })
        .collect::<Vec<_>>()
        .join(", ");
    let [stmt] = stmts.as_slice() else {
        return Err(kaputt(
            format!(
                "a camt.053 holds exactly one Stmt, this one {} (accounts: {konten})",
                stmts.len()
            ),
            format!(
                "Ein camt.053 enthält genau ein Stmt, dieses {} (Konten: {konten}).",
                stmts.len()
            ),
        ));
    };
    // The currency of the account (kb waehrungsumrechnung.md, "Folgen für die Software"): Acct/Ccy,
    // else the currency of the first balance, else EUR.
    let ccy = stmt
        .text(&["Acct", "Ccy"])
        .or_else(|| stmt.alle("Bal").next()?.kind("Amt")?.attr("Ccy"))
        .unwrap_or("EUR")
        .to_string();
    let saldo = |code: &str| -> Result<Saldo, Error> {
        let bal = stmt
            .alle("Bal")
            .find(|b| b.text(&["Tp", "CdOrPrtry", "Cd"]) == Some(code))
            .ok_or_else(|| {
                kaputt(
                    format!("the statement has no balance {code}"),
                    format!("Der Auszug hat keinen Saldo {code}."),
                )
            })?;
        Ok(Saldo {
            betrag: eur(bal, code, &ccy)?,
            datum: datum_xml(bal, "Dt", code)?
                .ok_or_else(|| kaputt(format!("{code} has no date"), format!("{code} hat kein Datum.")))?,
        })
    };
    // OPBD and CLBD, also with SubTp INTM on the pages of a split statement: each page chains on.
    let (anfang, ende) = (saldo("OPBD")?, saldo("CLBD")?);
    let mut zeilen = vec![];
    for (n, ntry) in stmt.alle("Ntry").enumerate() {
        let wo = format!("Ntry {}", n + 1);
        if ntry.text(&["Sts", "Cd"]) != Some("BOOK") {
            return Err(kaputt(
                format!(
                    "{wo} has the status {:?}; a camt.053 carries only BOOK",
                    ntry.text(&["Sts", "Cd"])
                ),
                format!(
                    "{wo} hat den Status {:?}; ein camt.053 trägt nur BOOK.",
                    ntry.text(&["Sts", "Cd"])
                ),
            ));
        }
        // A reversal (RvslInd) keeps the direction of CdtDbtInd (DK Kapitel 7, per the kb).
        let summe = eur(ntry, &wo, &ccy)?;
        let buchungstag = datum_xml(ntry, "BookgDt", &wo)?
            .ok_or_else(|| kaputt(format!("{wo} has no BookgDt"), format!("{wo} hat kein BookgDt.")))?;
        let valuta = datum_xml(ntry, "ValDt", &wo)?;
        let bankreferenz = ntry.text(&["AcctSvcrRef"]).map(String::from);
        let txs: Vec<&Knoten> = ntry.alle("NtryDtls").flat_map(|d| d.alle("TxDtls")).collect();
        let gutschrift = summe.is_sign_positive();
        let zeile = |tx: Option<&Knoten>, betrag: Betrag| {
            let (p, a) = if gutschrift {
                ("Dbtr", "DbtrAcct")
            } else {
                ("Cdtr", "CdtrAcct")
            };
            let rp = tx.and_then(|t| t.kind("RltdPties"));
            let rmt = tx.and_then(|t| t.kind("RmtInf"));
            let mut zweck: Vec<&str> = rmt
                .into_iter()
                .flat_map(|r| r.alle("Ustrd"))
                .map(|u| u.text.trim())
                .collect();
            if zweck.is_empty() {
                zweck = rmt
                    .into_iter()
                    .flat_map(|r| r.alle("Strd"))
                    .filter_map(|s| s.text(&["CdtrRefInf", "Ref"]))
                    .collect();
            }
            Line {
                buchungstag,
                valuta,
                betrag,
                name: rp
                    .and_then(|r| r.text(&[p, "Pty", "Nm"]).or_else(|| r.text(&[p, "Nm"])))
                    .map(String::from),
                iban: rp.and_then(|r| r.text(&[a, "Id", "IBAN"])).map(String::from),
                verwendungszweck: zweck.join(" "),
                bankreferenz: bankreferenz.clone(),
                storno: ntry.text(&["RvslInd"]) == Some("true"),
                ende_zu_ende_referenz: tx
                    .and_then(|t| t.text(&["Refs", "EndToEndId"]))
                    .filter(|r| *r != "NOTPROVIDED")
                    .map(String::from),
                eintrag_betrag: (txs.len() > 1).then_some(summe),
                return_reason: tx.and_then(|t| t.kind("RtrInf")).and_then(|r| {
                    r.text(&["Rsn", "Cd"])
                        .or_else(|| r.text(&["Rsn", "Prtry"]))
                        .or_else(|| r.text(&["AddtlInf"]))
                        .map(String::from)
                }),
                ..Default::default()
            }
        };
        if txs.len() > 1 {
            // A batch resolved in the statement: one line per transaction; Ntry/Amt = their sum.
            let mut s = Betrag::ZERO;
            for tx in &txs {
                let mut b = betrag(tx.text(&["Amt"]).unwrap_or_default(), '.').ok_or_else(|| {
                    kaputt(
                        format!("{wo}: a TxDtls has no amount"),
                        format!("{wo}: ein TxDtls hat keinen Betrag."),
                    )
                })?;
                if !gutschrift {
                    b = -b;
                }
                s += b;
                zeilen.push(zeile(Some(tx), b));
            }
            if s != summe {
                return Err(kaputt(
                    format!("{wo}: the transactions add up to {s}, the entry says {summe}"),
                    format!(
                        "{wo}: die Transaktionen ergeben {}, der Umsatz nennt {}.",
                        DE.eur(s),
                        DE.eur(summe)
                    ),
                ));
            }
        } else {
            zeilen.push(zeile(txs.first().copied(), summe));
        }
    }
    Ok(Auszug {
        format: "camt.053.001.08",
        iban: stmt.text(&["Acct", "Id", "IBAN"]).map(String::from),
        konto: stmt
            .text(&["Acct", "Id", "IBAN"])
            .or_else(|| stmt.text(&["Acct", "Id", "Othr", "Id"]))
            .map(String::from),
        nummer: stmt.text(&["ElctrncSeqNb"]).and_then(|n| n.parse().ok()),
        anfangsdatum_fehlt: false,
        salden: Some(Salden { anfang, ende }),
        zeilen,
        waehrung: Some(ccy),
        abgerufen: false,
    })
}

// ---------- MT940 ----------

/// YYMMDD; a year above 79 is 19YY, else 20YY (DK Anlage 3 Version 3.8, Kapitel 8.1).
fn jjmmtt(s: &str) -> Option<NaiveDate> {
    let n: u32 = s.get(..6)?.parse().ok()?;
    let jj = (n / 10000) as i32;
    NaiveDate::from_ymd_opt(if jj > 79 { 1900 + jj } else { 2000 + jj }, n / 100 % 100, n % 100)
}

/// A balance field; the date of an opening balance may be missing (`000000` in a first statement):
/// then `None` with the amount.
fn mt_saldo(v: &str, tag: &str) -> Result<(Betrag, Option<NaiveDate>, String), Error> {
    let f = || {
        kaputt(
            format!("field {tag} {v:?} is not C/D, YYMMDD, currency, amount"),
            format!("Feld {tag} {v:?} ist nicht C/D, JJMMTT, Währung, Betrag."),
        )
    };
    let soll = match v.get(..1) {
        Some("C") => false,
        Some("D") => true,
        _ => return Err(f()),
    };
    let datum = jjmmtt(v.get(1..7).ok_or_else(f)?);
    if datum.is_none() && !(tag.starts_with("60") && v.get(1..7).is_some_and(|d| d.bytes().all(|c| c.is_ascii_digit())))
    {
        return Err(f());
    }
    let ccy = v.get(7..10).ok_or_else(f)?;
    let b = mt940_betrag(v.get(10..).ok_or_else(f)?).ok_or_else(f)?;
    Ok((if soll { -b } else { b }, datum, ccy.to_string()))
}

/// Field `:61:`: value date YYMMDD, booking date MMDD (optional), C or D, the optional third
/// letter of the currency, the amount, `N` and the three-character booking key, the customer
/// reference and after `//` the bank reference. The booking date MMDD comes back apart: its year
/// follows from the balances of the message.
fn mt_umsatz(v: &str) -> Result<(Line, Option<(u32, u32)>), Error> {
    let erste = v.lines().next().unwrap_or_default();
    let f = || {
        kaputt(
            format!("field :61: {erste:?} cannot be read"),
            format!("Feld :61: {erste:?} ist nicht lesbar."),
        )
    };
    let valuta = jjmmtt(erste).ok_or_else(f)?;
    let mut rest = &erste[6..];
    let mut mmtt = None;
    if rest.len() > 4 && rest[..4].bytes().all(|c| c.is_ascii_digit()) {
        mmtt = Some((
            rest[..2].parse().map_err(|_| f())?,
            rest[2..4].parse().map_err(|_| f())?,
        ));
        rest = &rest[4..];
    }
    if rest.starts_with("RC") || rest.starts_with("RD") {
        // ponytail: the kb names RC "Storno Haben" and RD "Storno Soll" without settling the sign
        // of the amount; refused until a source does (open point of ADR 0027).
        return Err(validation(
            "the statement holds a reversal marked RC or RD, which Decuma does not read from MT940",
            "Der Auszug enthält ein Storno mit der Kennung RC oder RD; solche Stornos liest Decuma aus MT940 nicht.",
        )
        .next("Import this statement as camt.053.001.08.")
        .next_de("Importiere diesen Auszug als camt.053.001.08."));
    }
    let soll = match rest.get(..1) {
        Some("C") => false,
        Some("D") => true,
        _ => return Err(f()),
    };
    rest = &rest[1..];
    if rest.starts_with(|c: char| c.is_ascii_alphabetic()) {
        rest = &rest[1..];
    }
    let ende = rest.find(|c: char| !(c.is_ascii_digit() || c == ',')).ok_or_else(f)?;
    let b = mt940_betrag(&rest[..ende]).ok_or_else(f)?;
    let rest = &rest[ende..];
    let bankreferenz = rest
        .split_once("//")
        .map(|(_, r)| r.trim().to_string())
        .filter(|r| !r.is_empty());
    Ok((
        Line {
            buchungstag: valuta,
            valuta: Some(valuta),
            betrag: if soll { -b } else { b },
            bankreferenz,
            ..Default::default()
        },
        mmtt,
    ))
}

/// Dates a line of an MT940 statement from `von` (the opening balance's day) to `bis` (the
/// closing balance's): a booking date MMDD by the one year that puts it in the span (false: none
/// or two, not guessed); without MMDD the closing day for a statement of one booking day, else the
/// line waits (`buchungstag_offen`). Never the value date.
pub fn datieren(z: &mut Line, von: NaiveDate, bis: NaiveDate) -> bool {
    z.buchungstag_offen = false;
    match z.buchungstag_ohne_jahr {
        Some((m, d)) => match buchungstag(m, d, von, bis) {
            Some(t) => {
                z.buchungstag = t;
                true
            }
            None => {
                z.buchungstag_offen = true;
                false
            }
        },
        None => {
            if von <= bis && (bis - von).num_days() <= 1 {
                z.buchungstag = bis;
                z.buchungstag_abgeleitet = true;
            } else {
                z.buchungstag_offen = true;
            }
            true
        }
    }
}

/// The year of a booking date MMDD: the one that puts it between the dates of the opening and the
/// closing balance (Kapitel 8 has no rule; inference of the kb). No year or two: not guessed.
fn buchungstag(m: u32, t: u32, von: NaiveDate, bis: NaiveDate) -> Option<NaiveDate> {
    let k: Vec<NaiveDate> = (von.year()..=bis.year())
        .filter_map(|y| NaiveDate::from_ymd_opt(y, m, t))
        .filter(|d| (von..=bis).contains(d))
        .collect();
    match k.as_slice() {
        [d] => Some(*d),
        _ => None,
    }
}

const SEPA: [&str; 10] = [
    "EREF+", "KREF+", "MREF+", "CRED+", "DEBT+", "COAM+", "OAMT+", "SVWZ+", "ABWA+", "ABWE+",
];

/// Field `:86:`: structured (three digits, then subfields `?nn`) or free text.
fn mt_info(z: &mut Line, zeilen: &[&str]) {
    let roh = zeilen.concat();
    let strukturiert = roh.len() > 3 && roh[..3].bytes().all(|c| c.is_ascii_digit()) && roh[3..].starts_with('?');
    if !strukturiert {
        z.verwendungszweck = zeilen.iter().map(|l| l.trim()).collect::<Vec<_>>().join(" ");
        return;
    }
    let mut felder: Vec<(&str, &str)> = vec![];
    for teil in roh[3..].split('?').skip(1) {
        if teil.len() >= 2 && teil.is_char_boundary(2) {
            felder.push((&teil[..2], &teil[2..]));
        }
    }
    let wert = |keys: &[&str]| -> Vec<&str> {
        felder
            .iter()
            .filter(|(k, _)| keys.contains(k))
            .map(|(_, v)| *v)
            .collect()
    };
    let zweck_teile = wert(&[
        "20", "21", "22", "23", "24", "25", "26", "27", "28", "29", "60", "61", "62", "63",
    ]);
    // A SEPA identifier continues in the next subfield without repeating it (DK, per the kb):
    // the subfields join without a separator then.
    let sepa = zweck_teile.iter().any(|t| SEPA.iter().any(|s| t.starts_with(s)));
    let zweck = zweck_teile.join(if sepa { "" } else { " " });
    z.verwendungszweck = match zweck.split_once("SVWZ+") {
        Some((_, nach)) => {
            let bis = ["ABWA+", "ABWE+"]
                .iter()
                .filter_map(|s| nach.find(s))
                .min()
                .unwrap_or(nach.len());
            nach[..bis].trim().to_string()
        }
        None => zweck.trim().to_string(),
    };
    let eins = |k: &str| {
        wert(&[k])
            .first()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
    };
    z.mt86 = Some(Mt86 {
        geschaeftsvorfallcode: roh[..3].to_string(),
        buchungstext: eins("00"),
        primanota: eins("10"),
        ende_zu_ende_referenz: zweck.split_once("EREF+").map(|(_, nach)| {
            let bis = SEPA.iter().filter_map(|s| nach.find(s)).min().unwrap_or(nach.len());
            nach[..bis].trim().to_string()
        }),
        bic: eins("30"),
    });
    z.ende_zu_ende_referenz = z
        .mt86
        .as_ref()
        .and_then(|m| m.ende_zu_ende_referenz.clone())
        .filter(|r| !r.is_empty() && r != "NOTPROVIDED");
    let name = wert(&["32", "33"]).concat();
    z.name = Some(name.trim().to_string()).filter(|n| !n.is_empty());
    z.iban = wert(&["31"])
        .first()
        .map(|i| i.trim().to_string())
        .filter(|i| !i.is_empty());
}

/// One statement per message: each ends with `-` and names its own account, number and balances
/// (Kapitel 8.1); lines never move to the message beside.
fn mt940(zeilen: &[&str]) -> Result<Vec<Auszug>, Error> {
    // Fields start with `:tag:`; other lines continue the field before. `-` ends a message.
    let mut felder: Vec<(String, Vec<&str>)> = vec![];
    for l in zeilen {
        if l.is_empty() || l.starts_with('{') || *l == "-" || l.starts_with("-}") {
            continue;
        }
        if let Some(tag) = l.strip_prefix(':').and_then(|r| r.split_once(':')).map(|(t, _)| t)
            && !tag.is_empty()
            && tag.len() <= 3
        {
            felder.push((tag.to_string(), vec![&l[tag.len() + 2..]]));
        } else if let Some(f) = felder.last_mut() {
            f.1.push(l);
        }
    }
    #[derive(Default)]
    struct Teil {
        iban: Option<String>,
        konto: Option<String>,
        nummer: Option<u32>,
        anfang: Option<(Betrag, Option<NaiveDate>, String)>,
        ende: Option<(Betrag, Option<NaiveDate>, String)>,
        zeilen: Vec<(Line, Option<(u32, u32)>)>,
    }
    let mut teile: Vec<Teil> = vec![];
    for (tag, v) in &felder {
        if tag == "20" || teile.is_empty() {
            teile.push(Teil::default());
        }
        let t = teile.last_mut().expect("pushed");
        match tag.as_str() {
            "25" => {
                let k = v[0].trim();
                t.konto = Some(k.to_string());
                if k.starts_with(|c: char| c.is_ascii_alphabetic()) {
                    t.iban = Some(k.to_string());
                }
            }
            "28C" => t.nummer = v[0].split('/').next().and_then(|n| n.trim().parse().ok()),
            "60F" | "60M" => t.anfang = Some(mt_saldo(v[0].trim(), tag)?),
            "62F" | "62M" => t.ende = Some(mt_saldo(v[0].trim(), tag)?),
            "61" => t.zeilen.push(mt_umsatz(&v.join("\n"))?),
            "86" => {
                if let Some((z, _)) = t.zeilen.last_mut() {
                    mt_info(z, v);
                }
            }
            _ => {}
        }
    }
    let mut out = vec![];
    for (i, t) in teile.into_iter().enumerate() {
        let (Some(anfang), Some((ende_b, Some(ende_d), ccy))) = (t.anfang, t.ende) else {
            return Err(kaputt(
                format!("message {} has no :60F: or no :62F:", i + 1),
                format!("Nachricht {} hat kein :60F: oder kein :62F:.", i + 1),
            ));
        };
        if anfang.2 != ccy {
            return Err(fremdwaehrung(&anfang.2, &ccy));
        }
        let ende = Saldo {
            betrag: ende_b,
            datum: ende_d,
        };
        // Without the date of the opening balance every line waits for it (one Rückfrage); the
        // balance check runs on the amounts. The opening balance carries the closing date then.
        let anfangsdatum_fehlt = anfang.1.is_none();
        let anfang = Saldo {
            betrag: anfang.0,
            datum: anfang.1.unwrap_or(ende.datum),
        };
        let mut zeilen = vec![];
        for (mut z, mmtt) in t.zeilen {
            z.buchungstag_ohne_jahr = mmtt;
            if anfangsdatum_fehlt {
                z.buchungstag_offen = true;
            } else if !datieren(&mut z, anfang.datum, ende.datum) {
                let (m, d) = mmtt.unwrap_or_default();
                return Err(kaputt(
                    format!(
                        "message {}: the booking date {d:02}.{m:02} lies in no single year between the balances of {} and {}",
                        i + 1,
                        anfang.datum,
                        ende.datum
                    ),
                    format!(
                        "Nachricht {}: Das Buchungsdatum {d:02}.{m:02}. liegt in keinem eindeutigen Jahr zwischen den Salden vom {} und {}.",
                        i + 1,
                        DE.tag(anfang.datum),
                        DE.tag(ende.datum)
                    ),
                ));
            }
            zeilen.push(z);
        }
        out.push(Auszug {
            format: "mt940",
            iban: t.iban,
            konto: t.konto,
            nummer: t.nummer,
            salden: Some(Salden { anfang, ende }),
            anfangsdatum_fehlt,
            zeilen,
            waehrung: Some(ccy),
            abgerufen: false,
        });
    }
    if out.is_empty() {
        return Err(kaputt(
            "the MT940 file holds no statement",
            "Die MT940-Datei enthält keinen Auszug.",
        ));
    }
    Ok(out)
}

// ---------- CSV ----------

/// Records of a delimited text (RFC 4180 quoting: `"` around a field, `""` inside one).
pub(crate) fn datensaetze(text: &str, trenn: char) -> Vec<Vec<String>> {
    let (mut saetze, mut satz, mut feld) = (vec![], vec![], String::new());
    let (mut zitat, mut chars) = (false, text.chars().peekable());
    while let Some(c) = chars.next() {
        match (zitat, c) {
            (true, '"') if chars.peek() == Some(&'"') => {
                feld.push('"');
                chars.next();
            }
            (true, '"') => zitat = false,
            (true, c) => feld.push(c),
            (false, '"') if feld.is_empty() => zitat = true,
            (false, c) if c == trenn => satz.push(std::mem::take(&mut feld)),
            (false, '\r') => {}
            (false, '\n') => {
                satz.push(std::mem::take(&mut feld));
                saetze.push(std::mem::take(&mut satz));
            }
            (false, c) => feld.push(c),
        }
    }
    if !feld.is_empty() || !satz.is_empty() {
        satz.push(feld);
        saetze.push(satz);
    }
    saetze.retain(|s| !(s.len() == 1 && s[0].trim().is_empty()));
    saetze
}

/// The cells of the last skipped line (the header row by the profile's count).
fn ueberschriften_der_datei(saetze: &[Vec<String>], p: &Profil) -> Option<Vec<String>> {
    let z = saetze.get(p.kopfzeilen.checked_sub(1)?)?;
    Some(z.iter().map(|c| c.trim().to_string()).collect())
}

/// The headings a CSV file has for a profile that names none, to be confirmed by the person.
pub fn ueberschriften_lesen(bytes: &[u8], p: &Profil) -> Option<Vec<String>> {
    let text = dekodieren(ohne_bom(bytes), p.kodierung)?;
    ueberschriften_der_datei(&datensaetze(&text, p.trennzeichen), p).filter(|k| !k.is_empty())
}

fn csv(bytes: &[u8], p: &Profil) -> Result<Auszug, Error> {
    let passt_nicht = |en: String, de: String| {
        validation(
            format!("the mapping profile does not fit this file: {en}"),
            format!("Das Zuordnungsprofil passt nicht zu dieser Datei: {de}"),
        )
        .next("Adjust the mapping profile or create one for this file (template: the example profile) and give it with the import.")
        .next_de("Passe das Zuordnungsprofil an oder lege eines für diese Datei an (Vorlage: Beispielprofil) und gib es beim Import an.")
    };
    let b = ohne_bom(bytes);
    let text = dekodieren(b, p.kodierung).ok_or_else(|| {
        passt_nicht(
            format!("the file is not {}", p.kodierung.name()),
            format!("Die Datei ist nicht {} kodiert.", p.kodierung.name()),
        )
    })?;
    let saetze = datensaetze(&text, p.trennzeichen);
    if p.ueberschriften.is_none() && !p.ohne_ueberschriften {
        let k = ueberschriften_der_datei(&saetze, p).unwrap_or_default();
        return Err(validation(
            format!("the mapping profile names no headings; this file has {k:?} in line {}", p.kopfzeilen),
            format!("Das Zuordnungsprofil nennt keine Überschriften; diese Datei hat in Zeile {} {k:?}.", p.kopfzeilen),
        )
        .next("Check the headings and confirm them: import again with ueberschriften_uebernehmen true, which saves them in the profile; or set them in the profile (bank_profile.update).")
        .next_de("Prüfe die Überschriften und bestätige sie: importiere erneut und übernimm die Überschriften dieser Datei ins Profil; oder trage sie im Profil ein."));
    }
    if let Some(u) = &p.ueberschriften {
        let ist: Vec<&str> = p
            .kopfzeilen
            .checked_sub(1)
            .and_then(|i| saetze.get(i))
            .into_iter()
            .flatten()
            .map(|c| c.trim())
            .collect();
        if ist != u.iter().map(String::as_str).collect::<Vec<_>>() {
            return Err(passt_nicht(
                format!(
                    "line {} has the headings {ist:?}, the profile names {u:?}",
                    p.kopfzeilen
                ),
                format!(
                    "Zeile {} hat die Überschriften {ist:?}, das Profil nennt {u:?}.",
                    p.kopfzeilen
                ),
            ));
        }
    }
    let bis = saetze.len().saturating_sub(p.fusszeilen);
    let rows = saetze.get(p.kopfzeilen..bis).unwrap_or_default();
    if rows.is_empty() {
        return Err(passt_nicht(
            "no line is left after the skipped lines".into(),
            "Nach den übersprungenen Zeilen bleibt keine Zeile.".into(),
        ));
    }
    let datum = |s: &str| p.datumsformat.lesen(s);
    let zahl = |s: &str| csv_betrag(s, p.dezimaltrenner, p.tausendertrenner);
    let mut zeilen = vec![];
    let mut salden = vec![];
    for (i, r) in rows.iter().enumerate() {
        let nr = p.kopfzeilen + i + 1;
        let zelle = |s: usize, was: &str, de: &str| -> Result<&str, Error> {
            r.get(s - 1).map(String::as_str).ok_or_else(|| {
                passt_nicht(
                    format!("line {nr} has {} columns, the {was} is in column {s}", r.len()),
                    format!("Zeile {nr} hat {} Spalten, {de} steht in Spalte {s}.", r.len()),
                )
            })
        };
        let falsch = |s: usize, v: &str, en: &str, de: &str| {
            passt_nicht(
                format!("line {nr}, column {s}: {v:?} is no {en}"),
                format!("Zeile {nr}, Spalte {s}: {v:?} ist {de}."),
            )
        };
        let sp = &p.spalten;
        let v = zelle(sp.buchungstag, "booking day", "der Buchungstag")?;
        let buchungstag = datum(v).ok_or_else(|| falsch(sp.buchungstag, v, "date", "kein Datum"))?;
        let valuta = match sp.valuta {
            Some(s) => {
                let v = zelle(s, "value date", "die Valuta")?;
                Some(datum(v).ok_or_else(|| falsch(s, v, "date", "kein Datum"))?)
            }
            None => None,
        };
        let v = zelle(sp.betrag, "amount", "der Betrag")?;
        let mut b = zahl(v).ok_or_else(|| falsch(sp.betrag, v, "amount", "kein Betrag"))?;
        if let Vorzeichen::Kennzeichen { spalte, soll, haben } = &p.vorzeichen {
            let k = zelle(*spalte, "debit or credit mark", "das Soll-Haben-Kennzeichen")?;
            b = p.vorzeichen.gerichtet(b, Some(k)).ok_or_else(|| {
                if b.is_sign_negative() {
                    falsch(sp.betrag, v, "amount without sign", "kein Betrag ohne Vorzeichen")
                } else {
                    falsch(
                        *spalte,
                        k.trim(),
                        &format!("{soll:?} or {haben:?}"),
                        &format!("weder {soll:?} noch {haben:?}"),
                    )
                }
            })?;
        }
        if let Some(sl) = sp.saldo {
            let v = zelle(sl, "balance", "der Saldo")?;
            salden.push(zahl(v).ok_or_else(|| falsch(sl, v, "amount", "kein Betrag"))?);
        }
        let text = |s: Option<usize>, was, de| -> Result<Option<String>, Error> {
            Ok(match s {
                Some(s) => Some(zelle(s, was, de)?.trim().to_string()).filter(|t| !t.is_empty()),
                None => None,
            })
        };
        // Evidence only: an empty cell names no original amount, a cell that is none is refused.
        let original = match (
            text(sp.original_amount, "original amount", "der Ursprungsbetrag")?,
            text(sp.original_currency, "original currency", "die Ursprungswährung")?,
        ) {
            (Some(a), Some(currency)) if currency != "EUR" => {
                let sl = sp.original_amount.unwrap_or_default();
                let amount = zahl(&a).ok_or_else(|| falsch(sl, &a, "amount", "kein Betrag"))?.abs();
                // A rate has more decimals than an amount; one that cannot be read is left out.
                let exchange_rate = text(sp.original_rate, "rate", "der Kurs")?.and_then(|r| {
                    r.chars()
                        .filter(|c| Some(*c) != p.tausendertrenner)
                        .map(|c| if c == p.dezimaltrenner { '.' } else { c })
                        .collect::<String>()
                        .parse()
                        .ok()
                });
                Some(Original {
                    amount,
                    currency,
                    exchange_rate,
                })
            }
            _ => None,
        };
        zeilen.push(Line {
            original,
            buchungstag,
            valuta,
            betrag: b,
            name: text(sp.name, "name", "der Name")?,
            iban: text(sp.iban, "IBAN", "die IBAN")?,
            verwendungszweck: text(sp.verwendungszweck, "reference text", "der Verwendungszweck")?.unwrap_or_default(),
            bankreferenz: text(sp.bankreferenz, "bank reference", "die Bankreferenz")?,
            ..Default::default()
        });
    }
    if p.spalten.saldo.is_none() {
        return Ok(Auszug {
            format: "csv",
            iban: None,
            konto: None,
            nummer: None,
            anfangsdatum_fehlt: false,
            salden: None,
            zeilen,
            waehrung: p.currency.clone(),
            abgerufen: false,
        });
    }
    // The running balance tells the order: oldest first, or newest first (then turned).
    let vorwaerts = |z: &[Line], s: &[Betrag]| (1..z.len()).find(|&i| s[i - 1] + z[i].betrag != s[i]);
    if let Some(i) = vorwaerts(&zeilen, &salden) {
        zeilen.reverse();
        salden.reverse();
        if vorwaerts(&zeilen, &salden).is_some() {
            let (z, s) = (&zeilen[zeilen.len() - 1 - i], salden[salden.len() - 1 - i]);
            return Err(kaputt(
                format!(
                    "the balance {s} after the line of {} over {} follows from no line before or after it",
                    z.buchungstag, z.betrag
                ),
                format!(
                    "Der Saldo {} nach dem Umsatz vom {} über {} folgt aus keiner Zeile davor oder danach.",
                    DE.eur(s),
                    DE.tag(z.buchungstag),
                    DE.eur(z.betrag)
                ),
            ));
        }
    }
    let (erste, letzte) = (&zeilen[0], &zeilen[zeilen.len() - 1]);
    Ok(Auszug {
        format: "csv",
        waehrung: p.currency.clone(),
        abgerufen: false,
        iban: None,
        konto: None,
        nummer: None,
        anfangsdatum_fehlt: false,
        salden: Some(Salden {
            anfang: Saldo {
                betrag: salden[0] - erste.betrag,
                datum: erste.buchungstag,
            },
            ende: Saldo {
                betrag: salden[salden.len() - 1],
                datum: letzte.buchungstag,
            },
        }),
        zeilen,
    })
}

// ---------- CSV recognition ----------

/// A field of a mapping profile, by its name in `columns`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Feld {
    PostingDate,
    ValueDate,
    Amount,
    Saldo,
    Name,
    Iban,
    RemittanceInfo,
}

impl Feld {
    fn spalte(self, s: &mut Spalten) -> SpalteRef<'_> {
        match self {
            Feld::PostingDate => SpalteRef::Muss(&mut s.buchungstag),
            Feld::Amount => SpalteRef::Muss(&mut s.betrag),
            Feld::ValueDate => SpalteRef::Kann(&mut s.valuta),
            Feld::Saldo => SpalteRef::Kann(&mut s.saldo),
            Feld::Name => SpalteRef::Kann(&mut s.name),
            Feld::Iban => SpalteRef::Kann(&mut s.iban),
            Feld::RemittanceInfo => SpalteRef::Kann(&mut s.verwendungszweck),
        }
    }
}

enum SpalteRef<'a> {
    Muss(&'a mut usize),
    Kann(&'a mut Option<usize>),
}

impl SpalteRef<'_> {
    fn get(&self) -> Option<usize> {
        match self {
            SpalteRef::Muss(x) => Some(**x),
            SpalteRef::Kann(x) => **x,
        }
    }
    fn set(&mut self, v: Option<usize>) {
        match self {
            SpalteRef::Muss(x) => **x = v.unwrap_or(**x),
            SpalteRef::Kann(x) => **x = v,
        }
    }
}

/// What a recognition could not settle; the profile holds the first option until it is answered.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Frage {
    /// Which of these columns (from 1) holds the field.
    Column { field: Feld, columns: Vec<usize> },
    /// Which date format the date columns are in.
    DateFormat { formats: Vec<Datumsformat> },
}

/// The person's answers to the questions of a recognition, or changes to its mapping: the column
/// (from 1) of a field, and the date format.
#[derive(Clone, Debug, Default, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Antworten {
    #[serde(default)]
    pub columns: std::collections::BTreeMap<Feld, usize>,
    #[serde(default)]
    pub date_format: Option<Datumsformat>,
}

impl Antworten {
    pub fn is_empty(&self) -> bool {
        self.columns.is_empty() && self.date_format.is_none()
    }
}

/// A mapping profile proposed for a CSV file, with what is still open.
#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct Erkennung {
    #[serde(rename = "profile")]
    pub profil: Profil,
    /// Empty: the profile is certain.
    #[serde(rename = "questions")]
    pub fragen: Vec<Frage>,
    /// The headings of the file, one per column; empty for a file without a header row.
    #[serde(rename = "headings")]
    pub spalten: Vec<String>,
    /// The cells of the first line read.
    #[serde(rename = "sample")]
    pub beispiel: Vec<String>,
}

fn nicht_erkannt(en: &str, de: &str) -> Error {
    validation(
        format!("the columns of this file are not recognised: {en}"),
        format!("Die Spalten dieser Datei sind nicht erkannt: {de}"),
    )
    .next("Create a mapping profile for this file (bank_profile.create) and give it with the import.")
    .next_de("Lege für diese Datei ein Zuordnungsprofil an und gib es beim Import an.")
}

/// Heading as compared with the generic names: lower case, umlauts spelled out, letters and digits only.
fn norm(s: &str) -> String {
    s.to_lowercase()
        .replace('ä', "ae")
        .replace('ö', "oe")
        .replace('ü', "ue")
        .replace('ß', "ss")
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .collect()
}

fn heisst(h: &str, namen: &[&str]) -> bool {
    namen.iter().any(|n| h.contains(n))
}

fn formate_von(v: &str) -> impl Iterator<Item = Datumsformat> + '_ {
    datumsformat_namen()
        .into_iter()
        .map(|n| Datumsformat(n.into()))
        .filter(move |f| f.lesen(v).is_some())
}

/// Two letters, two check digits, letters and digits, 15 to 34 in all (spaces ignored).
fn iban_form(v: &str) -> bool {
    let i: Vec<u8> = v.bytes().filter(|c| *c != b' ').collect();
    (15..=34).contains(&i.len())
        && i[..2].iter().all(u8::is_ascii_uppercase)
        && i[2..4].iter().all(u8::is_ascii_digit)
        && i.iter().all(u8::is_ascii_alphanumeric)
}

/// A cell that reads as an amount in German or English notation (and is no date).
fn betragsartig(v: &str) -> bool {
    v.chars().any(|c| c.is_ascii_digit())
        && formate_von(v).next().is_none()
        && (csv_betrag(v, ',', Some('.')).is_some() || csv_betrag(v, '.', Some(',')).is_some())
}

/// Proposes a mapping profile for a CSV file from its headings and the shape of its values
/// (kb `banking/kontoauszugsformate-camt-und-mt940.md`, CSV-Profile, Erkennung): only what is
/// certain is settled; the rest is a question, its first option in the profile. `antworten` set
/// columns and the date format; a field moved to a column held by another field trades places.
/// Month-first date formats are never proposed, only offered in a question.
pub fn erkennen(bytes: &[u8], antworten: &Antworten) -> Result<Erkennung, Error> {
    let b = ohne_bom(bytes);
    let (kodierung, text) = match std::str::from_utf8(b) {
        Ok(t) => (Kodierung::Utf8, t.to_string()),
        Err(_) => match dekodieren(b, Kodierung::Windows1252) {
            Some(t) => (Kodierung::Windows1252, t),
            None => (Kodierung::Latin1, dekodieren(b, Kodierung::Latin1).unwrap_or_default()),
        },
    };
    let daten = |z: &[String]| {
        z.iter().any(|c| formate_von(c.trim()).next().is_some()) && z.iter().any(|c| betragsartig(c.trim()))
    };
    // The delimiter whose lines with a date and an amount all have the same number (>= 2) of
    // columns and form one block.
    let (trenn, saetze, von, bis) = [';', '\t', ',']
        .into_iter()
        .find_map(|t| {
            let saetze = datensaetze(&text, t);
            let von = saetze.iter().position(|z| z.len() >= 2 && daten(z))?;
            let n = saetze[von].len();
            let bis = saetze.iter().rposition(|z| z.len() == n && daten(z))?;
            saetze[von..=bis]
                .iter()
                .all(|z| z.len() == n && daten(z))
                .then_some((t, saetze, von, bis))
        })
        .ok_or_else(|| {
            nicht_erkannt(
                "no block of lines with a date and an amount",
                "kein Block von Zeilen mit Datum und Betrag",
            )
        })?;
    let zeilen = &saetze[von..=bis];
    let n = zeilen[0].len();
    let kopf = von
        .checked_sub(1)
        .map(|i| &saetze[i])
        .filter(|z| {
            z.len() == n
                && !z
                    .iter()
                    .any(|c| formate_von(c.trim()).next().is_some() || betragsartig(c.trim()))
        })
        .map(|z| z.iter().map(|c| c.trim().to_string()).collect::<Vec<_>>());
    let h: Vec<String> = (0..n)
        .map(|j| kopf.as_ref().map(|k| norm(&k[j])).unwrap_or_default())
        .collect();
    let werte = |j: usize| zeilen.iter().map(move |z| z[j].trim());
    let gefuellt = |j: usize| werte(j).all(|v| !v.is_empty());

    // Value shapes per column.
    let datum: Vec<usize> = (0..n)
        .filter(|&j| gefuellt(j) && werte(j).all(|v| formate_von(v).next().is_some()))
        .collect();
    let zahl = |j: usize, d: char, t: char| {
        gefuellt(j) && werte(j).all(|v| v.chars().any(|c| c.is_ascii_digit()) && csv_betrag(v, d, Some(t)).is_some())
    };
    let kandidaten = |d: char, t: char| {
        (0..n)
            .filter(|j| !datum.contains(j) && zahl(*j, d, t))
            .collect::<Vec<_>>()
    };
    let (de, en) = (kandidaten(',', '.'), kandidaten('.', ','));
    let ((dezimal, tausender), betraege) = if en.iter().all(|j| de.contains(j)) {
        ((',', '.'), de)
    } else {
        (('.', ','), en)
    };
    let sh: Vec<usize> = (0..n)
        .filter(|&j| gefuellt(j) && werte(j).all(|v| v == "S" || v == "H"))
        .collect();
    let iban_spalte: Vec<usize> = (0..n)
        .filter(|&j| werte(j).any(|v| !v.is_empty()) && werte(j).all(|v| v.is_empty() || iban_form(v)))
        .collect();
    let texte: Vec<usize> = (0..n)
        .filter(|j| !datum.contains(j) && !betraege.contains(j) && !sh.contains(j) && !iban_spalte.contains(j))
        .collect();

    let mut fragen = vec![];
    // Picks the column of a field among candidates: those named so by their heading first, then
    // all; one is certain, several are a question (proposed: the first).
    let mut waehle = |feld: Feld, alle: &[usize], namen: &[&str], ohne: &[usize]| -> Option<usize> {
        let benannt: Vec<usize> = alle.iter().copied().filter(|&j| heisst(&h[j], namen)).collect();
        let rest: Vec<usize> = alle.iter().copied().filter(|j| !ohne.contains(j)).collect();
        let k = if benannt.is_empty() { rest } else { benannt };
        if k.len() > 1 {
            fragen.push(Frage::Column {
                field: feld,
                columns: k.iter().map(|j| j + 1).collect(),
            });
        }
        k.first().copied()
    };
    const VALUTA: &[&str] = &["valuta", "wertstellung", "valuedate"];
    const SALDO: &[&str] = &["saldo", "kontostand", "balance"];
    let valuta_benannt: Vec<usize> = datum.iter().copied().filter(|&j| heisst(&h[j], VALUTA)).collect();
    let buchungstag = waehle(Feld::PostingDate, &datum, &["buchung", "booking"], &valuta_benannt)
        .ok_or_else(|| nicht_erkannt("no date column", "keine Datumsspalte"))?;
    let valuta = valuta_benannt.iter().copied().find(|&j| j != buchungstag).or_else(|| {
        (datum.len() == 2)
            .then(|| datum.iter().copied().find(|&j| j != buchungstag))
            .flatten()
    });
    let saldo_benannt: Vec<usize> = betraege.iter().copied().filter(|&j| heisst(&h[j], SALDO)).collect();
    let betrag = waehle(Feld::Amount, &betraege, &["betrag", "umsatz", "amount"], &saldo_benannt)
        .ok_or_else(|| nicht_erkannt("no amount column", "keine Betragsspalte"))?;
    let saldo = saldo_benannt.iter().copied().find(|&j| j != betrag).or_else(|| {
        (kopf.is_none() && betraege.len() == 2)
            .then(|| betraege.iter().copied().find(|&j| j != betrag))
            .flatten()
    });
    // With headings only a column named so; without, every text column.
    let benannt = |namen: &[&str]| {
        texte
            .iter()
            .copied()
            .filter(|&j| heisst(&h[j], namen))
            .collect::<Vec<_>>()
    };
    let zweck_kandidaten = match kopf {
        None => texte.clone(),
        Some(_) => Some(benannt(&["zweck", "purpose"]))
            .filter(|k| !k.is_empty())
            .unwrap_or_else(|| benannt(&["buchungstext", "beschreibung", "description"])),
    };
    let zweck = waehle(Feld::RemittanceInfo, &zweck_kandidaten, &[], &[]);
    let name = if kopf.is_some() {
        benannt(&[
            "empfaenger",
            "auftraggeber",
            "zahlungspflichtig",
            "beguenstigt",
            "gegenpartei",
            "name",
            "payee",
            "counterparty",
        ])
        .into_iter()
        .find(|&j| Some(j) != zweck)
    } else {
        (texte.len() == 2)
            .then(|| texte.iter().copied().find(|&j| Some(j) != zweck))
            .flatten()
    };

    // The date format: one that reads every date of the mapped columns; day and month in an
    // order the values do not prove is a question.
    let mut formate: Vec<Datumsformat> = datumsformat_namen()
        .into_iter()
        .map(|f| Datumsformat(f.into()))
        .filter(|f| {
            [Some(buchungstag), valuta]
                .into_iter()
                .flatten()
                .all(|j| werte(j).all(|v| f.lesen(v).is_some()))
        })
        .collect();
    if formate.is_empty() {
        formate = formate_von(werte(buchungstag).next().unwrap_or_default())
            .filter(|f| werte(buchungstag).all(|v| f.lesen(v).is_some()))
            .collect();
    }
    let valuta = valuta.filter(|&j| formate.iter().any(|f| werte(j).all(|v| f.lesen(v).is_some())));
    let offen = |f: &Datumsformat| f.0.starts_with("TT/") || f.0.starts_with("MM/");
    let tag_zuerst = werte(buchungstag).any(|v| {
        v.split('/')
            .next()
            .and_then(|t| t.parse::<u32>().ok())
            .is_some_and(|t| t > 12)
    });
    let datumsformat = match formate.iter().find(|f| !offen(f)) {
        Some(f) => f.clone(),
        None => {
            let f = formate
                .first()
                .cloned()
                .ok_or_else(|| nicht_erkannt("no date format", "kein Datumsformat"))?;
            if !(tag_zuerst && f.0.starts_with("TT/")) {
                fragen.push(Frage::DateFormat {
                    formats: formate.clone(),
                });
            }
            f
        }
    };

    let mut profil = Profil {
        trennzeichen: trenn,
        kodierung,
        kopfzeilen: von,
        ueberschriften: kopf.clone(),
        ohne_ueberschriften: kopf.is_none(),
        fusszeilen: saetze.len() - 1 - bis,
        datumsformat,
        dezimaltrenner: dezimal,
        tausendertrenner: Some(tausender),
        spalten: Spalten {
            buchungstag: buchungstag + 1,
            valuta: valuta.map(|j| j + 1),
            betrag: betrag + 1,
            saldo: saldo.map(|j| j + 1),
            name: name.map(|j| j + 1),
            iban: (iban_spalte.len() == 1).then(|| iban_spalte[0] + 1),
            verwendungszweck: zweck.map(|j| j + 1),
            bankreferenz: None,
            original_amount: None,
            original_currency: None,
            original_rate: None,
        },
        vorzeichen: match sh.as_slice() {
            [j] => Vorzeichen::Kennzeichen {
                spalte: j + 1,
                soll: "S".into(),
                haben: "H".into(),
            },
            _ => Vorzeichen::ImBetrag,
        },
        currency: None,
    };

    // The answers: a field moved to a column another field holds trades places with it.
    for (&feld, &spalte) in &antworten.columns {
        if spalte == 0 || spalte > n {
            return Err(validation(
                format!("the file has {n} columns; column {spalte} does not exist"),
                format!("Die Datei hat {n} Spalten; Spalte {spalte} gibt es nicht."),
            ));
        }
        let vorher = feld.spalte(&mut profil.spalten).get();
        for f in [
            Feld::PostingDate,
            Feld::ValueDate,
            Feld::Amount,
            Feld::Saldo,
            Feld::Name,
            Feld::Iban,
            Feld::RemittanceInfo,
        ] {
            if f != feld && f.spalte(&mut profil.spalten).get() == Some(spalte) {
                f.spalte(&mut profil.spalten).set(vorher);
            }
        }
        feld.spalte(&mut profil.spalten).set(Some(spalte));
        fragen.retain(|q| !matches!(q, Frage::Column { field, .. } if *field == feld));
    }
    if let Some(f) = &antworten.date_format {
        profil.datumsformat = f.clone();
        fragen.retain(|q| !matches!(q, Frage::DateFormat { .. }));
    }
    profil
        .pruefen()
        .map_err(|e| nicht_erkannt(&e.message, e.message_de.as_deref().unwrap_or(&e.message)))?;
    Ok(Erkennung {
        profil,
        fragen,
        spalten: kopf.unwrap_or_default(),
        beispiel: zeilen[0].iter().map(|c| c.trim().to_string()).collect(),
    })
}

/// A saved profile fits a file when it reads it: its headings stand in the file word for word
/// and every line reads by it.
pub fn passt(bytes: &[u8], p: &Profil) -> bool {
    csv(bytes, p).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A returned direct debit carries its reason (camt TxDtls/RtrInf; vw-zahl-017): read as the code.
    #[test]
    fn camt_return_reason() {
        let x = r#"<?xml version="1.0" encoding="UTF-8"?>
<Document xmlns="urn:iso:std:iso:20022:tech:xsd:camt.053.001.08"><BkToCstmrStmt>
<GrpHdr><MsgId>M</MsgId><CreDtTm>2027-03-12T20:00:00+01:00</CreDtTm></GrpHdr>
<Stmt><Id>S</Id><ElctrncSeqNb>1</ElctrncSeqNb><Acct><Id><Othr><Id>MUSTERKONTO-1</Id></Othr></Id><Ccy>EUR</Ccy></Acct>
<Bal><Tp><CdOrPrtry><Cd>OPBD</Cd></CdOrPrtry></Tp><Amt Ccy="EUR">0.00</Amt><CdtDbtInd>CRDT</CdtDbtInd><Dt><Dt>2027-03-11</Dt></Dt></Bal>
<Bal><Tp><CdOrPrtry><Cd>CLBD</Cd></CdOrPrtry></Tp><Amt Ccy="EUR">1000.00</Amt><CdtDbtInd>CRDT</CdtDbtInd><Dt><Dt>2027-03-12</Dt></Dt></Bal>
<Ntry><Amt Ccy="EUR">1000.00</Amt><CdtDbtInd>CRDT</CdtDbtInd><Sts><Cd>BOOK</Cd></Sts><BookgDt><Dt>2027-03-12</Dt></BookgDt><BkTxCd/>
<NtryDtls><TxDtls><Refs><EndToEndId>E2E-1</EndToEndId></Refs><Amt Ccy="EUR">1000.00</Amt><CdtDbtInd>CRDT</CdtDbtInd>
<RtrInf><Rsn><Cd>AM04</Cd></Rsn></RtrInf></TxDtls></NtryDtls></Ntry>
</Stmt></BkToCstmrStmt></Document>"#;
        let a = camt(x.as_bytes()).unwrap();
        assert_eq!(a.zeilen[0].return_reason.as_deref(), Some("AM04"));
    }

    /// An account kept in another currency is read in its currency (kb umsatzsteuer/waehrungsumrechnung.md,
    /// "Bankkonto in fremder Währung"; op-waehrung-014): the balance states it.
    #[test]
    fn foreign_currency_account_read_in_its_currency() {
        assert_eq!(mt_saldo("C260131USD100,00", "60F").unwrap().2, "USD");
        assert_eq!(mt_saldo("C260131EUR100,00", "60F").unwrap().2, "EUR");
    }

    #[test]
    fn csv_quotes_and_mt940_dates() {
        assert_eq!(
            datensaetze("a;\"b;\"\"c\"\"\"\r\n\n1;2\n", ';'),
            [vec!["a", "b;\"c\""], vec!["1", "2"]]
        );
        assert_eq!(jjmmtt("991231"), NaiveDate::from_ymd_opt(1999, 12, 31));
        let (z, mmtt) = mt_umsatz("2601020101DR200,00NDDTNONREF//BANK-1").unwrap();
        assert_eq!((z.betrag.to_string(), mmtt), ("-200.00".into(), Some((1, 1))));
        // The year of the booking date comes from the balances, not from the value date: booked on
        // 2 January for a value date in November of the year before (the month rule read 2026-01-02).
        let d = |s: &str| s.parse::<NaiveDate>().unwrap();
        assert_eq!(
            buchungstag(1, 2, d("2026-12-30"), d("2027-01-02")),
            Some(d("2027-01-02"))
        );
        assert_eq!(buchungstag(1, 2, d("2026-12-30"), d("2026-12-31")), None);
    }

    /// A CSV profile with headings refuses a file whose headings differ (columns swapped).
    #[test]
    fn csv_headings_word_for_word() {
        let mut p = crate::bank::beispiel();
        p.ueberschriften = Some(
            "Buchungstag;Valuta;Name;IBAN;Verwendungszweck;Betrag;Saldo;Bankreferenz;Hinweis"
                .split(';')
                .map(String::from)
                .collect(),
        );
        let zeile = "15.01.2026;14.01.2026;A;;x;1,00;1,00;R;\n";
        assert!(
            csv(
                format!("Buchungstag;Valuta;Name;IBAN;Verwendungszweck;Betrag;Saldo;Bankreferenz;Hinweis\n{zeile}")
                    .as_bytes(),
                &p
            )
            .is_ok()
        );
        assert!(
            csv(
                format!("Valuta;Buchungstag;Name;IBAN;Verwendungszweck;Betrag;Saldo;Bankreferenz;Hinweis\n{zeile}")
                    .as_bytes(),
                &p
            )
            .is_err()
        );
    }

    /// The original amount, its currency and the rate of a card payment abroad.
    #[test]
    fn csv_original_amount() {
        let mut p = crate::bank::beispiel();
        let kopf =
            "Buchungstag;Valuta;Name;IBAN;Verwendungszweck;Betrag;Saldo;Bankreferenz;Hinweis;Ursprung;Waehrung;Kurs";
        p.ueberschriften = Some(kopf.split(';').map(String::from).collect());
        p.spalten.original_amount = Some(10);
        assert!(p.pruefen().is_err());
        p.spalten.original_currency = Some(11);
        p.spalten.original_rate = Some(12);
        assert!(p.pruefen().is_ok());
        let datei = format!(
            "{kopf}\n15.01.2026;14.01.2026;A;;x;1,00;1,00;R;;-1,15;USD;1,1502\n16.01.2026;16.01.2026;B;;y;1,00;2,00;S;;;;\n"
        );
        let a = csv(datei.as_bytes(), &p).unwrap();
        let o = a.zeilen[0].original.clone().unwrap();
        assert_eq!(
            (o.amount, o.currency.as_str(), o.exchange_rate),
            ("1.15".parse().unwrap(), "USD", "1.1502".parse().ok())
        );
        assert!(a.zeilen[1].original.is_none());
    }

    /// Every date format reads 31 January 2026 in its own notation; an unknown one names the others.
    #[test]
    fn date_formats_are_data() {
        let tag = NaiveDate::from_ymd_opt(2026, 1, 31).unwrap();
        for (name, muster) in DATUMSFORMATE {
            let f: Datumsformat = serde_json::from_value(serde_json::json!(name)).unwrap();
            assert_eq!(
                NaiveDate::parse_from_str(&tag.format(muster).to_string(), f.muster()),
                Ok(tag),
                "{name}"
            );
        }
        let e = serde_json::from_value::<Datumsformat>(serde_json::json!("TT_MM_JJJJ")).unwrap_err();
        assert!(e.to_string().contains("expected one of `TT.MM.JJJJ`"), "{e}");
        // Answer 4 of domain review: MM/TT/JJJJ only when a profile names it; a profile
        // never comes without a named date format (nothing is detected or defaulted).
        let mut p = serde_json::to_value(crate::bank::beispiel()).unwrap();
        assert_ne!(p["datumsformat"], "MM/TT/JJJJ");
        p.as_object_mut().unwrap().remove("datumsformat");
        assert!(serde_json::from_value::<Profil>(p).is_err());
    }
}
