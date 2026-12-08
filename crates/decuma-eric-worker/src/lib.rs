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
    /// The plausibility check with the print preview (EBV-9): for an Erklärung the
    /// Freizeichnungsdokument as it will be sent, marked as preview; no certificate, no network.
    Preview {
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
    /// The Belegabruf (ElsterVaStDaten): the Belege the tax administration holds for `idnr` and
    /// `year`, asked with the certificate, fetched and decoded; nothing is filed.
    Fetch {
        mode: Mode,
        /// Unix seconds, as for [`Request::Send`].
        not_after: u64,
        /// The IdNr of the person the Belege belong to.
        idnr: String,
        year: i32,
        /// The person who asks (DatenLieferant).
        name: String,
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
    /// Of a [`Request::Fetch`]: each Beleg as decoded (its XML).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub documents: Vec<String>,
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
            documents: vec![],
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

/// The Datenart of the Belegabruf as the library takes it (Datenartversionmatrix.ods of ERiC 45.2.6.0:
/// ElsterDatenabholung, ElsterVaStDaten, version 32).
pub const VAST: &str = "ElsterVaStDaten_32";
/// At most this many Nutzdatenblöcke in one request (SSb ElsterDatenabholung V32.0.2, 7.3).
pub const VAST_BLOCKS: usize = 100;

/// A data set of the Belegabruf (SSb ElsterDatenabholung V32.0.2, 5.1 to 7.3; ERiC-Entwicklerhandbuch
/// 45.2.6.0, 9.2.4.2): without `ids` the Anfrage for the list of Belege, with them the Abholung, one
/// Nutzdatenblock per id. The placeholder stands for the sender's number.
pub fn vast_request(mode: Mode, idnr: &str, year: i32, name: &str, ids: &[String]) -> Result<String, &'static str> {
    let token = |s: &str| !s.is_empty() && s.len() <= 64 && s.bytes().all(|b| b.is_ascii_alphanumeric());
    if idnr.len() != 11 || !idnr.bytes().all(|b| b.is_ascii_digit()) {
        return Err("the IdNr is eleven digits");
    }
    if !(2000..=2999).contains(&year) || ids.len() > VAST_BLOCKS || !ids.iter().all(|i| token(i)) {
        return Err("the year or an id of the Belegabruf is not plain");
    }
    let name: String = name
        .chars()
        .filter(|c| !c.is_control())
        .take(256)
        .collect::<String>()
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    let name = if name.trim().is_empty() { "-".to_string() } else { name };
    let marker = match mode {
        Mode::Test => format!("<Testmerker>{TESTMERKER}</Testmerker>"),
        Mode::Live => String::new(),
    };
    let block = |n: usize, body: String| {
        format!(
            r#"<Nutzdatenblock><NutzdatenHeader version="11"><NutzdatenTicket>{n}</NutzdatenTicket><Empfaenger id="L">CS</Empfaenger><DatenLieferant>{name}</DatenLieferant></NutzdatenHeader><Nutzdaten><Datenabholung xmlns="http://finkonsens.de/elster/elsterdatenabholung/v3" version="32">{body}</Datenabholung></Nutzdaten></Nutzdatenblock>"#
        )
    };
    let blocks: String = if ids.is_empty() {
        block(1, format!(r#"<Anfrage idnr="{idnr}" veranlagungsjahr="{year}"/>"#))
    } else {
        ids.iter()
            .enumerate()
            .map(|(n, id)| {
                block(
                    n + 1,
                    format!(r#"<Abholung id="{id}" idnr="{idnr}" veranlagungsjahr="{year}"/>"#),
                )
            })
            .collect()
    };
    Ok(format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><Elster xmlns="http://www.elster.de/elsterxml/schema/v11"><TransferHeader version="11"><Verfahren>ElsterDatenabholung</Verfahren><DatenArt>ElsterVaStDaten</DatenArt><Vorgang>send-Auth</Vorgang>{marker}<HerstellerID>{PLACEHOLDER}</HerstellerID><DatenLieferant>{name}</DatenLieferant><Datei><Verschluesselung>CMSEncryptedData</Verschluesselung><Kompression>GZIP</Kompression><TransportSchluessel/></Datei></TransferHeader><DatenTeil>{blocks}</DatenTeil></Elster>"#
    ))
}

/// The value of each attribute `attr` of the elements `name` (`<Id id=".."/>`, any prefix).
pub fn attributes(xml: &str, name: &str, attr: &str) -> Vec<String> {
    let mut out = vec![];
    let mut rest = xml;
    while let Some(i) = rest.find('<') {
        rest = &rest[i + 1..];
        let Some(e) = rest.find('>') else { break };
        let tag = &rest[..e];
        let local = tag.split_whitespace().next().unwrap_or_default();
        if local.rsplit(':').next() == Some(name)
            && let Some(v) = tag
                .split_once(&format!(" {attr}=\""))
                .and_then(|(_, r)| r.split_once('"'))
        {
            out.push(v.0.to_string());
        }
    }
    out
}

/// The errors of a server answer of the Belegabruf: every `Rueckgabe` with a code other than 0.
pub fn vast_errors(server: &str) -> Vec<Finding> {
    blocks(server, "Rueckgabe")
        .into_iter()
        .filter_map(|b| {
            let code = texts(b, "Code").into_iter().next().unwrap_or_default();
            (!code.is_empty() && code != "0").then(|| Finding {
                code,
                text: texts(b, "Text").into_iter().next().unwrap_or_default(),
            })
        })
        .collect()
}

/// The Datenpakete of an Abholung answer, base64 without the line breaks.
pub fn datenpakete(server: &str) -> Vec<String> {
    texts(server, "Datenpaket")
        .into_iter()
        .map(|p| p.split_whitespace().collect())
        .collect()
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

/// How often a protocol PDF shows the sender's number: per stream, the digits of everything its
/// text-showing operators show (Tj, TJ, ', ", in order, whatever the string form or the characters around
/// them) are one digit stream, and the number is counted in it, also across operators. None when a
/// stream has a filter other than FlateDecode alone, or does not unpack: it is then withheld.
// ponytail: digits of neighbouring fields can meet by chance and withhold a clean protocol; the notice and
// the Transferticket stand in for it, never the reverse.
pub fn id_count(pdf: &[u8], id: &str) -> Option<usize> {
    let mut count = 0;
    let mut at = 0;
    while let Some(i) = find(&pdf[at..], b"stream") {
        let start = at + i;
        at = start + 6;
        let rest = &pdf[at..];
        let Some(body) = rest.strip_prefix(b"\r\n").or(rest.strip_prefix(b"\n")) else {
            continue;
        };
        if pdf[..start].ends_with(b"end") {
            continue;
        }
        let end = find(body, b"endstream")?;
        let head = &pdf[pdf[..start].windows(3).rposition(|w| w == b"obj").unwrap_or(0)..start];
        let content = match filters(head).as_slice() {
            [] => body[..end].to_vec(),
            [f] if f == "FlateDecode" => {
                let mut z = flate2::Decompress::new(true);
                let mut out = Vec::with_capacity(end * 4);
                loop {
                    let before = z.total_in() as usize;
                    match z.decompress_vec(&body[before..end], &mut out, flate2::FlushDecompress::Finish) {
                        Ok(flate2::Status::StreamEnd) => break,
                        Ok(_) if out.len() == out.capacity() => out.reserve(out.capacity().max(4096)),
                        _ => return None,
                    }
                }
                out
            }
            _ => return None,
        };
        count += overlapping(&shown_digits(&content), id);
        at = pdf.len() - body.len() + end + 9;
    }
    Some(count)
}

/// How often the data set's values hold the number, on the same basis: the digits of its text, tags left
/// out (so often the print may show it as the Mandant's own data: a PLZ, a Steuernummer).
pub fn allowed_count(xml: &str, id: &str) -> usize {
    let mut digits = String::new();
    let mut in_tag = false;
    for c in xml.chars() {
        match c {
            '<' => in_tag = true,
            '>' => in_tag = false,
            d if !in_tag && d.is_ascii_digit() => digits.push(d),
            _ => {}
        }
    }
    overlapping(&digits, id)
}

/// The protocol PDFs to keep, base64, and how many were withheld: one that shows the sender's number more
/// often than the data set holds it, or cannot be read.
pub fn kept_protocols(pdfs: Vec<Vec<u8>>, id: &str, allowed: usize) -> (Vec<String>, usize) {
    use base64::Engine as _;
    let n = pdfs.len();
    let kept: Vec<String> = pdfs
        .iter()
        .filter(|p| id_count(p, id).is_some_and(|c| c <= allowed))
        .map(|p| base64::engine::general_purpose::STANDARD.encode(p))
        .collect();
    let withheld = n - kept.len();
    (kept, withheld)
}

fn overlapping(digits: &str, id: &str) -> usize {
    (0..digits.len().saturating_sub(id.len() - 1))
        .filter(|&k| digits[k..].starts_with(id))
        .count()
}

/// The names of the filters in a stream's dictionary (`/Filter /X` or `/Filter [ /X /Y ]`).
fn filters(head: &[u8]) -> Vec<String> {
    let Some(i) = find(head, b"/Filter") else { return vec![] };
    let t = String::from_utf8_lossy(&head[i + 7..]).into_owned();
    let t = t.trim_start();
    let list = match t.strip_prefix('[') {
        Some(r) => r.split(']').next().unwrap_or_default().to_string(),
        None => t.split_whitespace().next().unwrap_or_default().to_string(),
    };
    list.split('/')
        .map(|n| n.trim().trim_end_matches(['>', '\n', '\r']).to_string())
        .filter(|n| !n.is_empty())
        .collect()
}

/// The digits a content stream shows: the strings of each text-showing operator in order, joined.
fn shown_digits(c: &[u8]) -> String {
    let regular = |b: u8| !b.is_ascii_whitespace() && !b"()<>[]{}/%".contains(&b);
    let (mut out, mut pending, mut i) = (Vec::<u8>::new(), Vec::<u8>::new(), 0);
    while i < c.len() {
        match c[i] {
            b if b.is_ascii_whitespace() => i += 1,
            b'%' => i = c[i..].iter().position(|&b| b == b'\n').map_or(c.len(), |e| i + e),
            b'(' => {
                let (next, s) = literal(c, i + 1);
                pending.extend(s);
                i = next;
            }
            b'<' if c.get(i + 1) == Some(&b'<') => i += 2,
            b'<' => {
                let end = c[i..].iter().position(|&b| b == b'>').map_or(c.len(), |e| i + e);
                let mut h: Vec<u8> = c[i + 1..end].iter().copied().filter(u8::is_ascii_hexdigit).collect();
                if !h.len().is_multiple_of(2) {
                    h.push(b'0');
                }
                pending.extend(
                    h.chunks(2)
                        .filter_map(|p| u8::from_str_radix(std::str::from_utf8(p).ok()?, 16).ok()),
                );
                i = end + 1;
            }
            b'/' => {
                i += 1;
                while i < c.len() && regular(c[i]) {
                    i += 1;
                }
            }
            b if regular(b) => {
                let from = i;
                while i < c.len() && regular(c[i]) {
                    i += 1;
                }
                let token = &c[from..i];
                if token.iter().all(|b| b.is_ascii_digit() || b"+-.".contains(b)) {
                    continue;
                }
                if [&b"Tj"[..], b"TJ", b"'", b"\""].contains(&token) {
                    out.append(&mut pending);
                }
                pending.clear();
            }
            _ => i += 1,
        }
    }
    out.iter().filter(|b| b.is_ascii_digit()).map(|&b| b as char).collect()
}

/// A literal string from after its `(` to its `)`: its bytes and where it ends.
fn literal(c: &[u8], mut i: usize) -> (usize, Vec<u8>) {
    let (mut out, mut level) = (Vec::new(), 1);
    while i < c.len() {
        match c[i] {
            b'\\' if i + 1 < c.len() => {
                let n = c[i + 1..]
                    .iter()
                    .take(3)
                    .take_while(|b| (b'0'..=b'7').contains(b))
                    .count();
                if n == 0 {
                    out.push(c[i + 1]);
                    i += 2;
                } else {
                    let v = c[i + 1..i + 1 + n]
                        .iter()
                        .fold(0u32, |v, d| v * 8 + u32::from(d - b'0'));
                    out.push(v as u8);
                    i += 1 + n;
                }
                continue;
            }
            b'(' => level += 1,
            b')' => {
                level -= 1;
                if level == 0 {
                    return (i + 1, out);
                }
            }
            _ => {}
        }
        out.push(c[i]);
        i += 1;
    }
    (i, out)
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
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

    /// The Belegabruf: Anfrage and Abholung pass the rules of a sending, the answers are read as the
    /// examples of the SSb ElsterDatenabholung V32.0.2 (4_b, 5_b2) show them.
    #[test]
    fn the_belegabruf_asks_fetches_and_reads_the_answer() {
        let idnr = "0".repeat(10) + "1";
        let ask = vast_request(Mode::Test, &idnr, 2025, "Erika <Muster>", &[]).unwrap();
        assert!(sendable(&ask, Mode::Test, Mode::Test).is_ok());
        assert!(ask.contains(&format!(r#"<Anfrage idnr="{idnr}" veranlagungsjahr="2025"/>"#)));
        assert!(ask.contains("<DatenLieferant>Erika &lt;Muster&gt;</DatenLieferant>"));
        let live = vast_request(Mode::Live, &idnr, 2025, "E", &["a1".into(), "b2".into()]).unwrap();
        assert!(sendable(&live, Mode::Live, Mode::Live).is_ok());
        assert_eq!(live.matches("<Nutzdatenblock>").count(), 2);
        assert!(live.contains("<NutzdatenTicket>2</NutzdatenTicket>"));
        assert!(vast_request(Mode::Test, "123", 2025, "E", &[]).is_err());
        assert!(vast_request(Mode::Test, &idnr, 2025, "E", &["a\"/><x".into()]).is_err());
        let answer = r#"<Elster><TransferHeader><RC><Rueckgabe><Code>0</Code><Text/></Rueckgabe></RC></TransferHeader><Nutzdaten><Datenabholung version="32"><Anfrage><Id id="vb3" groesse="1500" belegart="VaSt_LStB" schemaversion="202501"/><Id id="vb2" belegart="VaSt_RBM"/></Anfrage><Abholung id="vb3"><Datenpaket>MIAG
            CSqG</Datenpaket></Abholung></Datenabholung></Nutzdaten></Elster>"#;
        assert_eq!(attributes(answer, "Id", "id"), ["vb3", "vb2"]);
        assert_eq!(attributes(answer, "Id", "belegart"), ["VaSt_LStB", "VaSt_RBM"]);
        assert!(vast_errors(answer).is_empty());
        assert_eq!(datenpakete(answer), ["MIAGCSqG"]);
        let refused = answer.replacen("<Code>0</Code><Text/>", "<Code>571003</Code><Text>Kein Recht</Text>", 1);
        assert_eq!(vast_errors(&refused)[0].code, "571003");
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

    /// The Mandant's protocol never shows the sender's number (owner): the digits of everything a page
    /// shows (each text-showing operator in order, whatever the string form or the characters around
    /// them) are one stream, searched also across operators. A filter that cannot be read withholds.
    #[test]
    fn the_senders_number_is_found_wherever_the_protocol_writes_it() {
        let hex = |t: &str| t.encode_utf16().map(|u| format!("{u:04X}")).collect::<String>();
        let first = packed(&format!("BT <{}> Tj ET", hex("Seite 1 von 2")));
        let id_later = pdf(&[first.clone(), packed(&format!("BT <{}> Tj ET", hex("Kz09 12345")))]);
        assert_eq!(id_count(&id_later, "12345"), Some(1), "in the second stream");
        for (case, content) in [
            ("utf-16 hex", format!("BT <{}> Tj ET", hex("12345").to_lowercase())),
            ("utf-16 with the euro sign", format!("BT <{}> Tj ET", hex("€ 12345"))),
            ("utf-16 with an en dash", format!("BT <{}> Tj ET", hex("Nr. 123–45"))),
            ("single-byte hex", "BT <3132333435> Tj ET".into()),
            ("octal literal", r"BT (\061\062\063\064\065) Tj ET".into()),
            ("kerned TJ", "BT [(12) -20 (3) 15 <00340035>] TJ ET".into()),
            ("separate Tj", "BT (Nr 12) Tj 10 0 Td (345) Tj ET".into()),
            ("next-line operator", "BT (123) Tj (45) ' ET".into()),
        ] {
            assert_eq!(id_count(&pdf(&[packed(&content)]), "12345"), Some(1), "{case}");
        }
        let operands = "BT 12345 0 Td (Seite) Tj 1 0 0 1 12345 0 Tm ET";
        assert_eq!(
            id_count(&pdf(&[packed(operands)]), "12345"),
            Some(0),
            "positions are no text"
        );
        let mut broken = pdf(std::slice::from_ref(&first));
        broken.extend(b"6 0 obj\n<< /Filter /FlateDecode >>\nstream\nnot zlib at all\nendstream\nendobj\n");
        assert_eq!(id_count(&broken, "12345"), None, "unreadable: fail closed");
        for filter in ["/ASCII85Decode", "/LZWDecode", "[ /ASCII85Decode /FlateDecode ]"] {
            let mut p = pdf(std::slice::from_ref(&first));
            p.extend(format!("6 0 obj\n<< /Filter {filter} >>\nstream\nabc\nendstream\nendobj\n").as_bytes());
            assert_eq!(id_count(&p, "12345"), None, "{filter}: fail closed");
        }
    }

    /// Withheld only when the protocol shows the number more often than the released data set holds it
    /// (a PLZ or a group of the Steuernummer equal to it is the Mandant's own data).
    #[test]
    fn a_protocol_is_withheld_only_for_an_unexplained_number() {
        use base64::Engine as _;
        let hex = |t: &str| t.encode_utf16().map(|u| format!("{u:04X}")).collect::<String>();
        let plz = pdf(&[packed(&format!(
            "BT <{}> Tj <{}> Tj ET",
            hex("12345 Musterstadt"),
            hex("12345 Musterstadt")
        ))]);
        let xml = "<PLZ>12345</PLZ><Unternehmer><PLZ>12345</PLZ></Unternehmer><HerstellerID>00000</HerstellerID>";
        assert_eq!(allowed_count(xml, "12345"), 2);
        assert_eq!(
            allowed_count("<Kz12>3</Kz12><Betrag>45</Betrag>", "12345"),
            0,
            "digits of values only, never of tags"
        );
        let (kept, withheld) = kept_protocols(vec![plz.clone()], "12345", allowed_count(xml, "12345"));
        assert_eq!(
            (kept, withheld),
            (vec![base64::engine::general_purpose::STANDARD.encode(&plz)], 0)
        );
        let (kept, withheld) = kept_protocols(vec![plz], "12345", 1);
        assert_eq!((kept.len(), withheld), (0, 1), "once more than the data set");
    }

    fn packed(content: &str) -> Vec<u8> {
        use std::io::Write;
        let mut z = flate2::write::ZlibEncoder::new(vec![], flate2::Compression::default());
        z.write_all(content.as_bytes()).unwrap();
        z.finish().unwrap()
    }

    /// A PDF of these packed streams, each its own object, as the library's print library writes them.
    fn pdf(streams: &[Vec<u8>]) -> Vec<u8> {
        let mut p = b"%PDF-1.3\n".to_vec();
        for (n, s) in streams.iter().enumerate() {
            p.extend(
                format!(
                    "{} 0 obj\n<<\n/Length {}\n/Filter [ /FlateDecode ]\n>>\nstream\n",
                    n + 5,
                    s.len()
                )
                .as_bytes(),
            );
            p.extend(s);
            p.extend(b"\nendstream\nendobj\n");
        }
        p.extend(b"%%EOF");
        p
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
