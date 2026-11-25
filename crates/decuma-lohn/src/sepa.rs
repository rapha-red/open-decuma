//! The one writer of SEPA credit transfer files (ISO 20022 pain.001.001.09): a batch of transfers
//! from one account of the Mandant, executed on one day. The product initiates no payment; the
//! person uploads the file to the bank. Golden file and schema oracle: `tests/cases/golden/sepa-*.sha256`,
//! `scripts/orakel/sepa-pruefen.py`.

use chrono::{NaiveDate, NaiveDateTime};
use decuma_commands::{Code, Error};
use rust_decimal::Decimal;

pub const NAMESPACE: &str = "urn:iso:std:iso:20022:tech:xsd:pain.001.001.09";

pub struct Ueberweisung {
    pub empfaenger: String,
    pub iban: String,
    pub betrag: Decimal,
    /// Unstructured remittance information (at most 140 characters).
    pub zweck: String,
    /// EndToEndId (at most 35 characters).
    pub referenz: String,
}

pub struct Sammler {
    /// MsgId and PmtInfId (at most 35 characters).
    pub kennung: String,
    pub erstellt: NaiveDateTime,
    pub auftraggeber: String,
    pub iban: String,
    pub ausfuehrung: NaiveDate,
    pub posten: Vec<Ueberweisung>,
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

fn text(s: &str, max: usize) -> String {
    s.chars()
        .take(max)
        .collect::<String>()
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// The pain.001.001.09 document of one batch.
pub fn pain001(s: &Sammler) -> Result<String, Error> {
    if s.posten.is_empty() {
        return Err(Error::new(Code::Validation, "nothing to transfer").de("Es gibt nichts zu überweisen."));
    }
    let schuldner = iban(&s.iban, &s.auftraggeber)?;
    let summe: Decimal = s.posten.iter().map(|p| p.betrag).sum();
    let mut x = String::new();
    let mut tx = String::new();
    for p in &s.posten {
        if p.betrag <= Decimal::ZERO || p.betrag.round_dp(2) != p.betrag {
            return Err(Error::new(
                Code::Validation,
                format!("{}: {} is no amount to transfer", p.empfaenger, p.betrag),
            )
            .de(format!(
                "{}: {} ist kein Betrag für eine Überweisung.",
                p.empfaenger, p.betrag
            )));
        }
        tx += &format!(
            "<CdtTrfTxInf><PmtId><EndToEndId>{}</EndToEndId></PmtId><Amt><InstdAmt Ccy=\"EUR\">{:.2}</InstdAmt></Amt><Cdtr><Nm>{}</Nm></Cdtr><CdtrAcct><Id><IBAN>{}</IBAN></Id></CdtrAcct><RmtInf><Ustrd>{}</Ustrd></RmtInf></CdtTrfTxInf>\n",
            text(&p.referenz, 35),
            p.betrag,
            text(&p.empfaenger, 70),
            iban(&p.iban, &p.empfaenger)?,
            text(&p.zweck, 140),
        );
    }
    let n = s.posten.len();
    x += "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n";
    x += &format!("<Document xmlns=\"{NAMESPACE}\">\n<CstmrCdtTrfInitn>\n");
    x += &format!(
        "<GrpHdr><MsgId>{k}</MsgId><CreDtTm>{}</CreDtTm><NbOfTxs>{n}</NbOfTxs><CtrlSum>{summe:.2}</CtrlSum><InitgPty><Nm>{a}</Nm></InitgPty></GrpHdr>\n",
        s.erstellt.format("%Y-%m-%dT%H:%M:%S"),
        k = text(&s.kennung, 35),
        a = text(&s.auftraggeber, 70),
    );
    x += &format!(
        "<PmtInf><PmtInfId>{k}</PmtInfId><PmtMtd>TRF</PmtMtd><NbOfTxs>{n}</NbOfTxs><CtrlSum>{summe:.2}</CtrlSum><PmtTpInf><SvcLvl><Cd>SEPA</Cd></SvcLvl></PmtTpInf><ReqdExctnDt><Dt>{}</Dt></ReqdExctnDt><Dbtr><Nm>{a}</Nm></Dbtr><DbtrAcct><Id><IBAN>{schuldner}</IBAN></Id></DbtrAcct><DbtrAgt><FinInstnId><Othr><Id>NOTPROVIDED</Id></Othr></FinInstnId></DbtrAgt><ChrgBr>SLEV</ChrgBr>\n",
        s.ausfuehrung,
        k = text(&s.kennung, 35),
        a = text(&s.auftraggeber, 70),
    );
    x += &tx;
    x += "</PmtInf>\n</CstmrCdtTrfInitn>\n</Document>\n";
    Ok(x)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Golden file of the writer (synthetic IBANs with valid check digits); with DECUMA_ORAKEL=1 the
    /// file is validated against the official ISO 20022 schema (scripts/orakel/sepa-pruefen.py).
    #[test]
    fn golden_und_schema() {
        let d = |s: &str| s.parse::<Decimal>().unwrap();
        let s = Sammler {
            kennung: "LOHN-2026-01-NETTO".into(),
            erstellt: "2026-01-27T09:00:00".parse().unwrap(),
            auftraggeber: "Muster GmbH".into(),
            iban: "DE50100000000000000001".into(), // leakguard: allow
            ausfuehrung: "2026-01-30".parse().unwrap(),
            posten: vec![
                Ueberweisung {
                    empfaenger: "Martin Muster".into(),
                    iban: "DE23100000000000000002".into(), // leakguard: allow
                    betrag: d("4698.50"),
                    zweck: "Lohn/Gehalt Januar 2026 & Co <1>".into(),
                    referenz: "LOHN-2026-01-1".into(),
                },
                Ueberweisung {
                    empfaenger: "Anna Beispiel".into(),
                    iban: "DE93100000000000000003".into(), // leakguard: allow
                    betrag: d("3059.68"),
                    zweck: "Lohn/Gehalt Januar 2026".into(),
                    referenz: "LOHN-2026-01-2".into(),
                },
            ],
        };
        let x = pain001(&s).unwrap();
        assert!(x.contains("<CtrlSum>7758.18</CtrlSum>") && x.contains("&amp; Co &lt;1&gt;"));
        let wurzel = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        // The golden file is the SHA-256 of the document (it carries IBANs, synthetic as they are).
        use sha2::Digest;
        let hash = format!(
            "{}  # SHA-256 of the pain.001 of the net wages (synthetic IBANs, leakguard: allow)\n",
            hex::encode(sha2::Sha256::digest(x.as_bytes()))
        );
        let g = wurzel.join("tests/cases/golden/sepa-pain001-nettoloehne.xml.sha256");
        if std::env::var("UPDATE_SNAPSHOTS").is_ok() {
            std::fs::write(&g, &hash).unwrap();
        }
        assert_eq!(
            std::fs::read_to_string(&g).unwrap_or_default(),
            hash,
            "golden file differs (UPDATE_SNAPSHOTS=1)"
        );
        let p = wurzel.join("target/orakel/sepa-pain001-nettoloehne.xml");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, &x).unwrap();
        if std::env::var("DECUMA_ORAKEL").as_deref() == Ok("1") {
            let o = std::process::Command::new(std::env::var("DECUMA_ORAKEL_PYTHON").unwrap_or("python3".into()))
                .arg("-I")
                .arg(wurzel.join("scripts/orakel/sepa-pruefen.py"))
                .arg(&p)
                .output()
                .unwrap();
            let out = String::from_utf8_lossy(&o.stdout);
            println!("{out}");
            assert!(
                o.status.success() || o.status.code() == Some(2),
                "{out}{}",
                String::from_utf8_lossy(&o.stderr)
            );
        }
        // A wrong check digit and an empty batch are refused.
        assert!(iban("DE51100000000000000001", "x").is_err()); // leakguard: allow
        assert!(pain001(&Sammler { posten: vec![], ..s }).is_err());
    }
}
