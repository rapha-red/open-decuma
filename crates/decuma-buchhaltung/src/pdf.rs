//! A minimal PDF writer for the one template of Rechnung and Mahnung: A4 pages of text in the
//! standard fonts Helvetica and Helvetica-Bold (WinAnsiEncoding, no font embedded), thin lines and
//! one optional logo (JPEG as is, PNG through the PNG predictor of FlateDecode). The output holds
//! no time and no random id, so the same document gives the same bytes (ADR 0029).
// ponytail: plain PDF only; the ZUGFeRD and XRechnung files wait for the technical kb document.

/// A logo as the PDF embeds it.
#[derive(Clone)]
pub struct Bild {
    pub breite: u32,
    pub hoehe: u32,
    /// `/DCTDecode` for JPEG; `/FlateDecode` with the PNG predictor for PNG.
    filter: String,
    farben: u8,
    daten: Vec<u8>,
}

/// Reads the size of a JPEG or a PNG (8 bit, RGB or grey, no alpha, not interlaced); None for
/// anything else.
pub fn bild(bytes: &[u8]) -> Option<Bild> {
    if bytes.starts_with(&[0xFF, 0xD8]) {
        let mut i = 2;
        while i + 9 < bytes.len() {
            if bytes[i] != 0xFF {
                return None;
            }
            let m = bytes[i + 1];
            let len = u16::from_be_bytes([bytes[i + 2], bytes[i + 3]]) as usize;
            if matches!(m, 0xC0..=0xC3) {
                let hoehe = u16::from_be_bytes([bytes[i + 5], bytes[i + 6]]) as u32;
                let breite = u16::from_be_bytes([bytes[i + 7], bytes[i + 8]]) as u32;
                let farben = bytes[i + 9];
                return (farben == 1 || farben == 3).then(|| Bild {
                    breite,
                    hoehe,
                    filter: "/DCTDecode".into(),
                    farben,
                    daten: bytes.to_vec(),
                });
            }
            i += 2 + len;
        }
        return None;
    }
    if !bytes.starts_with(b"\x89PNG\r\n\x1a\n") || bytes.len() < 33 {
        return None;
    }
    let breite = u32::from_be_bytes(bytes[16..20].try_into().ok()?);
    let hoehe = u32::from_be_bytes(bytes[20..24].try_into().ok()?);
    let (tiefe, typ, interlace) = (bytes[24], bytes[25], bytes[28]);
    let farben = match typ {
        0 => 1,
        2 => 3,
        _ => return None,
    };
    if tiefe != 8 || interlace != 0 {
        return None;
    }
    let mut daten = Vec::new();
    let mut i = 8;
    while i + 8 <= bytes.len() {
        let len = u32::from_be_bytes(bytes[i..i + 4].try_into().ok()?) as usize;
        let art = &bytes[i + 4..i + 8];
        let inhalt = bytes.get(i + 8..i + 8 + len)?;
        if art == b"IDAT" {
            daten.extend_from_slice(inhalt);
        }
        i += 12 + len;
    }
    Some(Bild {
        breite,
        hoehe,
        filter: format!(
            "/FlateDecode /DecodeParms << /Predictor 15 /Colors {farben} /BitsPerComponent 8 /Columns {breite} >>"
        ),
        farben,
        daten,
    })
}

pub const BREITE: f32 = 595.0;
pub const HOEHE: f32 = 842.0;
pub const RAND: f32 = 56.0;

/// Width of a character in Helvetica (thousandths of the size): exact for digits and the signs of
/// amounts, an average for letters (only the alignment of amounts depends on it).
fn zeichenbreite(c: char, fett: bool) -> f32 {
    match c {
        '0'..='9' | '€' => 556.0,
        '.' | ',' | ' ' => 278.0,
        '-' => 333.0,
        '%' => 889.0,
        'i' | 'l' | 'j' | 'I' | '\'' => 222.0,
        'm' | 'w' | 'M' | 'W' => 833.0,
        _ if fett => 611.0,
        _ => 556.0,
    }
}

pub fn breite(s: &str, groesse: f32, fett: bool) -> f32 {
    s.chars().map(|c| zeichenbreite(c, fett)).sum::<f32>() * groesse / 1000.0
}

/// The text in WinAnsiEncoding as a PDF string literal.
fn literal(s: &str) -> String {
    let mut out = String::from("(");
    for c in s.chars() {
        let b: u8 = match c {
            '€' => 0x80,
            '‚' => 0x82,
            '„' => 0x84,
            '‘' => 0x91,
            '’' => 0x92,
            '“' => 0x93,
            '”' => 0x94,
            '•' => 0x95,
            '–' => 0x96,
            c if (c as u32) < 256 && !(0x80..0xA0).contains(&(c as u32)) => c as u32 as u8,
            _ => b'?',
        };
        match b {
            b'(' | b')' | b'\\' => {
                out.push('\\');
                out.push(b as char);
            }
            0x20..=0x7E => out.push(b as char),
            _ => out.push_str(&format!("\\{b:03o}")),
        }
    }
    out.push(')');
    out
}

/// Breaks a text into lines of at most `max` points.
pub fn umbrechen(s: &str, groesse: f32, fett: bool, max: f32) -> Vec<String> {
    let mut zeilen = Vec::new();
    for absatz in s.split('\n') {
        let mut zeile = String::new();
        for wort in absatz.split(' ') {
            let probe = if zeile.is_empty() {
                wort.to_string()
            } else {
                format!("{zeile} {wort}")
            };
            if breite(&probe, groesse, fett) > max && !zeile.is_empty() {
                zeilen.push(std::mem::take(&mut zeile));
                zeile = wort.to_string();
            } else {
                zeile = probe;
            }
        }
        zeilen.push(zeile);
    }
    zeilen
}

/// A document under construction: pages of drawing operations, a cursor `y` from the top.
pub struct Dokument {
    seiten: Vec<String>,
    pub y: f32,
    bild: Option<Bild>,
    fuss: Vec<String>,
}

impl Dokument {
    pub fn neu(bild: Option<Bild>, fuss: Vec<String>) -> Self {
        Self {
            seiten: vec![String::new()],
            y: HOEHE - RAND,
            bild,
            fuss,
        }
    }
    fn ops(&mut self) -> &mut String {
        self.seiten.last_mut().expect("a page")
    }
    /// Text at `x`, the baseline `y` points from the top of the page.
    pub fn text(&mut self, x: f32, y: f32, groesse: f32, fett: bool, s: &str) {
        let f = if fett { "F2" } else { "F1" };
        let op = format!("BT /{f} {groesse} Tf {x:.2} {:.2} Td {} Tj ET\n", HOEHE - y, literal(s));
        self.ops().push_str(&op);
    }
    /// Text that ends at `x`.
    pub fn rechts(&mut self, x: f32, y: f32, groesse: f32, fett: bool, s: &str) {
        self.text(x - breite(s, groesse, fett), y, groesse, fett, s);
    }
    pub fn linie(&mut self, x1: f32, x2: f32, y: f32) {
        let op = format!("0.5 w {x1:.2} {:.2} m {x2:.2} {:.2} l S\n", HOEHE - y, HOEHE - y);
        self.ops().push_str(&op);
    }
    /// The logo with its top left corner at (x, y), scaled into the box.
    pub fn logo(&mut self, x: f32, y: f32, max_b: f32, max_h: f32) -> bool {
        let Some(b) = &self.bild else { return false };
        let f = (max_b / b.breite as f32).min(max_h / b.hoehe as f32);
        let (w, h) = (b.breite as f32 * f, b.hoehe as f32 * f);
        let op = format!("q {w:.2} 0 0 {h:.2} {x:.2} {:.2} cm /Im1 Do Q\n", HOEHE - y - h);
        self.ops().push_str(&op);
        true
    }
    /// Moves the cursor down; starts a new page when less than `platz` remains.
    pub fn weiter(&mut self, dy: f32, platz: f32) {
        self.y += dy;
        if self.y > HOEHE - RAND - platz {
            self.seiten.push(String::new());
            self.y = RAND + 20.0;
        }
    }
    /// The PDF file.
    pub fn fertig(mut self) -> Vec<u8> {
        let n = self.seiten.len();
        let fuss = std::mem::take(&mut self.fuss);
        for (i, seite) in self.seiten.iter_mut().enumerate() {
            let mut op = String::new();
            for (k, z) in fuss.iter().enumerate() {
                op += &format!(
                    "BT /F1 7 Tf {RAND:.2} {:.2} Td {} Tj ET\n",
                    30.0 + 9.0 * (fuss.len() - 1 - k) as f32,
                    literal(z)
                );
            }
            if n > 1 {
                let s = format!("Seite {} von {n}", i + 1);
                op += &format!(
                    "BT /F1 7 Tf {:.2} 30.00 Td {} Tj ET\n",
                    BREITE - RAND - breite(&s, 7.0, false),
                    literal(&s)
                );
            }
            seite.push_str(&op);
        }
        // Objects: 1 catalog, 2 pages, 3 and 4 fonts, 5 the image (or null), 6 unused, then per
        // page its content (7 + 2i) and the page (8 + 2i).
        let mut objekte: Vec<Vec<u8>> = Vec::new();
        let kinder: Vec<String> = (0..n).map(|i| format!("{} 0 R", 8 + 2 * i)).collect();
        objekte.push(b"<< /Type /Catalog /Pages 2 0 R >>".to_vec());
        objekte.push(format!("<< /Type /Pages /Kids [{}] /Count {n} >>", kinder.join(" ")).into_bytes());
        for f in ["Helvetica", "Helvetica-Bold"] {
            objekte.push(
                format!("<< /Type /Font /Subtype /Type1 /BaseFont /{f} /Encoding /WinAnsiEncoding >>").into_bytes(),
            );
        }
        match &self.bild {
            Some(b) => {
                let mut o = format!(
                    "<< /Type /XObject /Subtype /Image /Width {} /Height {} /ColorSpace /{} /BitsPerComponent 8 /Filter {} /Length {} >>\nstream\n",
                    b.breite,
                    b.hoehe,
                    if b.farben == 1 { "DeviceGray" } else { "DeviceRGB" },
                    b.filter,
                    b.daten.len()
                )
                .into_bytes();
                o.extend_from_slice(&b.daten);
                o.extend_from_slice(b"\nendstream");
                objekte.push(o);
            }
            None => objekte.push(b"null".to_vec()),
        }
        objekte.push(b"null".to_vec());
        let xobj = if self.bild.is_some() {
            " /XObject << /Im1 5 0 R >>"
        } else {
            ""
        };
        for (i, s) in self.seiten.iter().enumerate() {
            let mut o = format!("<< /Length {} >>\nstream\n", s.len()).into_bytes();
            o.extend_from_slice(s.as_bytes());
            o.extend_from_slice(b"endstream");
            objekte.push(o);
            objekte.push(
                format!(
                    "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {BREITE} {HOEHE}] /Contents {} 0 R /Resources << /Font << /F1 3 0 R /F2 4 0 R >>{xobj} >> >>",
                    7 + 2 * i
                )
                .into_bytes(),
            );
        }
        let mut out = b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n".to_vec();
        let mut lagen = Vec::new();
        for (i, o) in objekte.iter().enumerate() {
            lagen.push(out.len());
            out.extend_from_slice(format!("{} 0 obj\n", i + 1).as_bytes());
            out.extend_from_slice(o);
            out.extend_from_slice(b"\nendobj\n");
        }
        let xref = out.len();
        out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objekte.len() + 1).as_bytes());
        for l in lagen {
            out.extend_from_slice(format!("{l:010} 00000 n \n").as_bytes());
        }
        out.extend_from_slice(
            format!(
                "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
                objekte.len() + 1
            )
            .as_bytes(),
        );
        out
    }
}

/// The free text in the safe subset of Markdown: `#` headings and `**bold**` lines become bold,
/// `-` and `*` items get a bullet; everything else is shown as typed. No HTML is interpreted, no
/// link or image is fetched.
pub fn markdown(text: &str) -> Vec<(bool, String)> {
    text.lines()
        .map(|l| {
            let t = l.trim_end();
            let s = t.trim_start();
            if let Some(h) = s.strip_prefix('#') {
                (true, h.trim_start_matches('#').trim().to_string())
            } else if let Some(p) = s.strip_prefix("- ").or(s.strip_prefix("* ")) {
                (false, format!("• {}", p.replace("**", "")))
            } else if t.starts_with("**") && t.ends_with("**") && t.len() > 4 {
                (true, t[2..t.len() - 2].to_string())
            } else {
                (false, t.replace("**", ""))
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_input_same_bytes_and_a_valid_frame() {
        let mache = || {
            let mut d = Dokument::neu(None, vec!["Muster GmbH".into()]);
            d.text(RAND, 100.0, 10.0, true, "Rechnung (1) für € 1.190,00 – „Muster“");
            d.rechts(BREITE - RAND, 120.0, 10.0, false, "1.190,00");
            d.linie(RAND, BREITE - RAND, 130.0);
            d.fertig()
        };
        let a = mache();
        assert_eq!(a, mache());
        let s = String::from_utf8_lossy(&a);
        assert!(s.starts_with("%PDF-1.4") && s.ends_with("%%EOF\n"));
        assert!(
            s.contains("\\(1\\)") && s.contains("\\200 1.190,00"),
            "escaped and WinAnsi: {s}"
        );
        assert!(s.contains("/Kids [8 0 R]") && s.contains("/Contents 7 0 R"));
        assert_eq!(
            markdown("# Titel\n- Punkt **fett**\nText <b>x</b>"),
            vec![
                (true, "Titel".into()),
                (false, "• Punkt fett".into()),
                (false, "Text <b>x</b>".into())
            ]
        );
    }
}
