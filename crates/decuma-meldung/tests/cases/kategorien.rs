//! The ported category catalog of the kb (`tests/cases/katalog/kategorien/`): each plain-language
//! Kategorie of the rule data against the treatment, Kennzahlen, Zusammenfassende Meldung, Konto
//! and GuV position the catalog derives from the kb. The catalog's label is mapped to the
//! Kategorie key here and only here; where the catalog proposes a new label, the rule data must
//! carry it. A case the kb leaves open (`erwartet_status`) needs a Kategorie that asks. A case the
//! rule data disagree with is listed in the folder's `abweichungen.toml`.
//!
//! Travel and lodging (kat-aus-028 to -046) name the Kategorie key itself (`kategorie_schluessel`), the
//! expected Steuerschlüssel and the Konto per traveller (`konto_je_reisender`). The rule data have no
//! traveller: a Kategorie books the Konto of the employee of a GmbH (the Geschäftsführer included), the
//! first column of the kb table; the row of the sole trader's own trip is not checked, and a case fixed
//! to that traveller (`gegeben.reisender`) is a known deviation.

use decuma_buchhaltung::regeln::{KategorieRegel, KontoRegel};
use decuma_regelwerk::Art;
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};

use crate::regeln::Regeln;

#[derive(Deserialize)]
struct Datei {
    fall: Vec<toml::Value>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Fall {
    #[serde(rename = "id")]
    _id: String,
    klasse: String,
    quelle_kb: String,
    norm: String,
    #[serde(default)]
    erwartet_status: Option<String>,
    #[serde(default)]
    grund: Option<String>,
    bezeichnung: Bezeichnung,
    gegeben: Gegeben,
    #[serde(default)]
    erwartet: Option<Erwartet>,
}

#[derive(Deserialize)]
struct Bezeichnung {
    urteil: String,
    #[serde(default)]
    vorschlag: Option<String>,
}

#[derive(Deserialize)]
struct Gegeben {
    kategorie: String,
    /// The Beleg's positions (net and rate), where the catalog derives the Buchung from them.
    #[serde(default)]
    beleg: Option<toml::Value>,
    /// The traveller, where the case is about one of them.
    #[serde(default)]
    reisender: Option<String>,
    /// A trip with the private car (kilometer, vehicle, log kept).
    #[serde(default)]
    fahrt: Option<toml::Value>,
    /// A trip (departure, return, overnight stays, meals provided).
    #[serde(default)]
    reise: Option<toml::Value>,
}

#[derive(Deserialize)]
struct Erwartet {
    behandlung: String,
    /// A rate, or a table when the kb leaves it open (`status`).
    #[serde(default)]
    steuersatz: Option<toml::Value>,
    /// The key of the Kategorie as the kb names it, or a table when the kb names none (`status`).
    #[serde(default)]
    kategorie_schluessel: Option<toml::Value>,
    /// The expected Steuerschlüssel: one key, or a sentence naming the keys under their conditions.
    #[serde(default)]
    steuerschluessel: Option<String>,
    /// Konto and GuV position per traveller (rows with `reisender`, `skr04`, `skr03`, `guv_posten`).
    #[serde(default)]
    konto_je_reisender: Option<toml::Value>,
    #[serde(default)]
    konto_skr03: Option<toml::Value>,
    /// Kategorie and key per position of one Beleg.
    #[serde(default)]
    zeilen: Vec<toml::Value>,
    #[serde(default)]
    buchung_skr03: Vec<toml::Value>,
    /// The Vorsteuer of all lines in Kennzahl 66.
    #[serde(default)]
    kennzahl_66: Option<String>,
    /// A computed allowance (Kilometer); per traveller it stands in `konto_je_reisender`.
    #[serde(default)]
    betrag: Option<String>,
    /// The reduction of the employee's Verpflegungspauschale a provided meal causes.
    #[serde(default)]
    kuerzung_verpflegungspauschale: Option<String>,
    /// The treatment the Kategorie preselects ("Vorsteuer nach Beleg").
    #[serde(default)]
    vorschlag: Option<String>,
    kennzahlen: Vec<Kz>,
    zusammenfassende_meldung: bool,
    #[serde(default)]
    guv_posten: Option<toml::Value>,
    #[serde(default)]
    konto_skr04: Option<toml::Value>,
    /// The answer "tax-free payment service" of a platform fee: its Konto and position.
    #[serde(default)]
    bei_steuerfreier_zahlungsleistung: Option<toml::Value>,
    /// The Buchung lines in SKR04 the catalog derives from the positions of the Beleg.
    #[serde(default)]
    buchung_skr04: Vec<toml::Value>,
    /// The same purchase at 7 percent: Konto, tax Konten and Kennzahl of the base.
    #[serde(default)]
    bei_7_prozent: Option<toml::Value>,
}

#[derive(Deserialize)]
struct Kz {
    rolle: String,
    #[serde(default)]
    kz: Option<String>,
    /// Only under a condition (a tax shown on the Beleg).
    #[serde(default)]
    bedingung: Option<String>,
    /// Open in the kb (`nicht_berechenbar`): the Kategorie must ask, the Kennzahl is not presented as settled.
    #[serde(default)]
    status: Option<String>,
}

/// Catalog label -> Kategorie key of the rule data (labels the catalog asks to change included).
fn schluessel(label: &str) -> Option<&'static str> {
    Some(match label {
        "Miete ohne Umsatzsteuer (Büro, Lager)" => "miete_ohne_ust",
        "Miete mit ausgewiesener Umsatzsteuer" => "miete_mit_ust",
        "Versicherung für den Betrieb" => "versicherung",
        "Kontoführung und Bankgebühren" => "bankgebuehren",
        "Telefon, Mobilfunk und Internet" => "telefon_internet",
        "Bürobedarf und Verbrauchsmaterial" => "buerobedarf",
        "Fachbücher und Fachzeitschriften" => "fachliteratur",
        "Rechts- und Steuerberatung" => "beratung",
        "Kosten des Jahresabschlusses" => "jahresabschluss",
        "Laufende Buchführung durch einen Dienstleister" => "buchfuehrung",
        "Porto und Versand" => "porto",
        "Fortbildung, Seminare und Kurse" => "fortbildung",
        "Beiträge an Kammern und Verbände" => "beitraege",
        "Werbung und Anzeigen" => "werbung",
        "Leistung eines Subunternehmers aus Deutschland" => "fremdleistung_inland",
        "Software und Cloud-Dienste eines Anbieters aus Deutschland" => "software_inland",
        "Software und Cloud-Dienste eines Unternehmers aus einem anderen EU-Staat (die Steuer schuldest du)" => {
            "software_eu"
        }
        "Software und Cloud-Dienste eines Unternehmers außerhalb der EU (die Steuer schuldest du)" => {
            "software_drittland"
        }
        "Werbung bei einem Anbieter aus einem anderen EU-Staat (die Steuer schuldest du)" => "werbung_eu",
        "Werbung bei einem Anbieter außerhalb der EU (die Steuer schuldest du)" => "werbung_drittland",
        "Gebühren einer Plattform oder eines Vermittlers aus einem anderen EU-Staat (die Steuer schuldest du)" => {
            "plattform_eu"
        }
        "Gebühren einer Plattform oder eines Vermittlers außerhalb der EU (die Steuer schuldest du)" => {
            "plattform_drittland"
        }
        "Ausgabe ohne ausgewiesene Umsatzsteuer (z. B. von einem Kleinunternehmer)" => "ohne_steuerausweis",
        "Bewirtung von Geschäftspartnern im Restaurant (Anlass und Teilnehmer nötig)" => "bewirtung",
        "Waren von einem Unternehmen aus einem anderen EU-Staat, Ware kommt nach Deutschland (die Steuer schuldest du)" => {
            "wareneinkauf_eu"
        }
        "Leistung an Kunden in Deutschland, 19 Prozent" => "erloes_inland_19",
        "Leistung als Kleinunternehmer (steuerfrei nach § 19 UStG)" => "erloes_kleinunternehmer",
        "Leistung an Kunden in Deutschland, 7 Prozent" => "erloes_inland_7",
        "Dienstleistung an ein Unternehmen in einem anderen EU-Staat für dessen Unternehmen (Grundregel des § 3a Abs. 2 UStG)" => {
            "erloes_eu_unternehmer"
        }
        "Dienstleistung an ein Unternehmen außerhalb der EU für dessen Unternehmen (Grundregel des § 3a Abs. 2 UStG)" => {
            "erloes_drittland_unternehmer"
        }
        "Lieferung an ein Unternehmen mit USt-IdNr. in einem anderen EU-Staat (steuerfrei, mit Zusammenfassender Meldung)" => {
            "erloes_igl"
        }
        "Ausfuhr in ein Land außerhalb der EU (steuerfrei)" => "erloes_ausfuhr",
        "Steuerfreie Leistung ohne Vorsteuerabzug (z. B. Vermietung einer Wohnung)" => "erloes_steuerfrei",
        "Leistung, für die dein Kunde die Steuer schuldet (z. B. Bauleistung an einen Unternehmer, der selbst Bauleistungen erbringt)" => {
            "erloes_kunde_schuldet_steuer"
        }
        _ => return None,
    })
}

/// The catalog's treatment and rate -> Steuerschlüssel.
fn key(behandlung: &str, satz: Option<&str>) -> Option<&'static str> {
    Some(match (behandlung, satz) {
        ("kein Vorsteuerabzug", _) => "VST_KEINE",
        ("Vorsteuer aus Rechnung", Some("19")) => "VST_19",
        ("Vorsteuer aus Rechnung", Some("7")) => "VST_7",
        ("§ 13b Abs. 1 UStG", Some("19")) => "RC_EU_19",
        ("innergemeinschaftlicher Erwerb", Some("19")) => "IGE_19",
        ("innergemeinschaftlicher Erwerb", Some("7")) => "IGE_7",
        // A Beleg with both rates (Bewirtung from 2026): each position its key, both must exist.
        ("Vorsteuer aus Rechnung", Some(x)) if x.contains("7 und 19") => "VST_19",
        ("§ 13b Abs. 2 Nr. 1 UStG", Some("19")) => "RC_AUSLAND_19",
        ("steuerpflichtige Inlandsleistung", Some("19")) => "UST_19",
        ("steuerpflichtige Inlandsleistung", Some("7")) => "UST_7",
        ("steuerfrei als Kleinunternehmer", _) => "KLEINUNTERNEHMER",
        ("sonstige Leistung an EU-Unternehmer, Leistungsort dort", _) => "NSTB_EU_B2B",
        ("nicht steuerbar, Leistungsort im Ausland", _) => "NSTB_AUSLAND",
        ("innergemeinschaftliche Lieferung", _) => "FREI_IGL",
        ("steuerfrei mit Vorsteuerabzug", _) => "FREI_MIT_VST",
        ("steuerfrei ohne Vorsteuerabzug", _) => "FREI_OHNE_VST",
        ("Inlandsumsatz mit Steuerschuld des Leistungsempfängers", _) => "UST_13B_AUSGANG",
        _ => return None,
    })
}

fn eintraege<T: serde::de::DeserializeOwned>(art: Art, kontenrahmen: &str) -> Vec<T> {
    let alle = crate::inhalte();
    // Every rule set of the art (Kategorien live in several, Books 4). The catalog names SKR04
    // Konten; another Kontenrahmen is translated through `skr04`.
    let inhalt: Vec<serde_json::Value> = alle
        .iter()
        .filter(|v| v.0 == art && (art != Art::Kontenrahmen || v.1 == kontenrahmen))
        .flat_map(|v| v.3.as_array().cloned().unwrap_or_default())
        .collect();
    serde_json::from_value(serde_json::Value::Array(inhalt)).expect("entries parse")
}

fn text(v: &toml::Value, x: &str) -> String {
    v.get(x).and_then(toml::Value::as_str).unwrap_or_default().to_string()
}

/// Whether the Formulardefinition selects the key for the Kennzahl in the role.
fn waehlt(r: &Regeln, kz: &str, rolle: &str, key: &str) -> bool {
    r.def.felder.iter().any(|x| {
        x.kennzahl.as_deref() == Some(kz)
            && (x
                .auswahl
                .iter()
                .any(|a| a.rolle == rolle && a.schluessel.iter().any(|y| y == key))
                || x.aus.is_some() && rolle == "steuer")
    })
}

fn rolle(kz: &Kz) -> Result<&'static str, String> {
    Ok(match kz.rolle.as_str() {
        "Bemessungsgrundlage" => "basis",
        "Steuer" => "steuer",
        "Vorsteuer" => "vorsteuer",
        x => return Err(format!("role {x}")),
    })
}

/// The SKR03 Konto the catalog names is the one translated to the SKR04 Konto (`skr04`).
fn skr03_pruefen(konten03: &[KontoRegel], skr04: &str, skr03: &str) -> Result<(), String> {
    match konten03.iter().find(|x| x.nummer == skr03) {
        Some(x) if x.skr04.as_deref() == Some(skr04) => Ok(()),
        Some(x) => Err(format!("SKR03 {skr03} stands for {:?}, catalog {skr04}", x.skr04)),
        None => Err(format!("SKR03 {skr03} not in the Kontenrahmen")),
    }
}

fn pruefen(
    r: &Regeln,
    kats: &[KategorieRegel],
    konten: &[KontoRegel],
    konten03: &[KontoRegel],
    f: &Fall,
) -> Result<(), String> {
    if f.klasse.is_empty() || f.quelle_kb.is_empty() || f.norm.is_empty() {
        return Err("klasse, quelle_kb and norm are required".into());
    }
    // One Beleg with a Kategorie per position (kat-aus-046): no Kategorie for the whole Beleg.
    if let Some(e) = f.erwartet.as_ref().filter(|e| !e.zeilen.is_empty()) {
        return zeilen_pruefen(r, kats, konten03, f, e);
    }
    let label = &f.gegeben.kategorie;
    // The key the kb names (travel and lodging), else the label mapped here.
    let s = match f.erwartet.as_ref().and_then(|e| e.kategorie_schluessel.as_ref()) {
        Some(toml::Value::String(s)) => s.as_str(),
        Some(_) => return Err(format!("the kb names no Kategorie key for {label:?}")),
        None => schluessel(label).ok_or_else(|| format!("no Kategorie mapped for {label:?}"))?,
    };
    // The newest version of the Kategorie (the catalog states the law of its year, 2026).
    let k = kats
        .iter()
        .rfind(|k| k.schluessel == s)
        .ok_or_else(|| format!("no Kategorie {s}"))?;
    // The label: unchanged when the catalog judges it right, the proposal where it asks for one
    // that names a single label (the catalog's quotes around it).
    match (f.bezeichnung.urteil.as_str(), &f.bezeichnung.vorschlag) {
        ("zutreffend", _) if k.satz != *label => return Err(format!("label {:?}, catalog {label:?}", k.satz)),
        // A single proposed label (in quotes) is applied; other proposals are review notes.
        ("ändern", Some(v)) if v.starts_with('„') => {
            let soll = v.trim_start_matches('„').split('“').next().unwrap_or_default();
            if k.satz != soll {
                return Err(format!("label {:?}, catalog proposes {soll:?}", k.satz));
            }
        }
        _ => {}
    }
    // The rule data have no traveller (module doc): the sole trader's own trip is not served.
    if f.gegeben
        .reisender
        .as_deref()
        .is_some_and(|x| x.starts_with("Unternehmer"))
    {
        return Err(format!(
            "{s}: the rule data have no traveller; the Kategorie books the employee's Konto, the case is the sole trader's own trip"
        ));
    }
    let Some(e) = &f.erwartet else {
        // Open in the kb: the Kategorie must not book silently.
        return match (f.erwartet_status.as_deref(), &f.grund, &k.nachfrage) {
            (Some("nicht_berechenbar"), Some(_), Some(_)) => Ok(()),
            _ => Err(format!(
                "{s}: open in the kb, but the Kategorie does not ask (nachfrage)"
            )),
        };
    };
    let satz = e.steuersatz.as_ref().and_then(toml::Value::as_str);
    // A payment without Beleg (kb buchfuehrung/eigenbeleg.md, "Ergebnis" and "Folgen für die
    // Software"; § 15 Abs. 1 Satz 1 Nr. 1 Satz 2 UStG): the decision port may propose exactly the
    // Kategorien the catalog books without Vorsteuer; Vorsteuer needs the Rechnung, and § 13b or a
    // Kategorie that asks is the person's decision.
    let ohne_beleg = k
        .steuerschluessel
        .get("0")
        .and_then(|key| r.schluessel.iter().find(|x| &x.schluessel == key))
        .is_some_and(|x| decuma_buchhaltung::kategorie_vorschlag::vorschlagbar(k, x, true, false));
    if ohne_beleg != (e.behandlung == "kein Vorsteuerabzug") {
        return Err(format!(
            "{s}: proposed for a payment without Beleg: {ohne_beleg}, catalog treatment {:?}",
            e.behandlung
        ));
    }
    // Without a fixed rate the Beleg decides: the Kategorie asks, offers the keys and may preselect
    // (kb steuerfreie-und-ermaessigte-eingangsleistungen.md, "Folgen für die Software").
    let offen = e.behandlung == "Vorsteuer nach Beleg" || (e.behandlung == "Vorsteuer aus Rechnung" && satz.is_none());
    if offen {
        if k.nachfrage.is_none() {
            return Err(format!(
                "{s}: the Beleg decides, but the Kategorie does not ask (nachfrage)"
            ));
        }
        let braucht: &[&str] = if e.behandlung == "Vorsteuer nach Beleg" {
            &["VST_19", "VST_KEINE"]
        } else {
            &["VST_7", "VST_19"]
        };
        for b in braucht {
            if !k.steuerschluessel.values().any(|v| v == b) {
                return Err(format!("{s}: keys {:?}, {b} missing", k.steuerschluessel));
            }
        }
        let vor = e.vorschlag.as_deref().map(|v| key(v, None).unwrap_or_default());
        let ist = k
            .vorschlag
            .as_ref()
            .and_then(|r| k.steuerschluessel.get(r))
            .map(String::as_str);
        if vor.is_some() && vor != ist {
            return Err(format!("{s}: preselects {ist:?}, catalog {vor:?}"));
        }
    }
    let soll = if offen {
        k.steuerschluessel
            .values()
            .find(|v| v.starts_with("VST_1"))
            .map(String::as_str)
            .unwrap_or("VST_19")
    } else {
        key(&e.behandlung, satz).ok_or_else(|| format!("treatment {:?} not mapped", e.behandlung))?
    };
    if !k.steuerschluessel.values().any(|v| v == soll) {
        return Err(format!("{s}: keys {:?}, expected {soll}", k.steuerschluessel));
    }
    // The catalog's Steuerschlüssel: one key is the key of the treatment; a sentence names the keys
    // the Kategorie offers under its conditions (by distance, with or without a rate on the Beleg).
    if let Some(t) = &e.steuerschluessel {
        let genannt: Vec<&str> = t
            .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .filter(|w| {
                w.contains('_')
                    && w.chars()
                        .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
            })
            .collect();
        if genannt == [t.as_str()] && t != soll {
            return Err(format!("{s}: key {soll}, catalog {t}"));
        }
        if let Some(x) = genannt.iter().find(|x| !k.steuerschluessel.values().any(|v| v == *x)) {
            return Err(format!("{s}: keys {:?}, catalog names {x}", k.steuerschluessel));
        }
    }
    // § 13b only under a condition (the fee is taxable): the Kategorie asks, preselects nothing and
    // offers the answer without an entry (kat-aus-022, 023).
    if e.behandlung.starts_with("§ 13b") && e.kennzahlen.iter().any(|kz| kz.bedingung.is_some()) {
        let ohne = k.steuerschluessel.values().any(|v| v == "VST_KEINE");
        if k.nachfrage.is_none() || k.vorschlag.is_some() || !ohne {
            return Err(format!(
                "{s}: § 13b only if the fee is taxable: the Kategorie must ask, preselect nothing and offer VST_KEINE"
            ));
        }
        // The tax-free payment service books on its own Konto and position (kat-aus-022, 023).
        let frei = e
            .bei_steuerfreier_zahlungsleistung
            .as_ref()
            .ok_or("bei_steuerfreier_zahlungsleistung")?;
        let nr = text(frei, "konto_skr04");
        let konto = konten
            .iter()
            .find(|x| x.nummer == k.konto_fuer("VST_KEINE"))
            .ok_or("Konto")?;
        let posten: String = konto.posten.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
        let soll_p: String = format!("GuV{}", text(frei, "guv_posten"))
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .collect();
        if konto.nummer != nr || posten != soll_p {
            return Err(format!(
                "{s}: VST_KEINE on {} ({}), catalog {nr} ({soll_p})",
                konto.nummer, konto.posten
            ));
        }
    }
    if satz.is_some_and(|x| x.contains("7 und 19")) && !k.steuerschluessel.values().any(|v| v == "VST_7") {
        return Err(format!("{s}: keys {:?}, VST_7 missing", k.steuerschluessel));
    }
    buchung_pruefen(r, k, konten03, f, e)?;
    let regel = r.schluessel.iter().find(|x| x.schluessel == soll).ok_or("key")?;
    if regel.zusammenfassende_meldung != e.zusammenfassende_meldung {
        return Err(format!(
            "{soll}: Zusammenfassende Meldung {}",
            regel.zusammenfassende_meldung
        ));
    }
    for kz in &e.kennzahlen {
        let Some(nr) = &kz.kz else { continue };
        let rolle = rolle(kz)?;
        let _ = &kz.bedingung;
        // Open in the kb: nothing presents it as settled, the Kategorie asks.
        if kz.status.is_some() {
            if k.nachfrage.is_none() {
                return Err(format!(
                    "{s}: Kz {nr} is open in the kb, but the Kategorie does not ask"
                ));
            }
            continue;
        }
        if !waehlt(r, nr, rolle, soll) {
            return Err(format!(
                "{soll}: Kz {nr} ({rolle}) not selected by the Formulardefinition"
            ));
        }
    }
    // Konto, SKR03 Konto and position: the employee's row where the catalog gives one per traveller
    // (module doc).
    let reisender = match &e.konto_je_reisender {
        None => None,
        Some(v) => Some(
            v.as_array()
                .and_then(|a| a.iter().find(|x| text(x, "reisender").starts_with("Arbeitnehmer")))
                .filter(|x| x.get("skr04").is_some())
                .ok_or_else(|| format!("{s}: the kb names no Konto for the employee's trip"))?,
        ),
    };
    fn feld<'a>(reisender: Option<&'a toml::Value>, x: &str, oben: Option<&'a toml::Value>) -> Option<&'a str> {
        match reisender {
            Some(row) => row.get(x).and_then(toml::Value::as_str),
            None => oben.and_then(toml::Value::as_str),
        }
    }
    let skr04 = feld(reisender, "skr04", e.konto_skr04.as_ref());
    let guv = feld(reisender, "guv_posten", e.guv_posten.as_ref());
    let konto = konten
        .iter()
        .find(|x| x.nummer == k.konto)
        .ok_or_else(|| format!("Konto {} not in the Kontenrahmen", k.konto))?;
    if let Some(nr) = skr04
        && nr != k.konto
    {
        return Err(format!("{s}: Konto {}, catalog {nr}", k.konto));
    }
    if let Some(nr) = feld(reisender, "skr03", e.konto_skr03.as_ref()) {
        skr03_pruefen(konten03, &k.konto, nr).map_err(|x| format!("{s}: {x}"))?;
    }
    // Where the kb names no Konto the number comes from the publisher's SKR04 list for 2026, checked
    // there (kontenrahmen-skr04, nummer_geprueft).
    if skr04.is_none() && !konto.nummer_geprueft && konto.steuerschluessel.is_none() {
        return Err(format!("{s}: Konto {} not checked against the SKR04 list", k.konto));
    }
    if let Some(p) = guv {
        let ist: String = konto.posten.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
        let soll: String = format!("GuV{p}")
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .collect();
        if ist != soll {
            return Err(format!("{s}: GuV position {}, catalog {p}", konto.posten));
        }
    }
    // Last, the amounts of an allowance, computed by the engine of the Betriebsausgaben.
    if let Some(b) = reisender
        .and_then(|row| row.get("betrag"))
        .and_then(toml::Value::as_str)
        .or(e.betrag.as_deref())
    {
        let ist = pauschale(f)?;
        if ist != b.parse().map_err(|_| "betrag")? {
            return Err(format!("{s}: allowance {ist}, catalog {b}"));
        }
    }
    if e.kuerzung_verpflegungspauschale.is_some() {
        return Err(format!(
            "{s}: not built: the reduction of the employee's Verpflegungspauschale for a meal provided"
        ));
    }
    Ok(())
}

/// The allowance of the trip the case gives, for the employee's row: Kilometer with the private car
/// at the rate of the rule data, Verpflegung by the days of the trip
/// (decuma_einkommensteuer::betriebsausgaben::per_diem).
fn pauschale(f: &Fall) -> Result<decuma_core::Betrag, String> {
    use decuma_einkommensteuer::betriebsausgaben::{BusinessTrip, per_diem};
    let inhalt: Vec<serde_json::Value> = crate::inhalte()
        .iter()
        .filter(|v| v.0 == Art::Einkommensteuer && v.1 == "betriebsausgaben")
        .flat_map(|v| v.3.as_array().cloned().unwrap_or_default())
        .collect();
    let p = decuma_einkommensteuer::Parameter::aus_inhalt(2026, &serde_json::Value::Array(inhalt));
    let ergebnis: rust_decimal::Decimal = match (&f.gegeben.fahrt, &f.gegeben.reise) {
        (Some(x), None) => {
            if text(x, "fahrzeug") != "privater Kraftwagen"
                || x.get("fahrt_nachgewiesen").and_then(toml::Value::as_bool) != Some(true)
            {
                return Err("Kilometer only for a private car with a log".into());
            }
            let km = x
                .get("kilometer")
                .and_then(toml::Value::as_integer)
                .ok_or("kilometer")?;
            rust_decimal::Decimal::from(km) * p.d("kfz", "kilometersatz_pkw").map_err(|e| e.to_string())?
        }
        (None, Some(x)) => {
            let zeit = |k: &str| {
                chrono::NaiveDateTime::parse_from_str(&text(x, k), "%Y-%m-%dT%H:%M").map_err(|e| format!("{k}: {e}"))
            };
            if x.get("fruehstueck_gestellt")
                .and_then(toml::Value::as_integer)
                .unwrap_or(0)
                > 0
            {
                return Err(
                    "not built: the reduction of the employee's Verpflegungspauschale for a meal provided".into(),
                );
            }
            let t = BusinessTrip {
                departure: zeit("abreise")?,
                return_at: zeit("rueckkehr")?,
                overnight: x.get("uebernachtungen").and_then(toml::Value::as_integer).unwrap_or(0) > 0,
                abroad: false,
                activity_since: None,
            };
            per_diem(&p, &t)
                .map_err(|e| e.to_string())?
                .map_err(|_| "per_diem asks")?
                .iter()
                .map(|d| d.amount)
                .sum()
        }
        _ => return Err("an allowance needs fahrt or reise".into()),
    };
    ergebnis.to_string().parse().map_err(|_| "Betrag".into())
}

/// One Beleg, a Kategorie per position (kb umsatzsteuer/hotelrechnung-uebernachtung-und-nebenleistungen.md,
/// "Anwendung"): each position's key from its Kategorie at its rate, the Buchung in SKR04 and SKR03,
/// the Kennzahlen of every key and the sum of Kennzahl 66.
fn zeilen_pruefen(
    r: &Regeln,
    kats: &[KategorieRegel],
    konten03: &[KontoRegel],
    f: &Fall,
    e: &Erwartet,
) -> Result<(), String> {
    let positionen = positionen(f)?;
    let mut zeilen = vec![];
    for z in &e.zeilen {
        let s = text(z, "kategorie_schluessel");
        let k = kats
            .iter()
            .rfind(|k| k.schluessel == s)
            .ok_or_else(|| format!("no Kategorie {s}"))?;
        let nr = z.get("position").and_then(toml::Value::as_integer).ok_or("position")?;
        let p = usize::try_from(nr - 1)
            .ok()
            .and_then(|i| positionen.get(i))
            .ok_or("position")?;
        let satz = text(p, "steuersatz");
        let key = k
            .steuerschluessel
            .get(&satz)
            .ok_or_else(|| format!("{s}: no rate {satz}"))?;
        let soll = key_aus(&e.behandlung, &satz)?;
        if *key != text(z, "steuerschluessel") || key != soll {
            return Err(format!(
                "position {nr}: {s} books {key}, catalog {}",
                text(z, "steuerschluessel")
            ));
        }
        let regel = r.schluessel.iter().find(|x| &x.schluessel == key).ok_or("key")?;
        if regel.zusammenfassende_meldung != e.zusammenfassende_meldung {
            return Err(format!(
                "{key}: Zusammenfassende Meldung {}",
                regel.zusammenfassende_meldung
            ));
        }
        for kz in &e.kennzahlen {
            let Some(n) = &kz.kz else { continue };
            if !waehlt(r, n, rolle(kz)?, key) {
                return Err(format!("{key}: Kz {n} not selected by the Formulardefinition"));
            }
        }
        zeilen.push((k, p));
    }
    let ist = gebucht(r, &zeilen)?;
    vergleichen(&ist, &e.buchung_skr04, &e.buchung_skr03, konten03)?;
    if let Some(soll) = &e.kennzahl_66 {
        let summe: decuma_core::Betrag = zeilen
            .iter()
            .filter_map(|(k, p)| {
                let key = k.steuerschluessel.get(&text(p, "steuersatz"))?;
                let regel = r.schluessel.iter().find(|x| &x.schluessel == key)?;
                waehlt(r, "66", "vorsteuer", key).then(|| {
                    decuma_buchhaltung::regeln::steuer_aus_netto(
                        text(p, "netto").parse().unwrap_or_default(),
                        regel.satz.unwrap_or_default(),
                    )
                })
            })
            .sum();
        if summe != soll.parse().map_err(|_| "kennzahl_66")? {
            return Err(format!("Kz 66 {summe}, catalog {soll}"));
        }
    }
    Ok(())
}

fn key_aus(behandlung: &str, satz: &str) -> Result<&'static str, String> {
    key(behandlung, Some(satz)).ok_or_else(|| format!("treatment {behandlung:?} at {satz} not mapped"))
}

fn positionen(f: &Fall) -> Result<&Vec<toml::Value>, String> {
    f.gegeben
        .beleg
        .as_ref()
        .and_then(|b| b.get("positionen"))
        .and_then(toml::Value::as_array)
        .ok_or_else(|| "beleg.positionen".to_string())
}

type Gebucht = BTreeMap<(String, String), decuma_core::Betrag>;

/// The Buchung of positions, each under its Kategorie, summed per side and Konto (SKR04): each
/// position with the key of its rate on the Kategorie's Konto (a Bewirtung split 70 / 30 onto 6640
/// and 6644, decuma_buchhaltung::ausgaben::bewirtung), the Vorsteuer and, where the recipient owes
/// the tax, the tax on the Konten of the key, the liability 3300 with what is owed to the supplier.
fn gebucht(r: &Regeln, zeilen: &[(&KategorieRegel, &toml::Value)]) -> Result<Gebucht, String> {
    use decuma_core::Betrag;
    let mut ist = Gebucht::new();
    let mut add = |seite: &str, konto: &str, b: Betrag| *ist.entry((seite.into(), konto.into())).or_default() += b;
    for (k, p) in zeilen {
        let netto: Betrag = text(p, "netto").parse().map_err(|_| "netto")?;
        let key = k
            .steuerschluessel
            .get(&text(p, "steuersatz"))
            .ok_or("rate of the Kategorie")?;
        let regel = r.schluessel.iter().find(|x| &x.schluessel == key).ok_or("key")?;
        let steuer = decuma_buchhaltung::regeln::steuer_aus_netto(netto, regel.satz.unwrap_or_default());
        if k.schluessel == "bewirtung" {
            let (ab, nicht) = decuma_buchhaltung::ausgaben::bewirtung(netto, Betrag::from(70));
            add("soll", k.konto_fuer(key), ab);
            add("soll", "6644", nicht);
        } else {
            add("soll", k.konto_fuer(key), netto);
        }
        add("soll", regel.konto_vorsteuer.as_deref().unwrap_or("Vorsteuer?"), steuer);
        let empfaenger = regel.steuer_schuldet.as_deref() == Some("empfaenger");
        if empfaenger {
            add("haben", regel.konto_steuer.as_deref().unwrap_or("Steuer?"), steuer);
        }
        add("haben", "3300", if empfaenger { netto } else { netto + steuer });
    }
    Ok(ist)
}

/// The catalog's lines against the Buchung: SKR04 as they stand, SKR03 each through the Konto of the
/// SKR03 list that stands for an SKR04 Konto (`skr04`).
fn vergleichen(
    ist: &Gebucht,
    skr04: &[toml::Value],
    skr03: &[toml::Value],
    konten03: &[KontoRegel],
) -> Result<(), String> {
    let summe = |zeilen: &[toml::Value], uebersetzen: bool| -> Result<Gebucht, String> {
        let mut soll = Gebucht::new();
        for z in zeilen {
            let seite = if z.get("soll").is_some() { "soll" } else { "haben" };
            let b: decuma_core::Betrag = text(z, "betrag").parse().map_err(|_| "betrag")?;
            let mut konto = text(z, seite);
            if uebersetzen {
                konto = konten03
                    .iter()
                    .find(|x| x.nummer == konto)
                    .and_then(|x| x.skr04.clone())
                    .ok_or_else(|| format!("SKR03 {konto} not in the Kontenrahmen or without SKR04 Konto"))?;
            }
            *soll.entry((seite.into(), konto)).or_default() += b;
        }
        Ok(soll)
    };
    for (zeilen, rahmen) in [(skr04, false), (skr03, true)] {
        if zeilen.is_empty() {
            continue;
        }
        let soll = summe(zeilen, rahmen)?;
        if *ist != soll {
            return Err(format!(
                "Buchung {ist:?}, catalog ({}) {soll:?}",
                if rahmen { "SKR03 as SKR04" } else { "SKR04" }
            ));
        }
    }
    Ok(())
}

/// The Buchung of the Beleg's positions under the Kategorie against the catalog's lines (SKR04 and
/// SKR03). The same at 7 percent where the catalog asks.
fn buchung_pruefen(
    r: &Regeln,
    k: &KategorieRegel,
    konten03: &[KontoRegel],
    f: &Fall,
    e: &Erwartet,
) -> Result<(), String> {
    if e.buchung_skr04.is_empty() {
        return Ok(());
    }
    let zeilen: Vec<_> = positionen(f)?.iter().map(|p| (k, p)).collect();
    vergleichen(&gebucht(r, &zeilen)?, &e.buchung_skr04, &e.buchung_skr03, konten03)
        .map_err(|x| format!("{}: {x}", k.schluessel))?;
    if let Some(b7) = &e.bei_7_prozent {
        let key = k.steuerschluessel.get("7").ok_or("no rate 7")?;
        let regel = r.schluessel.iter().find(|x| &x.schluessel == key).ok_or("key")?;
        let ist = (
            k.konto_fuer(key).to_string(),
            regel.konto_vorsteuer.clone().unwrap_or_default(),
            regel.konto_steuer.clone().unwrap_or_default(),
        );
        let soll = (
            text(b7, "konto_skr04"),
            text(b7, "vorsteuer_skr04"),
            text(b7, "umsatzsteuer_skr04"),
        );
        if ist != soll {
            return Err(format!("{key}: Konten {ist:?}, catalog {soll:?}"));
        }
        let kz = text(b7, "kennzahl_bemessungsgrundlage");
        if !waehlt(r, &kz, "basis", key) {
            return Err(format!("{key}: Kz {kz} (basis) not selected by the Formulardefinition"));
        }
    }
    Ok(())
}

/// (cases, passed, failures, known deviations).
pub fn alle(r: &Regeln) -> (usize, usize, Vec<String>, Vec<String>) {
    let kats: Vec<KategorieRegel> = eintraege(Art::Kategorie, "");
    let konten: Vec<KontoRegel> = eintraege(Art::Kontenrahmen, "skr04");
    let konten03: Vec<KontoRegel> = eintraege(Art::Kontenrahmen, "skr03");
    let dir = crate::wurzel().join("tests/cases/katalog/kategorien");
    let liste: crate::katalog::Abweichungen =
        toml::from_str(&std::fs::read_to_string(dir.join("abweichungen.toml")).unwrap()).expect("abweichungen.toml");
    let mut fehler = crate::urteile_pruefen(
        liste
            .abweichung
            .iter()
            .map(|a| (a.id.as_str(), a.urteil.as_str(), a.herleitung.as_str())),
    );
    let mut bekannt: BTreeSet<&str> = liste.abweichung.iter().map(|a| a.id.as_str()).collect();
    let mut dateien: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|x| x.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "toml") && !p.ends_with("abweichungen.toml"))
        .collect();
    dateien.sort();
    let (mut n, mut ok, mut abweichend) = (0, 0, vec![]);
    let mut ids = BTreeSet::new();
    for p in dateien {
        let d: Datei = toml::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap_or_else(|e| panic!("{p:?}: {e}"));
        for v in d.fall {
            n += 1;
            let id = v.get("id").and_then(|x| x.as_str()).unwrap_or_default().to_string();
            let neu = ids.insert(id.clone());
            let res = match v.try_into::<Fall>() {
                Ok(f) => pruefen(r, &kats, &konten, &konten03, &f)
                    .map_err(|e| format!("[{} | {}]: {e}", f.quelle_kb, f.norm)),
                Err(e) => Err(e.to_string()),
            };
            match (res, bekannt.remove(id.as_str())) {
                _ if !neu => fehler.push(format!("{id}: duplicate id")),
                (Ok(()), false) => ok += 1,
                (Err(_), true) => abweichend.push(id),
                (Ok(()), true) => fehler.push(format!("{id}: passes now; remove it from abweichungen.toml")),
                (Err(e), false) => fehler.push(format!("{id} {e}")),
            }
        }
    }
    fehler.extend(
        bekannt
            .iter()
            .map(|id| format!("abweichungen.toml names {id}, which is no case")),
    );
    (n, ok, fehler, abweichend)
}
