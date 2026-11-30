//! The protocol of the ERiC worker (ADR 0055): one JSON [`Request`] on standard input, one JSON
//! [`Answer`] on standard output. The rules that need no library live here, so that the caller and
//! the worker share them; the binary loads the library.

use serde::{Deserialize, Serialize};

pub const HOME: &str = "DECUMA_ERIC_HOME";
pub const HERSTELLER_ID: &str = "DECUMA_ELSTER_HERSTELLER_ID";
pub const MODE: &str = "DECUMA_ERIC_MODE";
/// What stands in a data set for the sender's number until the worker puts it in.
pub const PLACEHOLDER: &str = "00000";
/// Accepted by the ELSTER server and deleted on arrival (research, test environment).
pub const TESTMERKER: &str = "700000004";
/// The largest request the worker reads.
pub const MAX_REQUEST: u64 = 16 << 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    Test,
    Live,
}

impl Mode {
    pub fn as_str(self) -> &'static str {
        match self {
            Mode::Test => "test",
            Mode::Live => "live",
        }
    }
    /// The switch of the installation: `live` only when it says exactly that.
    pub fn from_switch(v: Option<&str>) -> Result<Mode, String> {
        match v.map(str::trim).unwrap_or_default() {
            "" | "test" => Ok(Mode::Test),
            "live" => Ok(Mode::Live),
            _ => Err(format!("{MODE} is test or live")),
        }
    }
}

/// No `Debug`: it carries the certificate and the PIN.
#[derive(Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Request {
    Version,
    Validate {
        datenart: String,
        xml: String,
    },
    Send {
        mode: Mode,
        datenart: String,
        xml: String,
        /// PKCS#12, base64.
        certificate: String,
        pin: String,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Finding {
    /// The official code.
    pub code: String,
    /// The official text.
    pub text: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Version,
    /// The plausibility check found no error.
    Valid,
    /// The plausibility check found errors.
    Invalid,
    /// The ELSTER server took it.
    Accepted,
    /// It did not leave, or the server refused it.
    Rejected,
    /// It may have left.
    Unknown,
    /// The library, the request or the installation; nothing left.
    Setup,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Answer {
    pub outcome: Outcome,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub findings: Vec<Finding>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transferticket: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_answer: Option<String>,
    /// The protocol PDFs, base64, in the order the library made them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub protocol_pdfs: Vec<String>,
}

impl Answer {
    pub fn of(outcome: Outcome) -> Self {
        Answer {
            outcome,
            version: None,
            findings: vec![],
            transferticket: None,
            server_answer: None,
            protocol_pdfs: vec![],
        }
    }
    pub fn with(outcome: Outcome, code: impl Into<String>, text: impl Into<String>) -> Self {
        Answer {
            findings: vec![Finding {
                code: code.into(),
                text: text.into(),
            }],
            ..Self::of(outcome)
        }
    }
}

/// Whether this text may be sent in `mode`, the installation being switched to `switch`. Checked on
/// the bytes, so that nothing hides in a comment, a CDATA section or a DTD.
pub fn sendable(xml: &str, mode: Mode, switch: Mode) -> Result<(), &'static str> {
    plain(xml)?;
    let n = xml.matches("Testmerker").count();
    match mode {
        Mode::Test => {
            let header = xml
                .split_once("<TransferHeader")
                .and_then(|(_, r)| r.split_once("</TransferHeader>"))
                .map(|(h, _)| h)
                .unwrap_or_default();
            if n == 2 && header.contains(&format!("<Testmerker>{TESTMERKER}</Testmerker>")) {
                Ok(())
            } else {
                Err("a test transmission carries exactly one Testmerker 700000004 in its transfer header")
            }
        }
        Mode::Live if switch != Mode::Live => Err("this installation is not switched to live transmission"),
        Mode::Live if n != 0 => Err("a live transmission carries no Testmerker"),
        Mode::Live => Ok(()),
    }
}

/// Plain elements and text only.
pub fn plain(xml: &str) -> Result<(), &'static str> {
    let body = xml
        .strip_prefix("<?xml version=\"1.0\" encoding=\"UTF-8\"?>")
        .unwrap_or(xml);
    if body.contains("<!") || body.contains("<?") || body.contains('\0') {
        Err("comments, CDATA sections, DTDs and processing instructions are not accepted")
    } else {
        Ok(())
    }
}

/// Puts the sender's number into the fields made for it, and nowhere else.
pub fn with_id(xml: &str, id: &str) -> String {
    ["HerstellerID", "Kz09"].iter().fold(xml.to_string(), |x, t| {
        x.replace(&format!("<{t}>{PLACEHOLDER}</{t}>"), &format!("<{t}>{id}</{t}>"))
    })
}

/// Takes the sender's number out of its two fields again; a figure that happens to be equal stays.
pub fn without_id(xml: &str, id: &str) -> String {
    let mut out = xml.to_string();
    for t in ["HerstellerID", "Kz09"] {
        // `>id</`, between an opening and a closing tag of that local name, with any prefix.
        let mut from = 0;
        while let Some(i) = out[from..].find(&format!("{t}>{id}</")).map(|i| i + from) {
            let at = i + t.len() + 1;
            let closing = out[at + id.len() + 2..].split('>').next().unwrap_or_default();
            if closing.rsplit(':').next() == Some(t) {
                out.replace_range(at..at + id.len(), PLACEHOLDER);
            }
            from = at;
        }
    }
    out
}

/// No other process of this user reads the memory or the environment of this one, and it writes no
/// core dump. For the server that holds the certificate during a call, and for the worker.
#[cfg(target_os = "linux")]
pub fn not_dumpable() -> bool {
    // SAFETY: a plain system call.
    unsafe { libc::prctl(libc::PR_SET_DUMPABLE, 0, 0, 0, 0) == 0 }
}

#[cfg(not(target_os = "linux"))]
pub fn not_dumpable() -> bool {
    false
}

#[cfg(unix)]
pub fn own_uid() -> u32 {
    // SAFETY: no arguments, cannot fail.
    unsafe { libc::geteuid() }
}

pub fn id_ok(id: &str) -> bool {
    id.len() == 5 && id.bytes().all(|b| b.is_ascii_digit()) && id != PLACEHOLDER
}

/// `UStVA_2026`, `ZMDO`: no path, no surprise.
pub fn datenart_ok(d: &str) -> bool {
    !d.is_empty() && d.len() <= 40 && d.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.'))
}

/// The contents of every element of that local name, entities resolved, in document order.
pub fn texts(xml: &str, name: &str) -> Vec<String> {
    let mut out = vec![];
    let mut rest = xml;
    while let Some(i) = rest.find('<') {
        rest = &rest[i + 1..];
        let Some(e) = rest.find('>') else { break };
        let (tag, after) = (&rest[..e], &rest[e + 1..]);
        rest = after;
        let local = tag.split_whitespace().next().unwrap_or_default();
        if tag.starts_with('/') || tag.ends_with('/') || local.rsplit(':').next() != Some(name) {
            continue;
        }
        if let Some(end) = after.find(&format!("</{local}>")) {
            let t = after[..end]
                .replace("&lt;", "<")
                .replace("&gt;", ">")
                .replace("&quot;", "\"")
                .replace("&apos;", "'")
                .replace("&amp;", "&");
            out.push(t.split_whitespace().collect::<Vec<_>>().join(" "));
            rest = &after[end..];
        }
    }
    out
}

/// The raw inside of every element of that local name.
pub fn blocks<'a>(xml: &'a str, name: &str) -> Vec<&'a str> {
    let mut out = vec![];
    for (i, _) in xml.match_indices(name) {
        let Some(open) = xml[..i].rfind('<') else { continue };
        let prefix = &xml[open + 1..i];
        if !(prefix.is_empty() || prefix.ends_with(':') && !prefix.contains(['/', ' '])) {
            continue;
        }
        let (Some(e), Some(end)) = (xml[i..].find('>'), xml[i..].find(&format!("</{prefix}{name}>"))) else {
            continue;
        };
        if xml[i + name.len()..].starts_with(['>', ' ']) && e < end {
            out.push(&xml[i + e + 1..i + end]);
        }
    }
    out
}

/// The errors (or, with `Hinweis`, the hints) of a plausibility answer.
pub fn findings(xml: &str) -> Vec<Finding> {
    blocks(xml, "FehlerRegelpruefung")
        .into_iter()
        .map(|b| Finding {
            code: texts(b, "FachlicheFehlerId").into_iter().next().unwrap_or_default(),
            text: texts(b, "Text").into_iter().next().unwrap_or_default(),
        })
        .collect()
}

pub const RC_OK: i32 = 0;
pub const RC_PLAUSIBILITY: i32 = 610001002;
/// Return codes of a transmission that prove it did not leave: wrong PIN, unreadable or unusable
/// signing key, no connection to the proxy or the server. Closed; a code not listed may have left.
/// Not listed: errors of the encryption key (610201114, 610201222), which the answer needs too.
const NOT_SENT: &[i32] = &[
    610201106, 610201107, 610201111, 610201112, 610201113, 610201203, 610201205, 610201221, 610101276, 610101278,
    610101280, 610101284,
];
/// The server answered with an error in the transfer header or the header of the one data block.
const REFUSED: &[i32] = &[610101210, 610101292];

/// The class of a transmission from the library's return code and the two return buffers.
pub fn classify(rc: i32, rc_text: &str, answer: &str, server: &str) -> Answer {
    let ticket = texts(answer, "TransferTicket")
        .into_iter()
        .chain(texts(server, "TransferTicket"))
        .find(|t| !t.is_empty());
    let mut a = match rc {
        RC_OK if ticket.is_some() => Answer::of(Outcome::Accepted),
        RC_OK => Answer::with(Outcome::Unknown, "0", "no Transferticket in the answer"),
        RC_PLAUSIBILITY => Answer {
            findings: findings(answer),
            ..Answer::of(Outcome::Rejected)
        },
        c if NOT_SENT.contains(&c) => Answer::with(Outcome::Rejected, c.to_string(), rc_text),
        c if REFUSED.contains(&c) => {
            let (codes, texts) = (texts(server, "Code"), texts(server, "Text"));
            let found: Vec<Finding> = codes
                .into_iter()
                .zip(texts)
                .filter(|(c, _)| !c.is_empty() && c != "0")
                .map(|(code, text)| Finding { code, text })
                .collect();
            if found.is_empty() {
                // The server's error is not readable: not proven that it refused.
                Answer::with(Outcome::Unknown, c.to_string(), rc_text)
            } else {
                Answer {
                    findings: found,
                    ..Answer::of(Outcome::Rejected)
                }
            }
        }
        c => Answer::with(Outcome::Unknown, c.to_string(), rc_text),
    };
    a.transferticket = ticket;
    a.server_answer = Some(server.to_string()).filter(|s| !s.is_empty());
    a
}

#[cfg(test)]
mod tests {
    use super::*;

    fn xml(marker: &str) -> String {
        format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?><Elster><TransferHeader version=\"11\">{marker}<HerstellerID>00000</HerstellerID></TransferHeader><DatenTeil><Kz09>00000</Kz09><Name>00000</Name></DatenTeil></Elster>"
        )
    }

    #[test]
    fn test_needs_the_marker_and_live_the_switch_and_none() {
        let (t, l) = (xml("<Testmerker>700000004</Testmerker>"), xml(""));
        assert!(sendable(&t, Mode::Test, Mode::Test).is_ok());
        assert!(sendable(&t, Mode::Test, Mode::Live).is_ok());
        assert!(sendable(&l, Mode::Test, Mode::Test).is_err(), "no marker");
        assert!(
            sendable(&xml("<Testmerker>700000001</Testmerker>"), Mode::Test, Mode::Test).is_err(),
            "another marker"
        );
        assert!(
            sendable(
                &t.replace("</DatenTeil>", "<Testmerker>1</Testmerker></DatenTeil>"),
                Mode::Test,
                Mode::Test
            )
            .is_err()
        );
        assert!(sendable(&l, Mode::Live, Mode::Live).is_ok());
        assert!(sendable(&l, Mode::Live, Mode::Test).is_err(), "not switched");
        assert!(sendable(&t, Mode::Live, Mode::Live).is_err(), "a marker in a live case");
        let hidden = l.replace("<Datenteil>", "").replace(
            "<HerstellerID>",
            "<!--<Testmerker>700000004</Testmerker>--><HerstellerID>",
        );
        assert!(
            sendable(&hidden, Mode::Test, Mode::Test).is_err(),
            "a marker in a comment"
        );
        for s in [None, Some(""), Some("test")] {
            assert_eq!(Mode::from_switch(s), Ok(Mode::Test));
        }
        assert_eq!(Mode::from_switch(Some("live")), Ok(Mode::Live));
        assert!(Mode::from_switch(Some("Live ja")).is_err());
    }

    #[test]
    fn the_senders_number_goes_only_into_its_fields() {
        let x = with_id(&xml(""), "12345");
        assert!(x.contains("<HerstellerID>12345</HerstellerID>") && x.contains("<Kz09>12345</Kz09>"));
        assert!(x.contains("<Name>00000</Name>"));
        let back = without_id(
            "<e:HerstellerID>12345</e:HerstellerID><Kz09>12345</Kz09><Kz81>12345</Kz81>",
            "12345",
        );
        assert_eq!(
            back,
            "<e:HerstellerID>00000</e:HerstellerID><Kz09>00000</Kz09><Kz81>12345</Kz81>"
        );
        assert!(!id_ok("00000") && !id_ok("1234a") && id_ok("12345"));
        assert!(datenart_ok("UStVA_2026") && !datenart_ok("../x") && !datenart_ok(""));
    }

    /// Only a Transferticket is acceptance; only the closed list is a refusal; the rest is unknown.
    #[test]
    fn classes_of_a_transmission() {
        let ok = "<EricBearbeiteVorgang><Erfolg><Transferticket>x</Transferticket></Erfolg></EricBearbeiteVorgang>";
        let ticket = "<e:Elster><e:TransferTicket>el123</e:TransferTicket><e:RC><e:Rueckgabe><e:Code>0</e:Code><e:Text>ok</e:Text></e:Rueckgabe></e:RC></e:Elster>";
        let a = classify(0, "", ok, ticket);
        assert_eq!(
            (a.outcome, a.transferticket.as_deref()),
            (Outcome::Accepted, Some("el123"))
        );
        assert_eq!(classify(0, "", "", "").outcome, Outcome::Unknown, "no ticket");
        let refused = "<Elster><RC><Rueckgabe><Code>371015213</Code><Text>a &amp; b</Text></Rueckgabe></RC></Elster>";
        let a = classify(610101210, "t", "", refused);
        assert_eq!(a.outcome, Outcome::Rejected);
        assert_eq!(
            a.findings,
            vec![Finding {
                code: "371015213".into(),
                text: "a & b".into()
            }]
        );
        assert_eq!(
            classify(610101210, "t", "", "").outcome,
            Outcome::Unknown,
            "no readable server answer"
        );
        assert_eq!(
            classify(610101278, "t", "", "").outcome,
            Outcome::Rejected,
            "no connection"
        );
        assert_eq!(classify(610201106, "t", "", "").outcome, Outcome::Rejected, "PIN");
        for rc in [
            610101271, 610101279, 610101283, 610101200, 610001001, 610201125, 610201114, 610201222, 1,
        ] {
            assert_eq!(classify(rc, "t", "", "").outcome, Outcome::Unknown, "{rc}");
        }
        let pl = "<r:FehlerRegelpruefung><r:FachlicheFehlerId>110085064</r:FachlicheFehlerId><r:Text>Kz83</r:Text></r:FehlerRegelpruefung>";
        assert_eq!(classify(RC_PLAUSIBILITY, "", pl, "").findings[0].code, "110085064");
    }
}
