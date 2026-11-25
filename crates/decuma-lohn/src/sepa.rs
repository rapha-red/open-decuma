//! The one writer of SEPA credit transfer files: ISO 20022 pain.001.001.09 in the profile of the
//! Deutsche Kreditwirtschaft (Anlage 3 of the DFÜ-Abkommen, version 26.11; schema
//! pain.001.001.09_GBIC_5). One batch (PmtInf) per execution day. The product initiates no
//! payment; the person uploads the file to the bank. Before a file is returned the writer checks
//! what the schema does not: character set, blank text, identifier pattern and slashes, IBAN
//! check digits, amounts, count and control sum. A violation is refused naming the field; nothing
//! is cut or replaced (kb banking/sepa-ueberweisung-pain001.md, "Folgen für die Software").
//! Golden files and oracle: the cases bank-pain001-* (tests/cases/katalog-bankformate),
//! `scripts/orakel/sepa-pruefen.py`.

use std::collections::BTreeMap;

use chrono::{NaiveDate, NaiveDateTime};
use decuma_commands::{Code, Error};
use rust_decimal::Decimal;

pub const NAMESPACE: &str = "urn:iso:std:iso:20022:tech:xsd:pain.001.001.09";

pub struct Ueberweisung {
    pub ausfuehrung: NaiveDate,
    pub empfaenger: String,
    pub iban: String,
    /// 0.00 makes no transfer.
    pub betrag: Decimal,
    /// Unstructured remittance information (Ustrd, at most 140 characters).
    pub zweck: String,
    /// EndToEndId (at most 35 characters of the narrow set).
    pub referenz: String,
}

pub struct Datei {
    /// MsgId, new for every file; the batches are `<kennung>-<n>`.
    pub kennung: String,
    pub erstellt: NaiveDateTime,
    pub auftraggeber: String,
    pub iban: String,
    pub posten: Vec<Ueberweisung>,
}

fn abgelehnt(feld: &str, en: impl Into<String>, de: impl Into<String>) -> Error {
    Error::new(Code::Validation, format!("{feld}: {}", en.into()))
        .de(format!("{feld}: {}", de.into()))
        .next("Change the master data, then create the file again; the bank may refuse the whole file otherwise.")
        .next_de("Stammdaten ändern und die Datei neu erzeugen")
}

/// Upper case without spaces, two letters, two check digits, 11 to 30 letters or digits, and the
/// ISO 7064 check (mod 97 = 1).
pub fn iban(s: &str, wessen: &str) -> Result<String, Error> {
    let i: String = s
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect::<String>()
        .to_uppercase();
    let form = (15..=34).contains(&i.len())
        && i[..2].bytes().all(|c| c.is_ascii_uppercase())
        && i.bytes().all(|c| c.is_ascii_alphanumeric());
    let pruefung = form
        && i[4..].bytes().chain(i[..4].bytes()).fold(0u32, |r, c| {
            let v = if c.is_ascii_digit() {
                (c - b'0') as u32
            } else {
                (c - b'A') as u32 + 10
            };
            if v >= 10 { (r * 100 + v) % 97 } else { (r * 10 + v) % 97 }
        }) == 1;
    if !pruefung {
        return Err(
            Error::new(Code::Validation, format!("{wessen}: {s:?} is no valid IBAN"))
                .de(format!("{wessen}: {s:?} ist keine gültige IBAN."))
                .next("Enter the IBAN as the bank states it.")
                .next_de("IBAN so eintragen, wie die Bank sie nennt"),
        );
    }
    Ok(i)
}

/// Characters the banks accept in names and remittance text: the basic set and the extended set
/// they must accept (Anlage 3, chapter 2.1 "Zeichensatz").
fn zeichen_erlaubt(c: char) -> bool {
    c.is_ascii_alphanumeric() || " ':?,-(+.)/".contains(c) || "ÄÖÜäöüß&*$%".contains(c)
}

/// A name or remittance text: not blank, at most `max` characters, only allowed characters.
pub fn text(feld: &str, s: &str, max: usize) -> Result<String, Error> {
    if s.trim().is_empty() {
        return Err(abgelehnt(
            feld,
            "blank text",
            "Das Feld ist leer oder enthält nur Leerzeichen.",
        ));
    }
    let n = s.chars().count();
    if n > max {
        return Err(abgelehnt(
            feld,
            format!("{n} characters, at most {max} allowed; nothing is cut"),
            format!("{n} Zeichen, erlaubt sind höchstens {max}; es wird nichts gekürzt."),
        ));
    }
    let mut falsch: Vec<String> = vec![];
    for c in s.chars().filter(|c| !zeichen_erlaubt(*c)) {
        let x = format!("\"{c}\"");
        if !falsch.contains(&x) {
            falsch.push(x);
        }
    }
    if !falsch.is_empty() {
        let f = falsch.join(", ");
        return Err(abgelehnt(
            feld,
            format!("the characters {f} lie outside the SEPA character set"),
            format!("Die Zeichen {f} liegen außerhalb des SEPA-Zeichensatzes."),
        ));
    }
    Ok(s.replace('&', "&amp;"))
}

/// An identifier (MsgId, PmtInfId, EndToEndId): 1 to 35 characters of the narrow set, no slash at
/// the start or end, no double slash (Anlage 3, chapters 2.1 and 2.3.1.1).
pub fn kennung(feld: &str, s: &str) -> Result<String, Error> {
    let muster = (1..=35).contains(&s.chars().count())
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "+?/-:().,' ".contains(c));
    if !muster {
        return Err(abgelehnt(
            feld,
            format!("{s:?} is no SEPA identifier (1 to 35 of A-Z a-z 0-9 + ? / - : ( ) . , ' and space)"),
            format!(
                "{s:?} ist keine SEPA-Kennung (1 bis 35 Zeichen aus A-Z a-z 0-9 + ? / - : ( ) . , ' und Leerzeichen)."
            ),
        ));
    }
    if s.starts_with('/') || s.ends_with('/') {
        return Err(abgelehnt(
            feld,
            format!("{s:?} starts or ends with a slash"),
            format!("{s:?} beginnt oder endet mit einem Schrägstrich."),
        ));
    }
    if s.contains("//") {
        return Err(abgelehnt(
            feld,
            format!("{s:?} contains two slashes in a row"),
            format!("{s:?} enthält zwei Schrägstriche hintereinander."),
        ));
    }
    Ok(s.to_string())
}

fn betrag(feld: &str, b: Decimal) -> Result<(), Error> {
    let hoechst = Decimal::new(99_999_999_999, 2);
    if b < Decimal::new(1, 2) || b > hoechst || b.round_dp(2) != b {
        return Err(abgelehnt(
            feld,
            format!("{b} is no transfer amount (0.01 to 999,999,999.99, two decimals)"),
            format!("{b} ist kein Betrag für eine Überweisung (0,01 bis 999.999.999,99, zwei Nachkommastellen)."),
        ));
    }
    Ok(())
}

/// The pain.001.001.09 document of the transfers, one batch per execution day, checked by
/// [`pruefen`] before it is returned.
pub fn pain001(d: &Datei) -> Result<String, Error> {
    let msg = kennung("Nachrichtenkennung", &d.kennung)?;
    let auftraggeber = text("Name des Auftraggebers", &d.auftraggeber, 70)?;
    let schuldner = iban(&d.iban, "Konto des Auftraggebers")?;
    let mut tage: BTreeMap<NaiveDate, Vec<String>> = BTreeMap::new();
    let mut summen: BTreeMap<NaiveDate, Decimal> = BTreeMap::new();
    for p in d.posten.iter().filter(|p| !p.betrag.is_zero()) {
        let wer = &p.empfaenger;
        betrag(&format!("Betrag an {wer}"), p.betrag)?;
        tage.entry(p.ausfuehrung).or_default().push(format!(
            "<CdtTrfTxInf><PmtId><EndToEndId>{}</EndToEndId></PmtId><Amt><InstdAmt Ccy=\"EUR\">{:.2}</InstdAmt></Amt><Cdtr><Nm>{}</Nm></Cdtr><CdtrAcct><Id><IBAN>{}</IBAN></Id></CdtrAcct><RmtInf><Ustrd>{}</Ustrd></RmtInf></CdtTrfTxInf>\n",
            kennung(&format!("Referenz der Überweisung an {wer}"), &p.referenz)?,
            p.betrag,
            text("Name des Empfängers", wer, 70)?,
            iban(&p.iban, &format!("IBAN von {wer}"))?,
            text(&format!("Verwendungszweck an {wer}"), &p.zweck, 140)?,
        ));
        *summen.entry(p.ausfuehrung).or_default() += p.betrag;
    }
    if tage.is_empty() {
        return Err(Error::new(Code::Validation, "nothing to transfer").de("Es gibt nichts zu überweisen."));
    }
    let n: usize = tage.values().map(Vec::len).sum();
    let summe: Decimal = summen.values().sum();
    let mut x = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    x += &format!("<Document xmlns=\"{NAMESPACE}\">\n<CstmrCdtTrfInitn>\n");
    x += &format!(
        "<GrpHdr><MsgId>{msg}</MsgId><CreDtTm>{}</CreDtTm><NbOfTxs>{n}</NbOfTxs><CtrlSum>{summe:.2}</CtrlSum><InitgPty><Nm>{auftraggeber}</Nm></InitgPty></GrpHdr>\n",
        d.erstellt.format("%Y-%m-%dT%H:%M:%S"),
    );
    for (i, (tag, tx)) in tage.iter().enumerate() {
        let id = kennung("Kennung des Sammlers", &format!("{}-{}", d.kennung, i + 1))?;
        x += &format!(
            "<PmtInf><PmtInfId>{id}</PmtInfId><PmtMtd>TRF</PmtMtd><NbOfTxs>{}</NbOfTxs><CtrlSum>{:.2}</CtrlSum><PmtTpInf><SvcLvl><Cd>SEPA</Cd></SvcLvl></PmtTpInf><ReqdExctnDt><Dt>{tag}</Dt></ReqdExctnDt><Dbtr><Nm>{auftraggeber}</Nm></Dbtr><DbtrAcct><Id><IBAN>{schuldner}</IBAN></Id></DbtrAcct><DbtrAgt><FinInstnId><Othr><Id>NOTPROVIDED</Id></Othr></FinInstnId></DbtrAgt><ChrgBr>SLEV</ChrgBr>\n",
            tx.len(),
            summen[tag],
        );
        x += &tx.concat();
        x += "</PmtInf>\n";
    }
    x += "</CstmrCdtTrfInitn>\n</Document>\n";
    pruefen(&x)?;
    Ok(x)
}

fn werte<'a>(s: &'a str, tag: &str) -> Vec<&'a str> {
    let (auf, zu) = (format!("<{tag}"), format!("</{tag}>"));
    s.split(&auf)
        .skip(1)
        .filter_map(|t| t.split_once('>').and_then(|(_, r)| r.split_once(&zu)).map(|(v, _)| v))
        .collect()
}

/// Count and control sum of every batch and of the group against the amounts in a written file
/// (the DK requires the check before the file goes to the bank; the schema does not do it).
pub fn pruefen(x: &str) -> Result<(), Error> {
    let falsch = |wo: &str| {
        Error::new(
            Code::Internal,
            format!("{wo}: count or control sum differs from the transfers"),
        )
        .de(format!(
            "{wo}: Anzahl oder Kontrollsumme weicht von den Überweisungen ab."
        ))
    };
    let zahl = |v: &[&str]| {
        v.iter()
            .map(|b| b.parse::<Decimal>().unwrap_or(Decimal::MIN))
            .sum::<Decimal>()
    };
    let (kopf, rest) = x.split_once("</GrpHdr>").ok_or_else(|| falsch("GrpHdr"))?;
    let alle = werte(rest, "InstdAmt");
    if werte(kopf, "NbOfTxs") != [alle.len().to_string().as_str()]
        || werte(kopf, "CtrlSum").first().and_then(|c| c.parse::<Decimal>().ok()) != Some(zahl(&alle))
    {
        return Err(falsch("GrpHdr"));
    }
    for (i, b) in rest.split("<PmtInf>").skip(1).enumerate() {
        let k = b.split_once("<CdtTrfTxInf>").ok_or_else(|| falsch("PmtInf"))?.0;
        let betraege = werte(b, "InstdAmt");
        if werte(k, "NbOfTxs") != [betraege.len().to_string().as_str()]
            || werte(k, "CtrlSum").first().and_then(|c| c.parse::<Decimal>().ok()) != Some(zahl(&betraege))
        {
            return Err(falsch(&format!("PmtInf {}", i + 1)));
        }
    }
    Ok(())
}
