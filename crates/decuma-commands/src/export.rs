//! Table exports (Reports 1, #129): every list and report gives its rows as CSV; Excel and PDF are
//! rendered here from the same CSV, so the three formats hold the same rows. Excel: one sheet, a
//! header, amounts as numbers and dates as dates. PDF: A4 landscape, the header on every page,
//! black text only. Both are built without a library (a few XML parts in a ZIP; a PDF with the
//! standard Helvetica font), deterministic for the same input.

use std::io::Write;

use chrono::NaiveDate;

/// An exported file in a query result: name, media type and the bytes in base64.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
#[schemars(rename = "ExportDatei")]
pub struct Datei {
    #[serde(rename = "file_name")]
    pub dateiname: String,
    #[serde(rename = "media_type")]
    pub medientyp: String,
    #[serde(rename = "content")]
    pub inhalt: String,
}

/// One cell of an exported table, typed from its CSV text.
#[derive(Debug, Clone, PartialEq)]
pub enum Zelle {
    Text(String),
    /// A decimal amount with two places, kept as its text to stay exact.
    Betrag(String),
    Datum(NaiveDate),
}

/// The header of an export: Mandant, report, period, time of export.
pub struct Kopf {
    pub zeilen: Vec<String>,
}

/// Parses RFC 4180 CSV (as `liste.rs` writes it) into rows of fields.
pub fn csv_lesen(text: &str) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    let (mut row, mut field, mut quoted, mut chars) = (Vec::new(), String::new(), false, text.chars().peekable());
    while let Some(c) = chars.next() {
        match (quoted, c) {
            (true, '"') if chars.peek() == Some(&'"') => {
                chars.next();
                field.push('"');
            }
            (true, '"') => quoted = false,
            (true, c) => field.push(c),
            (false, '"') => quoted = true,
            (false, ',') => row.push(std::mem::take(&mut field)),
            (false, '\r') => {}
            (false, '\n') => {
                row.push(std::mem::take(&mut field));
                rows.push(std::mem::take(&mut row));
            }
            (false, c) => field.push(c),
        }
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    rows
}

fn betrag(s: &str) -> bool {
    let s = s.strip_prefix('-').unwrap_or(s);
    match s.split_once('.') {
        Some((a, b)) => {
            !a.is_empty()
                && a.bytes().all(|c| c.is_ascii_digit())
                && b.len() == 2
                && b.bytes().all(|c| c.is_ascii_digit())
        }
        None => false,
    }
}

/// The cell of a CSV field: an amount with two places, a date `YYYY-MM-DD`, else text (the
/// apostrophe the CSV puts before a would-be formula is dropped; neither format runs formulas).
pub fn zelle(feld: &str) -> Zelle {
    let ohne = match feld.strip_prefix('\'') {
        Some(r) if r.starts_with(['=', '+', '-', '@', '\t', '\r']) => r,
        _ => feld,
    };
    if betrag(ohne) {
        return Zelle::Betrag(ohne.to_string());
    }
    if ohne.len() == 10
        && let Ok(d) = NaiveDate::parse_from_str(ohne, "%Y-%m-%d")
    {
        return Zelle::Datum(d);
    }
    Zelle::Text(ohne.to_string())
}

fn xml(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_control() || *c == '\t' || *c == '\n')
        .collect::<String>()
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn spalte(i: usize) -> String {
    let (mut n, mut s) = (i + 1, String::new());
    while n > 0 {
        let r = (n - 1) % 26;
        s.insert(0, (b'A' + r as u8) as char);
        n = (n - 1) / 26;
    }
    s
}

/// An Excel workbook (Office Open XML) with one sheet: the header lines, an empty line, the column
/// row in bold, then the rows; amounts as numbers (format #,##0.00), dates as dates.
pub fn xlsx(kopf: &Kopf, csv: &[Vec<String>]) -> Vec<u8> {
    let mut sheet = String::from(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>"#,
    );
    let mut r = 0;
    let mut zeile = |cells: Vec<String>, sheet: &mut String| {
        r += 1;
        sheet.push_str(&format!(r#"<row r="{r}">"#));
        for (i, c) in cells.into_iter().enumerate() {
            sheet.push_str(&c.replace("{REF}", &format!("{}{r}", spalte(i))));
        }
        sheet.push_str("</row>");
    };
    let text = |s: &str, style: u8| {
        format!(
            r#"<c r="{{REF}}" s="{style}" t="inlineStr"><is><t xml:space="preserve">{}</t></is></c>"#,
            xml(s)
        )
    };
    for k in &kopf.zeilen {
        zeile(vec![text(k, 3)], &mut sheet);
    }
    zeile(vec![], &mut sheet);
    for (n, row) in csv.iter().enumerate() {
        let cells = row
            .iter()
            .map(|f| match (n, zelle(f)) {
                (0, _) => text(f, 3),
                (_, Zelle::Betrag(b)) => format!(r#"<c r="{{REF}}" s="1"><v>{b}</v></c>"#),
                (_, Zelle::Datum(d)) => {
                    let basis = NaiveDate::from_ymd_opt(1899, 12, 30).expect("date");
                    format!(r#"<c r="{{REF}}" s="2"><v>{}</v></c>"#, (d - basis).num_days())
                }
                (_, Zelle::Text(t)) => text(&t, 0),
            })
            .collect();
        zeile(cells, &mut sheet);
    }
    sheet.push_str("</sheetData></worksheet>");
    let teile: [(&str, &str); 5] = [
        (
            "[Content_Types].xml",
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/><Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/><Override PartName="/xl/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml"/></Types>"#,
        ),
        (
            "_rels/.rels",
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/></Relationships>"#,
        ),
        (
            "xl/workbook.xml",
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="Export" sheetId="1" r:id="rId1"/></sheets></workbook>"#,
        ),
        (
            "xl/_rels/workbook.xml.rels",
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/><Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/></Relationships>"#,
        ),
        (
            "xl/styles.xml",
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><numFmts count="1"><numFmt numFmtId="164" formatCode="DD.MM.YYYY"/></numFmts><fonts count="2"><font><sz val="11"/><name val="Calibri"/></font><font><b/><sz val="11"/><name val="Calibri"/></font></fonts><fills count="2"><fill><patternFill patternType="none"/></fill><fill><patternFill patternType="gray125"/></fill></fills><borders count="1"><border/></borders><cellStyleXfs count="1"><xf numFmtId="0" fontId="0" fillId="0" borderId="0"/></cellStyleXfs><cellXfs count="4"><xf numFmtId="0" fontId="0" fillId="0" borderId="0" xfId="0"/><xf numFmtId="4" fontId="0" fillId="0" borderId="0" xfId="0" applyNumberFormat="1"/><xf numFmtId="164" fontId="0" fillId="0" borderId="0" xfId="0" applyNumberFormat="1"/><xf numFmtId="0" fontId="1" fillId="0" borderId="0" xfId="0" applyFont="1"/></cellXfs></styleSheet>"#,
        ),
    ];
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let opt = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    for (name, inhalt) in teile {
        zip.start_file(name, opt).expect("zip");
        zip.write_all(inhalt.as_bytes()).expect("zip");
    }
    zip.start_file("xl/worksheets/sheet1.xml", opt).expect("zip");
    zip.write_all(sheet.as_bytes()).expect("zip");
    zip.finish().expect("zip").into_inner()
}

/// The text of a cell as the PDF shows it, in German or English notation.
pub fn anzeige(z: &Zelle, deutsch: bool) -> String {
    match z {
        Zelle::Text(t) => t.clone(),
        Zelle::Datum(d) => {
            if deutsch {
                d.format("%d.%m.%Y").to_string()
            } else {
                d.to_string()
            }
        }
        Zelle::Betrag(b) => {
            let (neg, b) = b.strip_prefix('-').map_or((false, b.as_str()), |r| (true, r));
            let (ganz, cent) = b.split_once('.').unwrap_or((b, "00"));
            let (tsd, dez) = if deutsch { ('.', ',') } else { (',', '.') };
            let mut g = String::new();
            for (i, c) in ganz.chars().enumerate() {
                if i > 0 && (ganz.len() - i) % 3 == 0 {
                    g.push(tsd);
                }
                g.push(c);
            }
            format!("{}{g}{dez}{cent}", if neg { "-" } else { "" })
        }
    }
}

/// A PDF text string in WinAnsiEncoding; characters outside it become "?".
fn pdf_text(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        let b: u32 = match c {
            '€' => 0x80,
            '–' => 0x96,
            '„' => 0x84,
            '“' => 0x93,
            c if (c as u32) < 0x100 && !c.is_control() => c as u32,
            _ => b'?' as u32,
        };
        match b {
            0x28 | 0x29 | 0x5c => out.push_str(&format!("\\{}", b as u8 as char)),
            0x20..=0x7e => out.push(b as u8 as char),
            _ => out.push_str(&format!("\\{b:03o}")),
        }
    }
    out
}

/// Approximate width of a text in Helvetica at `pt` (average glyph 0.5 em, digits 0.556 em).
fn breite(s: &str, pt: f32) -> f32 {
    s.chars()
        .map(|c| if c.is_ascii_digit() { 0.556 } else { 0.5 })
        .sum::<f32>()
        * pt
}

fn kuerzen(s: &str, max: f32, pt: f32) -> String {
    if breite(s, pt) <= max {
        return s.to_string();
    }
    let mut t: String = s.to_string();
    while !t.is_empty() && breite(&t, pt) + breite("...", pt) > max {
        t.pop();
    }
    t + "..."
}

/// A PDF of A4 landscape pages: the header lines on every page, then the column row in bold and
/// the rows; amounts right-aligned. Text that does not fit its column is shortened with "...".
pub fn pdf(kopf: &Kopf, csv: &[Vec<String>], deutsch: bool) -> Vec<u8> {
    const W: f32 = 842.0;
    const H: f32 = 595.0;
    const RAND: f32 = 36.0;
    const PT: f32 = 7.5;
    const ZEILE: f32 = 10.0;
    let (kopfzeile, rows) = match csv.split_first() {
        Some((k, r)) => (k.clone(), r),
        None => (vec![], &[][..]),
    };
    let zellen: Vec<Vec<Zelle>> = rows.iter().map(|r| r.iter().map(|f| zelle(f)).collect()).collect();
    let n = kopfzeile.len().max(1);
    let mut w: Vec<f32> = (0..n)
        .map(|i| {
            let k = kopfzeile.get(i).map_or(0.0, |k| breite(k, PT));
            zellen
                .iter()
                .map(|r| r.get(i).map_or(0.0, |z| breite(&anzeige(z, deutsch), PT)))
                .fold(k, f32::max)
                + 6.0
        })
        .collect();
    let summe: f32 = w.iter().sum();
    let platz = W - 2.0 * RAND;
    if summe > platz {
        for x in &mut w {
            *x *= platz / summe;
        }
    }
    let pro_seite = ((H - 2.0 * RAND - (kopf.zeilen.len() as f32 + 2.0) * ZEILE) / ZEILE)
        .floor()
        .max(1.0) as usize;
    let seiten: Vec<&[Vec<Zelle>]> = if zellen.is_empty() {
        vec![&[][..]]
    } else {
        zellen.chunks(pro_seite).collect()
    };
    let mut inhalte = Vec::new();
    for (s, teil) in seiten.iter().enumerate() {
        let mut c = String::new();
        let mut y = H - RAND;
        let text = |c: &mut String, font: &str, x: f32, y: f32, t: &str| {
            c.push_str(&format!(
                "BT /{font} {PT} Tf {x:.2} {y:.2} Td ({}) Tj ET\n",
                pdf_text(t)
            ));
        };
        for (i, k) in kopf.zeilen.iter().enumerate() {
            let k = if i == 0 {
                format!("{k}    {}/{}", s + 1, seiten.len())
            } else {
                k.clone()
            };
            text(&mut c, "F2", RAND, y, &k);
            y -= ZEILE;
        }
        y -= ZEILE;
        let mut x = RAND;
        for (i, k) in kopfzeile.iter().enumerate() {
            text(&mut c, "F2", x, y, &kuerzen(k, w[i] - 4.0, PT));
            x += w[i];
        }
        y -= ZEILE;
        for r in teil.iter() {
            let mut x = RAND;
            for (i, z) in r.iter().enumerate().take(n) {
                let t = kuerzen(&anzeige(z, deutsch), w[i] - 4.0, PT);
                let dx = if matches!(z, Zelle::Betrag(_)) {
                    w[i] - 4.0 - breite(&t, PT)
                } else {
                    0.0
                };
                text(&mut c, "F1", x + dx, y, &t);
                x += w[i];
            }
            y -= ZEILE;
        }
        inhalte.push(c);
    }
    let mut objekte: Vec<String> = vec![
        "<< /Type /Catalog /Pages 2 0 R >>".into(),
        String::new(),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>".into(),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica-Bold /Encoding /WinAnsiEncoding >>".into(),
    ];
    let mut kids = Vec::new();
    for c in &inhalte {
        let seite = objekte.len() + 1;
        kids.push(format!("{seite} 0 R"));
        objekte.push(format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {W} {H}] /Resources << /Font << /F1 3 0 R /F2 4 0 R >> >> /Contents {} 0 R >>",
            seite + 1
        ));
        objekte.push(format!("<< /Length {} >>\nstream\n{c}endstream", c.len()));
    }
    objekte[1] = format!("<< /Type /Pages /Kids [{}] /Count {} >>", kids.join(" "), kids.len());
    let mut out = b"%PDF-1.4\n".to_vec();
    let mut xref = Vec::new();
    for (i, o) in objekte.iter().enumerate() {
        xref.push(out.len());
        out.extend(format!("{} 0 obj\n{o}\nendobj\n", i + 1).as_bytes());
    }
    let start = out.len();
    out.extend(format!("xref\n0 {}\n0000000000 65535 f \n", objekte.len() + 1).as_bytes());
    for x in xref {
        out.extend(format!("{x:010} 00000 n \n").as_bytes());
    }
    out.extend(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{start}\n%%EOF\n",
            objekte.len() + 1
        )
        .as_bytes(),
    );
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_round_trip_and_cell_types() {
        let rows = csv_lesen("a,b,c\r\n\"x, \"\"y\"\"\",'-200.00,2026-11-24\r\n");
        assert_eq!(rows[1][0], "x, \"y\"");
        assert_eq!(zelle(&rows[1][1]), Zelle::Betrag("-200.00".into()));
        assert_eq!(
            zelle(&rows[1][2]),
            Zelle::Datum(NaiveDate::from_ymd_opt(2026, 11, 24).unwrap())
        );
        assert_eq!(
            zelle("12345"),
            Zelle::Text("12345".into()),
            "a number without two places stays text"
        );
        assert_eq!(anzeige(&Zelle::Betrag("-1234567.80".into()), true), "-1.234.567,80");
    }
}
