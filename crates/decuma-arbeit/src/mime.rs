//! A strict reader for the small part of MIME (RFC 2045, 2046, 5322) the e-mail receiver needs:
//! headers, nested multipart, base64 and quoted-printable. The message is untrusted data:
//! nothing is rendered, executed or fetched; depth and number of parts are limited.

use base64::Engine;

const MAX_TIEFE: usize = 5;
const MAX_TEILE: usize = 50;

#[derive(Debug, Default)]
pub struct Nachricht {
    pub message_id: Option<String>,
    pub betreff: Option<String>,
    pub von: Option<String>,
    /// Leaves that are not text: (media type, file name, content).
    pub anhaenge: Vec<(String, Option<String>, Vec<u8>)>,
    /// The text of the text parts, for the detection of links only.
    pub text: String,
    /// The values of the `Authentication-Results` headers (RFC 8601).
    pub authentisierung: Vec<String>,
}

fn trennen(raw: &[u8]) -> (&[u8], &[u8]) {
    for (i, w) in raw.windows(4).enumerate() {
        if w == b"\r\n\r\n" {
            return (&raw[..i], &raw[i + 4..]);
        }
    }
    for (i, w) in raw.windows(2).enumerate() {
        if w == b"\n\n" {
            return (&raw[..i], &raw[i + 2..]);
        }
    }
    (raw, &[])
}

/// Header fields with folded lines joined; names lower-case.
fn kopf(h: &[u8]) -> Vec<(String, String)> {
    let text = String::from_utf8_lossy(h);
    let mut out: Vec<(String, String)> = vec![];
    for line in text.lines() {
        if line.starts_with([' ', '\t']) {
            if let Some(last) = out.last_mut() {
                last.1.push(' ');
                last.1.push_str(line.trim());
            }
        } else if let Some((k, v)) = line.split_once(':') {
            out.push((k.trim().to_ascii_lowercase(), v.trim().to_string()));
        }
    }
    out
}

fn feld<'a>(h: &'a [(String, String)], name: &str) -> Option<&'a str> {
    h.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
}

/// A parameter of a structured header (`boundary`, `name`, `filename`).
fn parameter(v: &str, name: &str) -> Option<String> {
    v.split(';').skip(1).find_map(|p| {
        let (k, x) = p.split_once('=')?;
        (k.trim().eq_ignore_ascii_case(name)).then(|| x.trim().trim_matches('"').to_string())
    })
}

fn dekodieren(cte: &str, body: &[u8]) -> Vec<u8> {
    match cte.trim().to_ascii_lowercase().as_str() {
        "base64" => {
            let s: Vec<u8> = body.iter().copied().filter(|b| !b.is_ascii_whitespace()).collect();
            base64::engine::general_purpose::STANDARD.decode(&s).unwrap_or_default()
        }
        "quoted-printable" => quoted_printable::decode(body, quoted_printable::ParseMode::Robust).unwrap_or_default(),
        _ => body.to_vec(),
    }
}

fn teile<'a>(body: &'a [u8], boundary: &str) -> Vec<&'a [u8]> {
    let marke = format!("--{boundary}");
    let m = marke.as_bytes();
    let mut starts = vec![];
    let mut i = 0;
    while i + m.len() <= body.len() {
        let zeilenanfang = i == 0 || body[i - 1] == b'\n';
        if zeilenanfang && &body[i..i + m.len()] == m {
            starts.push(i);
            i += m.len();
        } else {
            i += 1;
        }
    }
    let mut out = vec![];
    for w in starts.windows(2) {
        let mut s = w[0] + m.len();
        // The rest of the boundary line.
        while s < w[1] && body[s] != b'\n' {
            s += 1;
        }
        let mut e = w[1];
        while e > s && (body[e - 1] == b'\n' || body[e - 1] == b'\r') {
            e -= 1;
        }
        out.push(&body[(s + 1).min(e)..e]);
    }
    out
}

fn lesen(raw: &[u8], tiefe: usize, n: &mut Nachricht) {
    if tiefe > MAX_TIEFE || n.anhaenge.len() >= MAX_TEILE {
        return;
    }
    let (h, body) = trennen(raw);
    let h = kopf(h);
    let ct = feld(&h, "content-type").unwrap_or("text/plain").to_string();
    let typ = ct.split(';').next().unwrap_or_default().trim().to_ascii_lowercase();
    if typ.starts_with("multipart/") {
        if let Some(b) = parameter(&ct, "boundary") {
            for t in teile(body, &b).into_iter().take(MAX_TEILE) {
                lesen(t, tiefe + 1, n);
            }
        }
        return;
    }
    let inhalt = dekodieren(feld(&h, "content-transfer-encoding").unwrap_or(""), body);
    let disposition = feld(&h, "content-disposition").unwrap_or("");
    let name = parameter(disposition, "filename").or_else(|| parameter(&ct, "name"));
    if typ.starts_with("text/") && name.is_none() && !disposition.to_ascii_lowercase().starts_with("attachment") {
        n.text.push_str(&String::from_utf8_lossy(&inhalt));
        n.text.push('\n');
    } else {
        n.anhaenge.push((typ, name, inhalt));
    }
}

pub fn parse(raw: &[u8]) -> Nachricht {
    let (h, _) = trennen(raw);
    let h = kopf(h);
    let mut n = Nachricht {
        message_id: feld(&h, "message-id").map(|m| m.trim_matches(|c| c == '<' || c == '>').to_string()),
        betreff: feld(&h, "subject").map(str::to_string),
        von: feld(&h, "from").map(str::to_string),
        authentisierung: h
            .iter()
            .filter(|(k, _)| k == "authentication-results")
            .map(|(_, v)| v.clone())
            .collect(),
        ..Default::default()
    };
    lesen(raw, 0, &mut n);
    n
}

/// Whether a header of the trusted relay `authserv` (RFC 8601) reports `dmarc=pass`: the
/// sender's domain is authenticated by SPF or DKIM in alignment. Without a trusted relay no mail
/// counts as authenticated, since the receiver itself checks neither.
pub fn authentisiert(n: &Nachricht, authserv: Option<&str>) -> bool {
    let Some(id) = authserv else { return false };
    n.authentisierung.iter().any(|v| {
        let mut teile = v.split(';');
        let server = teile
            .next()
            .unwrap_or_default()
            .split_whitespace()
            .next()
            .unwrap_or_default();
        server.eq_ignore_ascii_case(id) && teile.any(|t| t.trim().to_ascii_lowercase().starts_with("dmarc=pass"))
    })
}

/// Whether the text names a web address (detected as text only, never fetched).
pub fn hat_link(text: &str) -> bool {
    let t = text.to_ascii_lowercase();
    t.contains("https://") || t.contains("http://")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_nested_attachments_and_text() {
        let raw = b"Message-ID: <a@muster.example>\r\nSubject: Rechnung\r\nContent-Type: multipart/mixed; boundary=\"x\"\r\n\r\n--x\r\nContent-Type: multipart/alternative; boundary=y\r\n\r\n--y\r\nContent-Type: text/plain\r\nContent-Transfer-Encoding: quoted-printable\r\n\r\nSiehe https://muster.example/r=\r\n1\r\n--y--\r\n--x\r\nContent-Type: application/pdf; name=\"r.pdf\"\r\nContent-Transfer-Encoding: base64\r\n\r\nJVBERi0x\r\nLjQ=\r\n--x--\r\n"; // leakguard: allow (synthetic)
        let n = parse(raw);
        assert_eq!(n.message_id.as_deref(), Some("a@muster.example")); // leakguard: allow (synthetic)
        assert_eq!(n.anhaenge.len(), 1);
        assert_eq!(n.anhaenge[0].0, "application/pdf");
        assert_eq!(n.anhaenge[0].2, b"%PDF-1.4");
        assert!(hat_link(&n.text), "{}", n.text);
        assert!(
            !authentisiert(&n, Some("mx.muster.example")),
            "no Authentication-Results"
        );
        let signiert =
            parse(b"Authentication-Results: mx.muster.example; spf=pass; dkim=pass; dmarc=pass\r\nFrom: a\r\n\r\nx");
        assert!(authentisiert(&signiert, Some("mx.muster.example")));
        assert!(
            !authentisiert(&signiert, Some("anderer.relay")),
            "only the trusted relay"
        );
        assert!(!authentisiert(&signiert, None));
    }
}
