//! The one writer of the ELSTER data sets of the Umsatzsteuer-Voranmeldung and the Zusammenfassende
//! Meldung (ADR 0055): from a released Meldungsstand, with the placeholder in place of the sender's
//! number. Field formats and order: kb umsatzsteuer/rundung-und-berechnung-voranmeldung.md,
//! "Elektronischer Datensatz und Prüfungen der Schnittstelle"; umsatzsteuer/zusammenfassende-meldung.md,
//! "Übermittlung". Golden files: tests/fixtures/elster/.

use std::collections::BTreeMap;
use std::fmt::Write;

use chrono::{Datelike, NaiveDate};
use decuma_commands::{Ctx, Error};
use decuma_ports::eric::{DataSet, Installed, Mode, PLACEHOLDER};
use serde_json::{Value, json};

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

/// Who declares, to whom: the part of the Meldungsstand only an electronic way transmits, so shown and
/// hashed with the values. None where this installation has no such way. What the master data does
/// not hold is null; the writer refuses it.
pub async fn declarant(ctx: &mut Ctx, eingabe: Option<&str>, am: NaiveDate, zm: bool) -> Result<Option<Value>, Error> {
    if ctx.services.get::<Installed>().is_err() {
        return Ok(None);
    }
    type Row = (String, String, Option<String>, Option<String>, Option<String>);
    let (display, art, street, postcode, city): Row =
        sqlx::query_as("select anzeigename, mandantenart, strasse, plz, ort from mandant")
            .fetch_one(ctx.db())
            .await?;
    // The registered name valid on the day (kb foundation/name-des-unternehmers-im-elster-datensatz.md);
    // without one a Person declares under her own name (Name and Vorname), with more than one nobody
    // guesses which; else the display name. A short name only where one is set, so a Meldungsstand
    // without one stays as before.
    let legal = decuma_mandant::mandant::elster_name_am(ctx, "legal_name", am).await?;
    let short = decuma_mandant::mandant::elster_name_am(ctx, "short_name", am).await?;
    let mut person = None;
    let name = match legal {
        Some(l) => Some(l),
        None if art == "natuerliche_person" => {
            let p: Vec<(String, String)> = sqlx::query_as("select vorname, nachname from person limit 2")
                .fetch_all(ctx.db())
                .await?;
            (p.len() == 1).then(|| {
                let (v, n) = (p[0].0.trim(), p[0].1.trim());
                person = Some(json!({ "first_name": v, "last_name": n }));
                format!("{v} {n}")
            })
        }
        None => Some(display),
    };
    let mut d = json!({ "name": name, "street": street, "postal_code": postcode, "city": city });
    if let Some(k) = short {
        d["short_name"] = json!(k);
    }
    // Only the Voranmeldung writes Name and Vorname; the ZM has one name field, so its Meldungsstand
    // stays as before.
    if let Some(p) = person.filter(|_| !zm) {
        d["person"] = p;
    }
    // The Wirtschafts-Identifikationsnummer, only where one is recorded (the ZM has no field for it).
    if !zm
        && let Some(w) = sqlx::query_scalar::<_, Option<String>>("select wirtschafts_idnr from mandant")
            .fetch_one(ctx.db())
            .await?
            .filter(|w| decuma_mandant::merkmale::w_idnr_ok(w))
    {
        d["w_idnr"] = json!(w.trim());
    }
    if let Some((en, de)) = misfit(&d, zm) {
        ctx.warn("declarant_name", &en, &de);
    }
    if zm {
        d["recipient"] = json!({ "number": "BF", "name": "Bundeszentralamt für Steuern" });
    } else {
        let nr = match eingabe {
            Some(e) => steuernummer(ctx, e, am).await.ok(),
            None => None,
        };
        let fa = decuma_mandant::steuernummer::finanzaemter(ctx).await?;
        d["recipient"] = match nr.as_deref().and_then(|n| n.get(..4)) {
            Some(b) => json!({ "number": b, "name": fa.iter().find(|f| f.bufa == b).map(|f| f.name.clone()) }),
            None => Value::Null,
        };
        d["steuernummer"] = json!(nr);
    }
    Ok(Some(d))
}

/// The 13-digit Steuernummer of the released one (kb foundation/steuernummer-elster-format.md).
async fn steuernummer(ctx: &mut Ctx, eingabe: &str, am: NaiveDate) -> Result<String, Error> {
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

pub(crate) fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// `<name>text</name>` with the text as released: one that does not fit the field is refused, not cut.
fn leaf(out: &mut String, name: &str, text: &str, max: usize) -> Result<(), String> {
    let t = text.trim();
    if t.is_empty() {
        return Err(format!("{name} is missing in the master data"));
    }
    if t.chars().count() > max {
        return Err(format!("{name} does not fit its field of {max} characters"));
    }
    if let Some(c) = t.chars().find(|c| !decuma_mandant::elster_name::allowed(*c)) {
        return Err(format!("{name} has the character „{c}“, which ELSTER does not accept"));
    }
    let _ = write!(out, "<{name}>{}</{name}>", esc(t));
    Ok(())
}

/// The declarant's name for a field of `max` characters: the released name where it fits, else the
/// released short name; never cut (kb foundation/name-des-unternehmers-im-elster-datensatz.md,
/// "Folgen für die Software" Nr. 2).
fn name(d: &Value, max: usize) -> Result<&str, String> {
    [text(d, "name"), text(d, "short_name")]
        .into_iter()
        .find(|n| !n.trim().is_empty() && n.trim().chars().count() <= max)
        .ok_or_else(|| format!("the name does not fit a field of {max} characters and no short name does"))
}

/// The name fields of the data set of a Meldung (UStVA: Unternehmer/Bezeichnung, DatenLieferant/Name,
/// the header; ZM: anschrift/name, the header), with the shortest a released name has to fit.
fn fields(d: &Value, zm: bool) -> Vec<usize> {
    match (zm, d.get("person").is_some()) {
        (true, _) => vec![100, 256],
        (false, true) => vec![45, 256],
        (false, false) => vec![50, 45, 256],
    }
}

/// Why the declarant's name does not go into the data set of the Meldung (English, German), if it
/// does not: no name or short name fits a field, or a character ELSTER does not accept.
pub fn misfit(d: &Value, zm: bool) -> Option<(String, String)> {
    for max in fields(d, zm) {
        let Ok(n) = name(d, max) else {
            return Some((
                format!(
                    "the name does not fit the field of {max} characters of the data set; a short name of at most {max} characters is missing"
                ),
                format!(
                    "Der Name passt nicht in das Feld von {max} Zeichen des Datensatzes; es fehlt ein Kurzname mit höchstens {max} Zeichen."
                ),
            ));
        };
        if let Some(c) = n.trim().chars().find(|c| !decuma_mandant::elster_name::allowed(*c)) {
            return Some((
                format!("ELSTER does not accept the character „{c}“ of the name"),
                format!("ELSTER nimmt das Zeichen „{c}“ im Namen nicht an."),
            ));
        }
    }
    None
}

/// The refusal before a data set is written when the name does not go into it, with the next step.
pub fn declarant_fits(stand: &Value, zm: bool) -> Result<(), Error> {
    match misfit(&stand["declarant"], zm) {
        None => Ok(()),
        Some((en, de)) => Err(conflict(
            en,
            de,
            "Set the registered name or a short name for ELSTER: master_data.set_from with legal_name or short_name (in the app: Konto > Unternehmen > Unternehmen), then release again.",
            "Namen laut Register oder Kurznamen unter Konto > Unternehmen angeben, dann erneut freigeben",
        )),
    }
}

fn text<'a>(d: &'a Value, key: &str) -> &'a str {
    d[key].as_str().unwrap_or_default()
}

pub(crate) fn envelope(
    verfahren: &str,
    art: &str,
    empfaenger: (&str, &str),
    name: &str,
    mode: Mode,
    body: &str,
) -> Result<String, String> {
    let marker = match mode {
        Mode::Test => format!("<Testmerker>{TESTMERKER}</Testmerker>"),
        Mode::Live => String::new(),
    };
    let mut lieferant = String::new();
    leaf(&mut lieferant, "DatenLieferant", name, 256)?;
    Ok(format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><Elster xmlns="http://www.elster.de/elsterxml/schema/v11"><TransferHeader version="11"><Verfahren>{verfahren}</Verfahren><DatenArt>{art}</DatenArt><Vorgang>send-Auth</Vorgang>{marker}<HerstellerID>{PLACEHOLDER}</HerstellerID>{lieferant}<Datei><Verschluesselung>CMSEncryptedData</Verschluesselung><Kompression>GZIP</Kompression><TransportSchluessel/></Datei></TransferHeader><DatenTeil><Nutzdatenblock><NutzdatenHeader version="11"><NutzdatenTicket>1</NutzdatenTicket><Empfaenger id="{}">{}</Empfaenger></NutzdatenHeader><Nutzdaten>{body}</Nutzdaten></Nutzdatenblock></DatenTeil></Elster>"#,
        empfaenger.0, empfaenger.1
    ))
}

/// Year and period code: `2026-01` is 01, a quarter 41 to 44.
fn period(zeitraum: &str) -> Option<(&str, String)> {
    let (y, z) = zeitraum.split_once('-')?;
    Some((y, z.strip_prefix('Q').map_or(z.to_string(), |q| format!("4{q}"))))
}

/// The rule data of a form year come with the form of that year; until then nothing is sent for it.
pub fn form_year(def: &Definition, stand: &Value) -> Result<(), Error> {
    let jahr = text(stand, "zeitraum").get(..4).unwrap_or_default().to_string();
    if jahr == def.gueltig_ab.year().to_string() {
        return Ok(());
    }
    Err(conflict(
        format!("this version transmits no Voranmeldung of the form year {jahr} yet"),
        format!("Für das Formularjahr {jahr} kann diese Version noch nicht direkt übermitteln."),
        "File it by hand in Mein ELSTER (von_hand); a later version of the installation transmits it.",
        "Von Hand in Mein ELSTER abgeben",
    ))
}

/// The Umsatzsteuer-Voranmeldung from its released Meldungsstand; a value of a Kennzahl without a
/// place in the record is refused, never left out.
pub fn ustva(def: &Definition, stand: &Value, erstellt: NaiveDate, mode: Mode) -> Result<DataSet, String> {
    let (jahr, z) = period(text(stand, "zeitraum")).ok_or("the period is not readable")?;
    if jahr != def.gueltig_ab.year().to_string() {
        return Err(format!("no data set of the form year {jahr}"));
    }
    let werte: BTreeMap<String, String> = serde_json::from_value(stand["werte"].clone()).map_err(|e| e.to_string())?;
    let d = &stand["declarant"];
    let steuernummer = text(d, "steuernummer");
    if steuernummer.len() != 13 || !steuernummer.bytes().all(|b| b.is_ascii_digit()) {
        return Err("the Steuernummer has no 13-digit form yet (Land or number of the Finanzamt)".into());
    }
    let mut kz: Vec<(usize, &str, String)> = vec![];
    for (k, w) in &werte {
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
    let mut unternehmer = String::new();
    // A Person without a registered name: Name and Vorname, no Bezeichnung (kb foundation/
    // name-des-unternehmers-im-elster-datensatz.md, "Anwendung").
    match d.get("person") {
        Some(p) => {
            leaf(&mut unternehmer, "Name", text(p, "last_name"), 60)?;
            leaf(&mut unternehmer, "Vorname", text(p, "first_name"), 30)?;
        }
        None => leaf(&mut unternehmer, "Bezeichnung", name(d, 50)?, 50)?,
    }
    leaf(&mut unternehmer, "Str", text(d, "street"), 33)?;
    leaf(&mut unternehmer, "Ort", text(d, "city"), 34)?;
    let plz = text(d, "postal_code").trim();
    if plz.len() != 5 || !plz.bytes().all(|b| b.is_ascii_digit()) {
        return Err("the postcode is missing or has not five digits".into());
    }
    leaf(&mut unternehmer, "PLZ", plz, 5)?;
    // Not required by the schema, but by the official check (110085075 to 110085078).
    let mut lieferant = String::new();
    leaf(&mut lieferant, "Name", name(d, 45)?, 45)?;
    leaf(&mut lieferant, "Strasse", text(d, "street"), 30)?;
    leaf(&mut lieferant, "PLZ", plz, 12)?;
    leaf(&mut lieferant, "Ort", text(d, "city"), 30)?;
    let kz: String = kz
        .iter()
        .map(|(_, n, w)| format!("<Kz{n}>{}</Kz{n}>", esc(w)))
        .collect();
    let widnr = w_idnr(d, jahr)
        .map(|w| format!("<WIdNr>{w}</WIdNr>"))
        .unwrap_or_default();
    let body = format!(
        r#"<Anmeldungssteuern xmlns="http://finkonsens.de/elster/elsteranmeldung/ustva/v{jahr}" version="{jahr}"><Erstellungsdatum>{}</Erstellungsdatum><DatenLieferant>{lieferant}</DatenLieferant><Steuerfall><Unternehmer>{unternehmer}</Unternehmer><Umsatzsteuervoranmeldung><Jahr>{jahr}</Jahr><Zeitraum>{z}</Zeitraum><Steuernummer>{steuernummer}</Steuernummer>{widnr}<Kz09>{PLACEHOLDER}</Kz09>{kz}</Umsatzsteuervoranmeldung></Steuerfall></Anmeldungssteuern>"#,
        erstellt.format("%Y%m%d")
    );
    let fa = text(&d["recipient"], "number");
    if !steuernummer.starts_with(fa) || fa.len() != 4 {
        return Err("the Finanzamt of the Steuernummer is not known".into());
    }
    Ok(DataSet {
        datenart: format!("UStVA_{jahr}"),
        xml: envelope("ElsterAnmeldung", "UStVA", ("F", fa), name(d, 256)?, mode, &body)?,
    })
}

/// The Wirtschafts-Identifikationsnummer in the form of the data set's year (kb foundation/
/// steuerliche-identifikationsmerkmale.md, "W-IdNr. im Datensatz"): up to 2026 the eleven characters
/// without the Unterscheidungsmerkmal, from 2027 all 17 with one other than 00000. Nothing else is
/// written and nothing is made up; without one ERiC gives the Hinweis 11085154 only.
fn w_idnr(d: &Value, jahr: &str) -> Option<String> {
    let w = text(d, "w_idnr").trim();
    let (nr, u) = w.split_once('-').filter(|_| decuma_mandant::merkmale::w_idnr_ok(w))?;
    match jahr {
        "2025" | "2026" => Some(nr.into()),
        _ => (u != "00000").then(|| w.into()),
    }
}

/// The Zusammenfassende Meldung from its released Meldungsstand. The choices of § 18a Abs. 1 Satz 2
/// UStG (`anzeige`, `widerruf`) are never made here.
pub fn zm(stand: &Value, mode: Mode) -> Result<DataSet, String> {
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
    let d = &stand["declarant"];
    let mut a = String::new();
    leaf(&mut a, "name", name(d, 100)?, 100)?;
    leaf(&mut a, "strasse", text(d, "street"), 30)?;
    leaf(&mut a, "plz", text(d, "postal_code"), 12)?;
    leaf(&mut a, "ort", text(d, "city"), 30)?;
    let meldeart = if stand["berichtigung"].as_bool() == Some(true) {
        11
    } else {
        10
    };
    // zulassNr: fixed for a transmission through ERiC: "Bei ERiC-Übermittlungen ist der Buchstabe "N"
    // anzugeben", "wird die Zeichenfolge "1111111" übermittelt" (official schema zm_000005.xsd of ERiC
    // 45.2.6.0, zulnr1 and zulnr2; https://www.elster.de/eportal/infoseite/entwickler, retrieved 2026-12-01).
    let body = format!(
        r#"<zm xmlns="http://www.elster.de/elsterxml/schema/v11" version="000005"><unternehmer><knri>{}</knri><zulassNr><zulnr1>N</zulnr1><zulnr2>1111111</zulnr2></zulassNr><anschrift>{a}<staat>DE</staat></anschrift><zm-zeilen waehrung="1" meldeart="{meldeart}"><anzeige>false</anzeige><widerruf>false</widerruf><mzr><quart>{quart}</quart><jahr>{jahr}</jahr></mzr>{z}</zm-zeilen></unternehmer></zm>"#,
        esc(ustid)
    );
    Ok(DataSet {
        datenart: "ZMDO".into(),
        xml: envelope("ElsterExtern", "ZMDO", ("L", "BF"), name(d, 256)?, mode, &body)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn muster(recipient: &str, steuernummer: &str) -> Value {
        json!({ "name": "Muster & <Söhne> GmbH", "street": "Musterstrasse 1", "postal_code": "12345", "city": "Musterstadt",
            "steuernummer": steuernummer, "recipient": { "number": recipient } })
    }

    fn definition() -> Definition {
        form(include_str!(
            "../../../regelwerk/formulardefinition-ustva-2026-01-01.toml"
        ))
    }

    fn form(text: &str) -> Definition {
        let datei = decuma_regelwerk::Datei {
            name: "ustva.toml".into(),
            text: text.into(),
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
    /// in a test case; a name cannot end its element; what does not fit or is missing is refused.
    #[test]
    fn ustva_golden() {
        let nr = format!("{}0{}", 9198, "11310010");
        let tag = NaiveDate::from_ymd_opt(2026, 2, 10).unwrap();
        let stand = |z: &str| {
            json!({ "zeitraum": z, "declarant": muster("9198", &nr),
                "werte": { "81": "1000", "66": "50.00", "83": "140.00", "10": "1" } })
        };
        let d = |s: &Value, m| ustva(&definition(), s, tag, m);
        let test = d(&stand("2026-01"), Mode::Test).unwrap();
        golden(
            "ustva-2026-eric.xml",
            &test
                .xml
                .replace(&nr, "NR")
                .replace("<Empfaenger id=\"F\">9198", "<Empfaenger id=\"F\">FA"),
        );
        assert_eq!(test.datenart, "UStVA_2026");
        assert!(decuma_ports::eric::sendable(&test.xml, Mode::Test, Mode::Test).is_ok());
        let live = d(&stand("2026-Q1"), Mode::Live).unwrap();
        assert!(decuma_ports::eric::sendable(&live.xml, Mode::Live, Mode::Live).is_ok());
        assert!(live.xml.contains("<Zeitraum>41</Zeitraum>"));
        assert!(live.xml.contains("Muster &amp; &lt;Söhne&gt; GmbH"));
        for jahr in ["2025", "2027"] {
            assert!(
                d(&stand(&format!("{jahr}-01")), Mode::Test).is_err(),
                "another form year"
            );
            let e = form_year(&definition(), &stand(&format!("{jahr}-01"))).unwrap_err();
            assert!(e.message.contains(jahr) && e.code == decuma_commands::Code::Conflict);
        }
        assert!(form_year(&definition(), &stand("2026-01")).is_ok());
        for (path, value) in [
            ("/werte/83", Value::Null),
            ("/werte/fremd", json!("1")),
            ("/declarant/name", json!("x".repeat(46))),
            ("/declarant/street", json!("")),
            ("/declarant/city", json!("Muster\u{7}stadt")),
            ("/declarant/postal_code", json!("1234")),
            ("/declarant/steuernummer", Value::Null),
            ("/declarant/recipient/number", json!("9181")),
            ("/declarant", Value::Null),
        ] {
            let mut s = stand("2026-01");
            let (parent, key) = path.rsplit_once('/').unwrap();
            let o = s.pointer_mut(parent).unwrap().as_object_mut().unwrap();
            if value.is_null() && parent == "/werte" {
                o.remove(key);
            } else {
                o.insert(key.into(), value);
            }
            assert!(d(&s, Mode::Test).is_err(), "{path}");
        }
    }

    /// The data set follows the year of the period, not the day it is written (kb umsatzsteuer/
    /// ustva-2027-vordruck.md, "Folgen für die Software"; catalog ustva-zr-006, ustva-zr-007 Nr. 1 and
    /// 2, vw-idm-009 Nr. 1, 2, 4 and 5): December 2026 written in February 2027 stays UStVA_2026 with
    /// the W-IdNr. of eleven characters; January 2027 is UStVA_2027 with all 17 and a Kennzahl 09 of
    /// five digits; a W-IdNr. without Unterscheidungsmerkmal is not written.
    #[test]
    fn data_set_of_the_form_year_of_the_period() {
        let nr = format!("{}0{}", 9198, "11310010");
        let w = format!("DE{}-00001", "000000003");
        let tag = NaiveDate::from_ymd_opt(2027, 2, 10).unwrap();
        let stand = |z: &str, w: &str| {
            let mut d = muster("9198", &nr);
            d["w_idnr"] = json!(w);
            json!({ "zeitraum": z, "declarant": d, "werte": { "81": "1000", "83": "190.00" } })
        };
        let neu = form(include_str!(
            "../../../regelwerk/formulardefinition-ustva-2027-01-01.toml"
        ));
        let dez = ustva(&definition(), &stand("2026-12", &w), tag, Mode::Test).unwrap();
        assert_eq!(dez.datenart, "UStVA_2026");
        golden(
            "ustva-2026-12-eric.xml",
            &dez.xml
                .replace(&nr, "NR")
                .replace(&w[..11], "WIDNR")
                .replace("<Empfaenger id=\"F\">9198", "<Empfaenger id=\"F\">FA"),
        );
        assert!(dez.xml.contains(r#"ustva/v2026" version="2026""#), "{}", dez.xml);
        assert!(dez.xml.contains(&format!(
            "<Jahr>2026</Jahr><Zeitraum>12</Zeitraum><Steuernummer>{nr}</Steuernummer><WIdNr>{}</WIdNr><Kz09>",
            &w[..11]
        )));
        let jan = ustva(&neu, &stand("2027-01", &w), tag, Mode::Test).unwrap();
        assert_eq!(jan.datenart, "UStVA_2027");
        golden(
            "ustva-2027-eric.xml",
            &jan.xml
                .replace(&nr, "NR")
                .replace(&w, "WIDNR")
                .replace("<Empfaenger id=\"F\">9198", "<Empfaenger id=\"F\">FA"),
        );
        assert!(
            jan.xml
                .contains(&format!("<WIdNr>{w}</WIdNr><Kz09>{PLACEHOLDER}</Kz09>"))
                && PLACEHOLDER.len() == 5
        );
        assert!(decuma_ports::eric::sendable(&jan.xml, Mode::Test, Mode::Test).is_ok());
        for x in [&w[..11], "", &w.replace("00001", "00000")] {
            assert!(
                !ustva(&neu, &stand("2027-01", x), tag, Mode::Test)
                    .unwrap()
                    .xml
                    .contains("WIdNr"),
                "{x}"
            );
        }
        assert!(form_year(&neu, &stand("2026-12", &w)).is_err());
    }

    /// A registered name longer than a field takes the short name there, the full name wherever it
    /// fits; without a short name that fits, the writer refuses and names the next step.
    #[test]
    fn long_legal_name_takes_the_short_name() {
        let lang = "Muster Beteiligungs- und Verwaltungsgesellschaft für Handel und Dienste mbH";
        assert!((51..=100).contains(&lang.chars().count()));
        let nr = format!("{}0{}", 9198, "11310010");
        let mut d = muster("9198", &nr);
        d["name"] = json!(lang);
        d["short_name"] = json!("Muster Beteiligungs GmbH");
        let stand = json!({ "zeitraum": "2026-01", "declarant": d,
            "werte": { "81": "1000", "66": "50.00", "83": "140.00", "10": "1" } });
        let tag = NaiveDate::from_ymd_opt(2026, 2, 10).unwrap();
        let u = ustva(&definition(), &stand, tag, Mode::Test).unwrap();
        golden(
            "ustva-2026-eric-short-name.xml",
            &u.xml
                .replace(&nr, "NR")
                .replace("<Empfaenger id=\"F\">9198", "<Empfaenger id=\"F\">FA"),
        );
        let (de, fr) = (format!("DE{}", "123456789"), format!("FR{}", "12345678901")); // leakguard: allow (synthetic)
        let mut z = json!({ "zeitraum": "2026-Q4", "ust_idnr": de, "berichtigung": false, "declarant": d.clone(),
            "meldezeilen": { format!("{fr}:S"): "9100" } });
        z["declarant"]["recipient"]["number"] = json!("BF");
        let x = zm(&z, Mode::Test).unwrap().xml;
        golden("zmdo-eric-legal-name.xml", &x.replace(&de, "DEID").replace(&fr, "FRID"));
        for short in [Value::Null, json!("x".repeat(46))] {
            let mut s = stand.clone();
            s["declarant"]["short_name"] = short;
            let e = ustva(&definition(), &s, tag, Mode::Test).unwrap_err();
            assert!(e.contains("short name"), "{e}");
        }
    }

    #[test]
    fn zm_golden() {
        let (de, fr) = (format!("DE{}", "123456789"), format!("FR{}", "12345678901")); // leakguard: allow (synthetic)
        let stand = json!({ "zeitraum": "2026-Q4", "ust_idnr": de, "berichtigung": false, "declarant": muster("BF", ""),
            "meldezeilen": { format!("{fr}:S"): "9100", format!("{fr}:L"): "-200" } });
        let t = zm(&stand, Mode::Test).unwrap();
        golden("zmdo-eric.xml", &t.xml.replace(&de, "DEID").replace(&fr, "FRID"));
        let mut monat = stand.clone();
        monat["zeitraum"] = json!("2026-03");
        monat["berichtigung"] = json!(true);
        let x = zm(&monat, Mode::Live).unwrap().xml;
        assert!(x.contains("<quart>23</quart>") && x.contains(r#"meldeart="11""#) && !x.contains("Testmerker"));
        let mut leer = stand.clone();
        leer["meldezeilen"] = json!({});
        assert!(zm(&leer, Mode::Test).is_err(), "no Nullmeldung");
    }
}
