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
    /// PDF/A-3 with the embedded font (ZUGFeRD); bold is drawn by stroking the outline.
    pub pdfa: bool,
    seiten: Vec<String>,
    pub y: f32,
    bild: Option<Bild>,
    fuss: Vec<String>,
}

impl Dokument {
    pub fn neu(bild: Option<Bild>, fuss: Vec<String>) -> Self {
        Self {
            pdfa: false,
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
        // Tr is text state and outlives ET: set it on every text object.
        let stark = match (self.pdfa, fett) {
            (true, true) => "2 Tr 0.35 w ",
            (true, false) => "0 Tr ",
            _ => "",
        };
        let op = format!(
            "BT /{f} {groesse} Tf {stark}{x:.2} {:.2} Td {} Tj ET\n",
            HOEHE - y,
            literal(s)
        );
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
    pub fn fertig(self) -> Vec<u8> {
        self.schreiben(None)
    }

    /// PDF/A-3 (level B) with the invoice XML embedded as `factur-x.xml` (ZUGFeRD; kb
    /// e-rechnung-erzeugen-xrechnung-und-zugferd.md, 5.1 and 5.2).
    pub fn fertig_pdfa(mut self, a: &Anhang) -> Vec<u8> {
        self.pdfa = true;
        self.schreiben(Some(a))
    }

    fn schreiben(mut self, pdfa: Option<&Anhang>) -> Vec<u8> {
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
        // PDF/A: the objects after the pages (font, metadata, output intent, attachment).
        let basis = 7 + 2 * n;
        let katalog = match pdfa {
            None => "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
            Some(_) => format!(
                "<< /Type /Catalog /Pages 2 0 R /Metadata {} 0 R /OutputIntents [<< /Type /OutputIntent /S /GTS_PDFA1 /OutputConditionIdentifier (sRGB) /Info (sRGB) /DestOutputProfile {} 0 R >>] /AF [{} 0 R] /Names << /EmbeddedFiles << /Names [(factur-x.xml) {} 0 R] >> >> >>",
                basis + 2,
                basis + 3,
                basis + 5,
                basis + 5
            ),
        };
        objekte.push(katalog.into_bytes());
        objekte.push(format!("<< /Type /Pages /Kids [{}] /Count {n} >>", kinder.join(" ")).into_bytes());
        for f in ["Helvetica", "Helvetica-Bold"] {
            objekte.push(match pdfa {
                None => {
                    format!("<< /Type /Font /Subtype /Type1 /BaseFont /{f} /Encoding /WinAnsiEncoding >>").into_bytes()
                }
                Some(_) => schrift_dict(basis).into_bytes(),
            });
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
            // PDF/A: Length counts the bytes before the EOL that precedes endstream.
            o.extend_from_slice(if pdfa.is_some() { b"\nendstream" } else { b"endstream" });
            objekte.push(o);
            objekte.push(
                format!(
                    "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {BREITE} {HOEHE}] /Contents {} 0 R /Resources << /Font << /F1 3 0 R /F2 4 0 R >>{xobj} >> >>",
                    7 + 2 * i
                )
                .into_bytes(),
            );
        }
        if let Some(a) = pdfa {
            objekte.extend(pdfa_objekte(basis, a));
        }
        let mut out = if pdfa.is_some() {
            b"%PDF-1.7\n%\xE2\xE3\xCF\xD3\n".to_vec()
        } else {
            b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n".to_vec()
        };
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
                "trailer\n<< /Size {} /Root 1 0 R{} >>\nstartxref\n{xref}\n%%EOF\n",
                objekte.len() + 1,
                match pdfa {
                    // The file identifier from the content: same fields, same bytes.
                    Some(_) => {
                        use sha2::Digest;
                        let id = hex::encode(&sha2::Sha256::digest(&out)[..16]);
                        format!(" /ID [<{id}> <{id}>]")
                    }
                    None => String::new(),
                }
            )
            .as_bytes(),
        );
        out
    }
}

/// The invoice XML a PDF/A-3 carries and what its metadata state.
pub struct Anhang {
    pub xml: Vec<u8>,
    /// The issue date, as the attachment's modification date (no wall clock in the file).
    pub datum: chrono::NaiveDate,
    /// fx:ConformanceLevel, matching BT-24 ("EN 16931").
    pub profil: String,
    pub titel: String,
}

static SCHRIFT: &[u8] = include_bytes!("../assets/LiberationSans-Regular.ttf");

fn u16_at(d: &[u8], o: usize) -> u16 {
    u16::from_be_bytes([d[o], d[o + 1]])
}

fn i16_at(d: &[u8], o: usize) -> i16 {
    u16_at(d, o) as i16
}

fn tabelle(d: &[u8], name: &[u8; 4]) -> usize {
    (0..u16_at(d, 4) as usize)
        .map(|i| 12 + 16 * i)
        .find(|&e| &d[e..e + 4] == name)
        .map(|e| u32::from_be_bytes(d[e + 8..e + 12].try_into().expect("4 bytes")) as usize)
        .expect("table of the embedded font")
}

/// The glyph of a Unicode character through the (3, 1) cmap of format 4.
fn glyph(d: &[u8], c: u32) -> u16 {
    let cmap = tabelle(d, b"cmap");
    let sub = (0..u16_at(d, cmap + 2) as usize)
        .map(|i| cmap + 4 + 8 * i)
        .find(|&e| u16_at(d, e) == 3 && u16_at(d, e + 2) == 1)
        .map(|e| cmap + u32::from_be_bytes(d[e + 4..e + 8].try_into().expect("4 bytes")) as usize)
        .expect("a Unicode cmap");
    let segs = u16_at(d, sub + 6) as usize / 2;
    let (ende, start, delta, range) = (sub + 14, sub + 16 + 2 * segs, sub + 16 + 4 * segs, sub + 16 + 6 * segs);
    for i in 0..segs {
        let (e, s) = (u16_at(d, ende + 2 * i) as u32, u16_at(d, start + 2 * i) as u32);
        if c <= e {
            if c < s {
                return 0;
            }
            let ro = u16_at(d, range + 2 * i) as usize;
            if ro == 0 {
                return (c as u16).wrapping_add(u16_at(d, delta + 2 * i));
            }
            let g = u16_at(d, range + 2 * i + ro + 2 * (c - s) as usize);
            return if g == 0 {
                0
            } else {
                g.wrapping_add(u16_at(d, delta + 2 * i))
            };
        }
    }
    0
}

/// WinAnsiEncoding code to Unicode (cp1252).
fn winansi(b: u8) -> u32 {
    const HOCH: [u32; 32] = [
        0x20AC, 0, 0x201A, 0x0192, 0x201E, 0x2026, 0x2020, 0x2021, 0x02C6, 0x2030, 0x0160, 0x2039, 0x0152, 0, 0x017D,
        0, 0, 0x2018, 0x2019, 0x201C, 0x201D, 0x2022, 0x2013, 0x2014, 0x02DC, 0x2122, 0x0161, 0x203A, 0x0153, 0,
        0x017E, 0x0178,
    ];
    match b {
        0x80..=0x9F => HOCH[(b - 0x80) as usize],
        _ => b as u32,
    }
}

/// The simple TrueType font with the widths of its own glyphs (PDF/A: widths must agree).
fn schrift_dict(basis: usize) -> String {
    let d = SCHRIFT;
    let em = u16_at(d, tabelle(d, b"head") + 18) as i64;
    let hhea = tabelle(d, b"hhea");
    let metriken = u16_at(d, hhea + 34) as usize;
    let hmtx = tabelle(d, b"hmtx");
    let breiten: Vec<String> = (32u8..=255)
        .map(|b| {
            let g = (glyph(d, winansi(b)) as usize).min(metriken - 1);
            (u16_at(d, hmtx + 4 * g) as i64 * 1000 / em).to_string()
        })
        .collect();
    format!(
        "<< /Type /Font /Subtype /TrueType /BaseFont /LiberationSans /FirstChar 32 /LastChar 255 /Widths [{}] /Encoding /WinAnsiEncoding /FontDescriptor {} 0 R >>",
        breiten.join(" "),
        basis
    )
}

fn strom(kopf: &str, daten: &[u8]) -> Vec<u8> {
    let mut o = format!("<< {kopf} /Length {} >>\nstream\n", daten.len()).into_bytes();
    o.extend_from_slice(daten);
    o.extend_from_slice(b"\nendstream");
    o
}

/// The font program compressed once per process (the same bytes every time).
fn schrift_gepackt() -> &'static [u8] {
    static GEPACKT: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
    GEPACKT.get_or_init(|| deflate(SCHRIFT))
}

fn deflate(b: &[u8]) -> Vec<u8> {
    use std::io::Write;
    let mut e = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::best());
    e.write_all(b).expect("in memory");
    e.finish().expect("in memory")
}

/// A small ICC v2 display profile with the sRGB primaries (D50) and gamma 2.2, written here so
/// that no profile file is shipped.
fn icc_srgb() -> Vec<u8> {
    fn s15(x: f64) -> [u8; 4] {
        ((x * 65536.0).round() as i32).to_be_bytes()
    }
    fn xyz(x: f64, y: f64, z: f64) -> Vec<u8> {
        [
            b"XYZ \0\0\0\0".to_vec(),
            s15(x).to_vec(),
            s15(y).to_vec(),
            s15(z).to_vec(),
        ]
        .concat()
    }
    let mut desc = b"desc\0\0\0\0".to_vec();
    let name = b"sRGB\0";
    desc.extend_from_slice(&(name.len() as u32).to_be_bytes());
    desc.extend_from_slice(name);
    desc.extend_from_slice(&[0u8; 4 + 4 + 2 + 1 + 67]);
    let cprt = b"text\0\0\0\0No copyright, use freely\0".to_vec();
    let kurve = b"curv\0\0\0\0\0\0\0\x01\x02\x33".to_vec();
    let tags: Vec<(&[u8; 4], Vec<u8>)> = vec![
        (b"desc", desc),
        (b"cprt", cprt),
        (b"wtpt", xyz(0.9642, 1.0, 0.8249)),
        (b"rXYZ", xyz(0.4361, 0.2225, 0.0139)),
        (b"gXYZ", xyz(0.3851, 0.7169, 0.0971)),
        (b"bXYZ", xyz(0.1431, 0.0606, 0.7141)),
        (b"rTRC", kurve.clone()),
        (b"gTRC", kurve.clone()),
        (b"bTRC", kurve),
    ];
    let mut tabelle = (tags.len() as u32).to_be_bytes().to_vec();
    let mut daten = vec![];
    let mut pos = 128 + 4 + 12 * tags.len();
    for (sig, d) in &tags {
        tabelle.extend_from_slice(*sig);
        tabelle.extend_from_slice(&(pos as u32).to_be_bytes());
        tabelle.extend_from_slice(&(d.len() as u32).to_be_bytes());
        let mut d = d.clone();
        while d.len() % 4 != 0 {
            d.push(0);
        }
        pos += d.len();
        daten.extend(d);
    }
    let groesse = 128 + tabelle.len() + daten.len();
    let mut kopf = vec![0u8; 128];
    kopf[0..4].copy_from_slice(&(groesse as u32).to_be_bytes());
    kopf[8..12].copy_from_slice(&[2, 0x10, 0, 0]);
    kopf[12..16].copy_from_slice(b"mntr");
    kopf[16..20].copy_from_slice(b"RGB ");
    kopf[20..24].copy_from_slice(b"XYZ ");
    kopf[24..36].copy_from_slice(&[0x07, 0xEA, 0, 1, 0, 1, 0, 0, 0, 0, 0, 0]);
    kopf[36..40].copy_from_slice(b"acsp");
    kopf[68..80].copy_from_slice(&[s15(0.9642), s15(1.0), s15(0.8249)].concat());
    [kopf, tabelle, daten].concat()
}

fn xmp(a: &Anhang) -> String {
    let eigenschaft = |name: &str, text: &str| {
        format!(
            "<rdf:li rdf:parseType=\"Resource\"><pdfaProperty:name>{name}</pdfaProperty:name><pdfaProperty:valueType>Text</pdfaProperty:valueType><pdfaProperty:category>external</pdfaProperty:category><pdfaProperty:description>{text}</pdfaProperty:description></rdf:li>"
        )
    };
    format!(
        "<?xpacket begin=\"\u{feff}\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>\n<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\
<rdf:Description rdf:about=\"\" xmlns:pdfaid=\"http://www.aiim.org/pdfa/ns/id/\"><pdfaid:part>3</pdfaid:part><pdfaid:conformance>B</pdfaid:conformance></rdf:Description>\
<rdf:Description rdf:about=\"\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\"><dc:title><rdf:Alt><rdf:li xml:lang=\"x-default\">{}</rdf:li></rdf:Alt></dc:title></rdf:Description>\
<rdf:Description rdf:about=\"\" xmlns:pdfaExtension=\"http://www.aiim.org/pdfa/ns/extension/\" xmlns:pdfaSchema=\"http://www.aiim.org/pdfa/ns/schema#\" xmlns:pdfaProperty=\"http://www.aiim.org/pdfa/ns/property#\"><pdfaExtension:schemas><rdf:Bag><rdf:li rdf:parseType=\"Resource\"><pdfaSchema:schema>Factur-X PDFA Extension Schema</pdfaSchema:schema><pdfaSchema:namespaceURI>urn:factur-x:pdfa:CrossIndustryDocument:invoice:1p0#</pdfaSchema:namespaceURI><pdfaSchema:prefix>fx</pdfaSchema:prefix><pdfaSchema:property><rdf:Seq>{}{}{}{}</rdf:Seq></pdfaSchema:property></rdf:li></rdf:Bag></pdfaExtension:schemas></rdf:Description>\
<rdf:Description rdf:about=\"\" xmlns:fx=\"urn:factur-x:pdfa:CrossIndustryDocument:invoice:1p0#\"><fx:DocumentType>INVOICE</fx:DocumentType><fx:DocumentFileName>factur-x.xml</fx:DocumentFileName><fx:Version>1.0</fx:Version><fx:ConformanceLevel>{}</fx:ConformanceLevel></rdf:Description>\
</rdf:RDF></x:xmpmeta>\n<?xpacket end=\"w\"?>",
        a.titel.replace('&', "&amp;").replace('<', "&lt;"),
        eigenschaft("DocumentFileName", "The name of the embedded XML document"),
        eigenschaft(
            "DocumentType",
            "The type of the hybrid document in capital letters, e.g. INVOICE or ORDER"
        ),
        eigenschaft(
            "Version",
            "The actual version of the standard applying to the embedded XML document"
        ),
        eigenschaft("ConformanceLevel", "The conformance level of the embedded XML document"),
        a.profil
    )
}

/// Objects `basis` and on: font descriptor, font file, metadata, output profile, embedded file,
/// file specification.
fn pdfa_objekte(basis: usize, a: &Anhang) -> Vec<Vec<u8>> {
    let d = SCHRIFT;
    let head = tabelle(d, b"head");
    let hhea = tabelle(d, b"hhea");
    let os2 = tabelle(d, b"OS/2");
    let em = u16_at(d, head + 18) as i64;
    let e = |v: i16| v as i64 * 1000 / em;
    let bbox = [36, 38, 40, 42].map(|o| e(i16_at(d, head + o)).to_string()).join(" ");
    let datum = format!("D:{}000000Z", a.datum.format("%Y%m%d"));
    vec![
        format!(
            "<< /Type /FontDescriptor /FontName /LiberationSans /Flags 32 /FontBBox [{bbox}] /ItalicAngle 0 /Ascent {} /Descent {} /CapHeight {} /StemV 80 /FontFile2 {} 0 R >>",
            e(i16_at(d, hhea + 4)),
            e(i16_at(d, hhea + 6)),
            e(i16_at(d, os2 + 88)),
            basis + 1
        )
        .into_bytes(),
        strom(&format!("/Filter /FlateDecode /Length1 {}", d.len()), schrift_gepackt()),
        strom("/Type /Metadata /Subtype /XML", xmp(a).as_bytes()),
        strom("/N 3", &icc_srgb()),
        strom(
            &format!(
                "/Type /EmbeddedFile /Subtype /text#2Fxml /Params << /ModDate ({datum}) /Size {} >>",
                a.xml.len()
            ),
            &a.xml,
        ),
        format!(
            "<< /Type /Filespec /F (factur-x.xml) /UF (factur-x.xml) /AFRelationship /Data /Desc (Factur-X Invoice) /EF << /F {} 0 R /UF {} 0 R >> >>",
            basis + 4,
            basis + 4
        )
        .into_bytes(),
    ]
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

/// The number of pages of a PDF: its page objects (`/Type /Page`, not `/Pages`). None when none
/// is visible, for anything that is no PDF.
// ponytail: scans the raw bytes; pages inside compressed object streams (PDF 1.5) are not seen,
// so such a file counts as unknown and is not refused for its pages.
pub fn seitenzahl(bytes: &[u8]) -> Option<u32> {
    if !bytes.starts_with(b"%PDF") {
        return None;
    }
    let mut n = 0;
    let mut i = 0;
    while let Some(p) = bytes[i..].windows(5).position(|w| w == b"/Type") {
        let mut j = i + p + 5;
        while bytes.get(j).is_some_and(|c| c.is_ascii_whitespace()) {
            j += 1;
        }
        if bytes[j..].starts_with(b"/Page") && !bytes.get(j + 5).is_some_and(|c| c.is_ascii_alphanumeric()) {
            n += 1;
        }
        i = j;
    }
    (n > 0).then_some(n)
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
        assert_eq!((seitenzahl(&a), seitenzahl(b"not a pdf")), (Some(1), None));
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
