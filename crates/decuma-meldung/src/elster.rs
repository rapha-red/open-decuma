//! The one writer of the ELSTER data sets of the Umsatzsteuer-Voranmeldung and the Zusammenfassende
//! Meldung (ADR 0055): from a released Meldungsstand, with the placeholder in place of the sender's
//! number. Field formats and order: kb umsatzsteuer/rundung-und-berechnung-voranmeldung.md,
//! "Elektronischer Datensatz und Prüfungen der Schnittstelle"; umsatzsteuer/zusammenfassende-meldung.md,
//! "Übermittlung". Golden files: tests/fixtures/elster/.

use std::collections::BTreeMap;
use std::fmt::Write;

use chrono::{Datelike, NaiveDate};
use decuma_commands::{Ctx, Error};
use decuma_ports::eric::{DataSet, Mode, PLACEHOLDER};
use serde_json::Value;

use crate::formular::Definition;
use crate::{conflict, internal};

/// Accepted by the ELSTER server and deleted on arrival.
const TESTMERKER: &str = "700000004";

/// Element order of the record (Kennzahlen; Jahr, Zeitraum and Steuernummer come first).
const ORDER: &[&str] = &[
    "10", "21", "22", "26", "29", "35", "36", "37", "39", "41", "42", "43", "44", "45", "46", "47", "48", "49", "50",
    "59", "60", "61", "62", "63", "64", "65", "66", "67", "69", "70", "73", "74", "76", "77", "80", "81", "83", "84",
    "85", "86", "87", "89", "91", "93", "90", "94", "95", "96", "98",
];

/// Name and address of the Mandant, the declarant and sender.
#[derive(Clone, Debug)]
pub struct Sender {
    pub name: String,
    pub street: String,
    pub postcode: String,
    pub city: String,
}

pub async fn sender(ctx: &mut Ctx) -> Result<Sender, Error> {
    let (name, street, postcode, city): (String, Option<String>, Option<String>, Option<String>) =
        sqlx::query_as("select anzeigename, strasse, plz, ort from mandant")
            .fetch_one(ctx.db())
            .await?;
    Ok(Sender {
        name,
        street: street.unwrap_or_default(),
        postcode: postcode.unwrap_or_default(),
        city: city.unwrap_or_default(),
    })
}

/// The 13-digit Steuernummer of the released one (kb foundation/steuernummer-elster-format.md).
pub async fn steuernummer(ctx: &mut Ctx, eingabe: &str, am: NaiveDate) -> Result<String, Error> {
    let mut stamm = Vec::new();
    for feld in ["finanzamt_land", "bundesfinanzamtsnummer"] {
        let w: Option<Value> = sqlx::query_scalar(
            "select wert from stammdaten_stand where feld = $1 and gueltig_ab <= $2 order by gueltig_ab desc limit 1",
        )
        .bind(feld)
        .bind(am)
        .fetch_optional(ctx.db())
        .await?;
        stamm.push(w.and_then(|v| v.as_str().map(String::from)));
    }
    let regeln = decuma_buchhaltung::regeln::version(ctx, "verwaltung", "steuernummer", am)
        .await
        .map_err(|_| internal("rule data verwaltung steuernummer"))?;
    let fa = decuma_mandant::steuernummer::finanzaemter(ctx).await?;
    decuma_mandant::steuernummer::elster(
        eingabe,
        stamm[0].as_deref(),
        stamm[1].as_deref(),
        &decuma_mandant::steuernummer::regeln(&regeln.inhalt),
        &fa,
    )
    .map_err(|f| {
        conflict(
            format!("the Steuernummer has no valid 13-digit ELSTER form yet ({f:?})"),
            f.text(),
            "Complete the master data: the Steuernummer as on the Bescheid with the Land of the Finanzamt, or the 13-digit number.",
            "Stammdaten vervollständigen: Steuernummer wie auf dem Bescheid mit dem Bundesland des Finanzamts, oder die 13-stellige Steuernummer",
        )
    })
}

fn esc(s: &str) -> String {
    let s: String = s.chars().filter(|c| !c.is_control()).collect();
    s.trim()
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// `<name>text</name>`, cut to the length of the field; nothing for an empty text.
fn leaf(out: &mut String, name: &str, text: &str, max: usize) {
    let t: String = text.trim().chars().take(max).collect();
    if !t.trim().is_empty() {
        let _ = write!(out, "<{name}>{}</{name}>", esc(&t));
    }
}

fn envelope(verfahren: &str, art: &str, empfaenger: (&str, &str), s: &Sender, mode: Mode, body: &str) -> String {
    let marker = match mode {
        Mode::Test => format!("<Testmerker>{TESTMERKER}</Testmerker>"),
        Mode::Live => String::new(),
    };
    let mut lieferant = String::new();
    leaf(&mut lieferant, "DatenLieferant", &s.name, 45);
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><Elster xmlns="http://www.elster.de/elsterxml/schema/v11"><TransferHeader version="11"><Verfahren>{verfahren}</Verfahren><DatenArt>{art}</DatenArt><Vorgang>send-Auth</Vorgang>{marker}<HerstellerID>{PLACEHOLDER}</HerstellerID>{lieferant}<Datei><Verschluesselung>CMSEncryptedData</Verschluesselung><Kompression>GZIP</Kompression><TransportSchluessel/></Datei></TransferHeader><DatenTeil><Nutzdatenblock><NutzdatenHeader version="11"><NutzdatenTicket>1</NutzdatenTicket><Empfaenger id="{}">{}</Empfaenger></NutzdatenHeader><Nutzdaten>{body}</Nutzdaten></Nutzdatenblock></DatenTeil></Elster>"#,
        empfaenger.0, empfaenger.1
    )
}

/// Year and period code: `2026-01` is 01, a quarter 41 to 44.
fn period(zeitraum: &str) -> Option<(&str, String)> {
    let (y, z) = zeitraum.split_once('-')?;
    Some((y, z.strip_prefix('Q').map_or(z.to_string(), |q| format!("4{q}"))))
}

/// The Umsatzsteuer-Voranmeldung. `werte` is `werte` of the released Meldungsstand; a value of a
/// Kennzahl without a place in the record is refused, never left out.
pub fn ustva(
    def: &Definition,
    werte: &BTreeMap<String, String>,
    zeitraum: &str,
    steuernummer: &str,
    erstellt: NaiveDate,
    s: &Sender,
    mode: Mode,
) -> Result<DataSet, String> {
    let (jahr, z) = period(zeitraum).ok_or("the period is not readable")?;
    if jahr != def.gueltig_ab.year().to_string() {
        return Err(format!("no data set of the form year {jahr}"));
    }
    let mut kz: Vec<(usize, &str, String)> = vec![];
    for (k, w) in werte {
        let f = def
            .felder
            .iter()
            .find(|f| &f.schluessel == k)
            .ok_or(format!("{k} is no field of the form"))?;
        // A field without a Kennzahl (the tax of line 13, a sum) is not transmitted.
        let Some(n) = f.kennzahl.as_deref() else { continue };
        let pos = ORDER
            .iter()
            .position(|o| *o == n)
            .ok_or(format!("Kennzahl {n} has no place in the data set"))?;
        let w = if f.einheit == "datum" {
            let d: NaiveDate = w.parse().map_err(|_| format!("Kennzahl {n} is no date"))?;
            d.format("%d.%m.%Y").to_string()
        } else {
            w.clone()
        };
        kz.push((pos, n, w));
    }
    kz.sort();
    if !kz.iter().any(|k| k.1 == "83") {
        return Err("Kennzahl 83 is missing".into());
    }
    let mut lieferant = String::new();
    leaf(&mut lieferant, "Name", &s.name, 45);
    leaf(&mut lieferant, "Strasse", &s.street, 30);
    leaf(&mut lieferant, "PLZ", &s.postcode, 12);
    leaf(&mut lieferant, "Ort", &s.city, 30);
    let mut unternehmer = String::new();
    leaf(&mut unternehmer, "Bezeichnung", &s.name, 50);
    leaf(&mut unternehmer, "Str", &s.street, 33);
    leaf(&mut unternehmer, "Ort", &s.city, 34);
    if s.postcode.len() == 5 && s.postcode.bytes().all(|b| b.is_ascii_digit()) {
        leaf(&mut unternehmer, "PLZ", &s.postcode, 5);
    }
    let kz: String = kz
        .iter()
        .map(|(_, n, w)| format!("<Kz{n}>{}</Kz{n}>", esc(w)))
        .collect();
    let body = format!(
        r#"<Anmeldungssteuern xmlns="http://finkonsens.de/elster/elsteranmeldung/ustva/v{jahr}" version="{jahr}"><Erstellungsdatum>{}</Erstellungsdatum><DatenLieferant>{lieferant}</DatenLieferant><Steuerfall><Unternehmer>{unternehmer}</Unternehmer><Umsatzsteuervoranmeldung><Jahr>{jahr}</Jahr><Zeitraum>{z}</Zeitraum><Steuernummer>{steuernummer}</Steuernummer><Kz09>{PLACEHOLDER}</Kz09>{kz}</Umsatzsteuervoranmeldung></Steuerfall></Anmeldungssteuern>"#,
        erstellt.format("%Y%m%d")
    );
    let fa = steuernummer.get(..4).ok_or("the Steuernummer is too short")?;
    Ok(DataSet {
        datenart: format!("UStVA_{jahr}"),
        xml: envelope("ElsterAnmeldung", "UStVA", ("F", fa), s, mode, &body),
    })
}

/// The Zusammenfassende Meldung from its released Meldungsstand. The choices of § 18a Abs. 1 Satz 2
/// UStG (`anzeige`, `widerruf`) are never made here.
pub fn zm(stand: &Value, s: &Sender, mode: Mode) -> Result<DataSet, String> {
    let zeitraum = stand["zeitraum"].as_str().unwrap_or_default();
    let (jahr, z) = zeitraum.split_once('-').ok_or("the period is not readable")?;
    // A quarter is 1 to 4, a month 21 to 32.
    let quart = match z.strip_prefix('Q') {
        Some(q) => q.parse::<u32>().ok().filter(|q| (1..=4).contains(q)),
        None => z.parse::<u32>().ok().filter(|m| (1..=12).contains(m)).map(|m| m + 20),
    }
    .ok_or("the period is not readable")?;
    let zeilen: BTreeMap<String, String> =
        serde_json::from_value(stand["meldezeilen"].clone()).map_err(|e| e.to_string())?;
    if zeilen.is_empty() || zeilen.len() > 5000 {
        return Err("a Zusammenfassende Meldung has 1 to 5000 lines".into());
    }
    let mut z = String::new();
    for (k, betrag) in &zeilen {
        let (id, art) = k.rsplit_once(':').ok_or("a line without kind")?;
        if !matches!(art, "L" | "S" | "D") {
            return Err(format!("the kind {art} has no place in the data set"));
        }
        let _ = write!(
            z,
            r#"<zeile umsatzart="{art}"><knre>{}</knre><betrag>{}</betrag></zeile>"#,
            esc(id),
            esc(betrag)
        );
    }
    let ustid = stand["ust_idnr"].as_str().ok_or("the own USt-IdNr. is missing")?;
    let mut a = String::new();
    leaf(&mut a, "name", &s.name, 100);
    leaf(&mut a, "strasse", &s.street, 30);
    leaf(&mut a, "plz", &s.postcode, 12);
    leaf(&mut a, "ort", &s.city, 30);
    if s.street.trim().is_empty() || s.city.trim().is_empty() {
        return Err("street and city of the master data are missing".into());
    }
    let meldeart = if stand["berichtigung"].as_bool() == Some(true) {
        11
    } else {
        10
    };
    let body = format!(
        r#"<zm xmlns="http://www.elster.de/elsterxml/schema/v11" version="000005"><unternehmer><knri>{}</knri><zulassNr><zulnr1>N</zulnr1><zulnr2>1111111</zulnr2></zulassNr><anschrift>{a}<staat>DE</staat></anschrift><zm-zeilen waehrung="1" meldeart="{meldeart}"><anzeige>false</anzeige><widerruf>false</widerruf><mzr><quart>{quart}</quart><jahr>{jahr}</jahr></mzr>{z}</zm-zeilen></unternehmer></zm>"#,
        esc(ustid)
    );
    Ok(DataSet {
        datenart: "ZMDO".into(),
        xml: envelope("ElsterExtern", "ZMDO", ("L", "BF"), s, mode, &body),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn muster() -> Sender {
        Sender {
            name: "Muster & <Söhne> GmbH".into(),
            street: "Musterstrasse 1".into(),
            postcode: "12345".into(),
            city: "Musterstadt".into(),
        }
    }

    fn definition() -> Definition {
        let datei = decuma_regelwerk::Datei {
            name: "ustva.toml".into(),
            text: include_str!("../../../regelwerk/formulardefinition-ustva-2026-01-01.toml").into(),
        };
        let (_, kennung, ab, inhalt) = decuma_regelwerk::inhalte(&[datei]).remove(0);
        Definition::aus_eintraegen(&kennung, ab, inhalt.as_array().unwrap()).unwrap()
    }

    fn golden(name: &str, xml: &str) {
        let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/elster")
            .join(name);
        let xml = format!("{xml}\n");
        if std::env::var("UPDATE_GOLDEN").is_ok() {
            std::fs::write(&p, &xml).unwrap();
        }
        assert_eq!(std::fs::read_to_string(&p).unwrap(), xml, "{name}");
    }

    /// The values of the Meldungsstand in the order of the record, nothing else; the Testmerker only
    /// in a test case; a name cannot end its element.
    #[test]
    fn ustva_golden() {
        let w: BTreeMap<String, String> = [("81", "1000"), ("66", "50.00"), ("83", "140.00"), ("10", "1")]
            .into_iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        let nr = format!("{}0{}", 9198, "11310010");
        let tag = NaiveDate::from_ymd_opt(2026, 2, 10).unwrap();
        let d = |z: &str, m| ustva(&definition(), &w, z, &nr, tag, &muster(), m);
        let test = d("2026-01", Mode::Test).unwrap();
        golden(
            "ustva-2026-eric.xml",
            &test
                .xml
                .replace(&nr, "NR")
                .replace("<Empfaenger id=\"F\">9198", "<Empfaenger id=\"F\">FA"),
        );
        assert_eq!(test.datenart, "UStVA_2026");
        assert!(decuma_ports::eric::sendable(&test.xml, Mode::Test, Mode::Test).is_ok());
        let live = d("2026-Q1", Mode::Live).unwrap();
        assert!(decuma_ports::eric::sendable(&live.xml, Mode::Live, Mode::Live).is_ok());
        assert!(live.xml.contains("<Zeitraum>41</Zeitraum>"));
        assert!(live.xml.contains("Muster &amp; &lt;Söhne&gt; GmbH"));
        assert!(d("2025-01", Mode::Test).is_err(), "another form year");
        let mut ohne = w.clone();
        ohne.remove("83");
        assert!(ustva(&definition(), &ohne, "2026-01", &nr, tag, &muster(), Mode::Test).is_err());
        ohne.insert("fremd".into(), "1".into());
        assert!(ustva(&definition(), &ohne, "2026-01", &nr, tag, &muster(), Mode::Test).is_err());
    }

    #[test]
    fn zm_golden() {
        let (de, fr) = (format!("DE{}", "123456789"), format!("FR{}", "12345678901")); // leakguard: allow (synthetic)
        let stand = json!({ "zeitraum": "2026-Q4", "ust_idnr": de, "berichtigung": false,
            "meldezeilen": { format!("{fr}:S"): "9100", format!("{fr}:L"): "-200" } });
        let t = zm(&stand, &muster(), Mode::Test).unwrap();
        golden("zmdo-eric.xml", &t.xml.replace(&de, "DEID").replace(&fr, "FRID"));
        let mut monat = stand.clone();
        monat["zeitraum"] = json!("2026-03");
        monat["berichtigung"] = json!(true);
        let x = zm(&monat, &muster(), Mode::Live).unwrap().xml;
        assert!(x.contains("<quart>23</quart>") && x.contains(r#"meldeart="11""#) && !x.contains("Testmerker"));
        let mut leer = stand.clone();
        leer["meldezeilen"] = json!({});
        assert!(zm(&leer, &muster(), Mode::Test).is_err(), "no Nullmeldung");
    }
}
