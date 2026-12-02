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
/// The end of a worker, whoever stops waiting for it: it ends itself, also inside a wrapper or a
/// container the server cannot kill. The server waits a little longer ([`Request::Send`], not_after).
pub const SECONDS: u64 = 140;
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

/// What stands on standard input. The sender's number comes with the request: in an environment
/// another process of the same user could read it for a moment.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Call {
    pub hersteller_id: String,
    pub request: Request,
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
    /// Opens the certificate and reads until when it is valid; no network.
    Certificate {
        /// PKCS#12, base64.
        certificate: String,
        pin: String,
    },
    Send {
        mode: Mode,
        /// Unix seconds: a worker that starts later (a wrapper that queued it) sends nothing.
        not_after: u64,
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
    /// The plausibility check found no error; the certificate opens with this PIN.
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
    /// Of a certificate: the last moment it is valid, Unix seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub valid_until: Option<i64>,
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
            valid_until: None,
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

/// A text of the library (a finding, an error, the server's answer) without the sender's number,
/// wherever it stands on its own, also where a figure is equal; what is sent is never touched by this.
pub fn masked(text: &str, id: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(i) = rest.find(id) {
        let alone = !rest[..i]
            .chars()
            .next_back()
            .or(out.chars().next_back())
            .is_some_and(char::is_alphanumeric)
            && !rest[i + id.len()..].chars().next().is_some_and(char::is_alphanumeric);
        out += &rest[..i];
        out += if alone { PLACEHOLDER } else { id };
        rest = &rest[i + id.len()..];
    }
    out + rest
}

/// Whether a protocol PDF shows the sender's number where it stands alone ([`masked`]): in its bytes or a
/// packed (zlib) stream, as text or as hex UTF-16, the way the library's print writes its text.
// ponytail: a number split over several text operators is not seen; the library writes a field in one.
pub fn shows_id(pdf: &[u8], id: &str) -> bool {
    let mut text = String::from_utf8_lossy(pdf).into_owned();
    let mut rest = pdf;
    while let Some(i) = find(rest, b"stream") {
        rest = &rest[i + 6..];
        let body = rest.strip_prefix(b"\r\n").or(rest.strip_prefix(b"\n")).unwrap_or(rest);
        let end = find(body, b"endstream").unwrap_or(body.len());
        let mut unpacked = vec![];
        if std::io::Read::read_to_end(&mut flate2::read::ZlibDecoder::new(&body[..end]), &mut unpacked).is_ok() {
            text.push('\n');
            text.push_str(&String::from_utf8_lossy(&unpacked));
        }
        rest = &body[end..];
    }
    // `<...>` of hex digits, read as UTF-16 (big endian), one line each.
    let hex: Vec<String> = text
        .split('<')
        .filter_map(|s| s.split_once('>').map(|(h, _)| h))
        .filter(|h| !h.is_empty() && h.len() % 4 == 0 && h.bytes().all(|b| b.is_ascii_hexdigit()))
        .map(|h| {
            let units: Vec<u16> = (0..h.len())
                .step_by(4)
                .map(|i| u16::from_str_radix(&h[i..i + 4], 16).unwrap_or(0))
                .collect();
            String::from_utf16_lossy(&units)
        })
        .collect();
    let all = format!("{text}\n{}", hex.join("\n"));
    masked(&all, id) != all
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

/// The protocol PDFs to keep (owner: the Mandant's protocol never shows the sender's number), base64,
/// and how many were withheld for showing it.
pub fn kept_protocols(pdfs: Vec<Vec<u8>>, id: &str) -> (Vec<String>, usize) {
    use base64::Engine as _;
    let n = pdfs.len();
    let kept: Vec<String> = pdfs
        .iter()
        .filter(|p| !shows_id(p, id))
        .map(|p| base64::engine::general_purpose::STANDARD.encode(p))
        .collect();
    let withheld = n - kept.len();
    (kept, withheld)
}

/// A certificate's time (`YYMMDDhhmmssZ` or `YYYYMMDDhhmmssZ`, UTC) as Unix seconds.
fn unix(t: &str) -> Option<i64> {
    let d = t.trim().strip_suffix('Z')?;
    if !d.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    // RFC 5280 4.1.2.5.1: two digits from 50 on are the last century.
    let d = match d.len() {
        12 => format!("{}{d}", if d < "50" { "20" } else { "19" }),
        14 => d.to_string(),
        _ => return None,
    };
    let n = |a: usize, b: usize| d[a..b].parse::<i64>().ok();
    let (y, m, day) = (n(0, 4)?, n(4, 6)?, n(6, 8)?);
    if !(1..=12).contains(&m) || !(1..=31).contains(&day) {
        return None;
    }
    // Days from the civil date (Howard Hinnant, days_from_civil).
    let (y, m) = if m <= 2 { (y - 1, m + 9) } else { (y, m - 3) };
    let (era, yoe) = (y.div_euclid(400), y.rem_euclid(400));
    let days = era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + (153 * m + 2) / 5 + day - 1 - 719_468;
    Some(days * 86_400 + n(8, 10)? * 3600 + n(10, 12)? * 60 + n(12, 14)?)
}

/// The earliest end of the certificates of a file (signing, encryption).
pub fn valid_until(properties: &str) -> Option<i64> {
    let ends = texts(properties, "GueltigBis");
    let read: Vec<i64> = ends.iter().filter_map(|t| unix(t)).collect();
    (read.len() == ends.len()).then(|| read.into_iter().min()).flatten()
}

/// Between two processes of one host: the server and its worker, which has no other clock.
#[allow(clippy::disallowed_methods)]
pub fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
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
/// signing key, no connection to the proxy. Closed; a code not listed may have left.
/// Not listed: errors of the encryption key (610201114, 610201222), which the answer needs too, and
/// "no connection to the servers" (610101278), which does not say that no earlier connection of the
/// same call delivered.
const NOT_SENT: &[i32] = &[
    610201106, 610201107, 610201111, 610201112, 610201113, 610201203, 610201205, 610201221, 610101276, 610101280,
    610101284,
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
        assert!(!id_ok("00000") && !id_ok("1234a") && id_ok("12345"));
        assert!(datenart_ok("UStVA_2026") && !datenart_ok("../x") && !datenart_ok(""));
    }

    /// Masked where it stands alone, kept inside a longer number or name (a ticket, an amount).
    #[test]
    fn a_text_never_shows_the_senders_number() {
        assert_eq!(
            masked("Hersteller-ID 12345 (12345), 12345, el12345x 912345 12345.00", "12345"),
            "Hersteller-ID 00000 (00000), 00000, el12345x 912345 00000.00"
        );
        assert_eq!(masked("1234512345 12345", "12345"), "1234512345 00000");
    }

    /// The Mandant's protocol never shows the sender's number (owner): a PDF that names it where it stands
    /// alone, as text or as the hex UTF-16 the library writes, packed or not, is not kept; one that only
    /// has the digits inside a longer number is.
    #[test]
    fn a_protocol_that_shows_the_senders_number_is_not_kept() {
        use base64::Engine as _;
        use std::io::Write;
        let packed = |content: &str| {
            let mut z = flate2::write::ZlibEncoder::new(vec![], flate2::Compression::default());
            z.write_all(content.as_bytes()).unwrap();
            let s = z.finish().unwrap();
            let mut pdf = b"%PDF-1.3\n5 0 obj\n<<\n/Length 6 0 R\n/Filter [ /FlateDecode ]\n>>\nstream\n".to_vec();
            pdf.extend(s);
            pdf.extend(b"\nendstream\nendobj\n%%EOF");
            pdf
        };
        let hex = |t: &str| t.encode_utf16().map(|u| format!("{u:04X}")).collect::<String>();
        let shown = [
            packed(&format!("BT <{}> Tj ET", hex("Hersteller-ID: 12345"))),
            packed(&format!("BT <{}> Tj ET", hex("12345").to_lowercase())),
            packed("BT (12345) Tj ET"),
            b"%PDF-1.3 (Kz09 12345) Tj".to_vec(),
        ];
        let clean = [
            packed(&format!("BT <{}> Tj <{}> Tj ET", hex("Kz81 112345"), hex("123456,00"))),
            packed("BT <0031> Tj ET"),
            b"%PDF-1.3 <</Type /Page>> (Nr 812345 x12345) Tj".to_vec(),
        ];
        for p in &shown {
            assert!(shows_id(p, "12345"), "{}", String::from_utf8_lossy(p));
        }
        for p in &clean {
            assert!(!shows_id(p, "12345"), "{}", String::from_utf8_lossy(p));
        }
        let (kept, withheld) = kept_protocols(vec![shown[0].clone(), clean[0].clone()], "12345");
        assert_eq!(
            (kept, withheld),
            (vec![base64::engine::general_purpose::STANDARD.encode(&clean[0])], 1)
        );
    }

    /// The end of a certificate file is the earlier of its two; one that cannot be read is none.
    #[test]
    fn until_when_a_certificate_is_valid() {
        let x = |s: &str, v: &str| {
            format!(
                "<E><Signaturzertifikateigenschaften><GueltigBis>{s}</GueltigBis></Signaturzertifikateigenschaften><V><GueltigBis>{v}</GueltigBis></V></E>"
            )
        };
        assert_eq!(valid_until(&x("261231235959Z", "260101000000Z")), Some(1_767_225_600));
        assert_eq!(
            valid_until(&x("20261231235959Z", "20261231235959Z")),
            Some(1_798_761_599)
        );
        assert_eq!(
            valid_until(&x("240229000000Z", "240229000000Z")),
            Some(1_709_164_800),
            "a leap day"
        );
        for bad in ["", "261331000000Z", "2612312359", "2612312359xxZ"] {
            assert_eq!(valid_until(&x(bad, "261231235959Z")), None, "{bad}");
        }
        assert_eq!(valid_until("<E/>"), None);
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
        assert_eq!(classify(610201106, "t", "", "").outcome, Outcome::Rejected, "PIN");
        for rc in [
            610101271, 610101278, 610101279, 610101283, 610101200, 610001001, 610201125, 610201114, 610201222, 1,
        ] {
            assert_eq!(classify(rc, "t", "", "").outcome, Outcome::Unknown, "{rc}");
        }
        let pl = "<r:FehlerRegelpruefung><r:FachlicheFehlerId>110085064</r:FachlicheFehlerId><r:Text>Kz83</r:Text></r:FehlerRegelpruefung>";
        assert_eq!(classify(RC_PLAUSIBILITY, "", pl, "").findings[0].code, "110085064");
    }
}
