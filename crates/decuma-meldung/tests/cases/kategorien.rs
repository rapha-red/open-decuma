//! The ported category catalog of the kb (`tests/cases/katalog/kategorien/`): each plain-language
//! Kategorie of the rule data against the treatment, Kennzahlen, Zusammenfassende Meldung, Konto
//! and GuV position the catalog derives from the kb. The catalog's label is mapped to the
//! Kategorie key here and only here; where the catalog proposes a new label, the rule data must
//! carry it. A case the kb leaves open (`erwartet_status`) needs a Kategorie that asks.

use decuma_buchhaltung::regeln::{KategorieRegel, KontoRegel};
use decuma_regelwerk::Art;
use serde::Deserialize;
use std::collections::BTreeMap;

use crate::regeln::Regeln;

#[derive(Deserialize)]
struct Datei {
    fall: Vec<Fall>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Fall {
    id: String,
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
}

#[derive(Deserialize)]
struct Erwartet {
    behandlung: String,
    #[serde(default)]
    steuersatz: Option<String>,
    /// The treatment the Kategorie preselects ("Vorsteuer nach Beleg").
    #[serde(default)]
    vorschlag: Option<String>,
    kennzahlen: Vec<Kz>,
    zusammenfassende_meldung: bool,
    guv_posten: toml::Value,
    konto_skr04: toml::Value,
    /// The answer "tax-free payment service" of a platform fee: its Konto and position.
    #[serde(default)]
    bei_steuerfreier_zahlungsleistung: Option<toml::Value>,
}

#[derive(Deserialize)]
struct Kz {
    rolle: String,
    #[serde(default)]
    kz: Option<String>,
    /// Only under a condition (a tax shown on the Beleg).
    #[serde(default)]
    bedingung: Option<String>,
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

fn eintraege<T: serde::de::DeserializeOwned>(art: Art) -> Vec<T> {
    let alle = decuma_regelwerk::inhalte(&decuma_regelwerk::eingebaut());
    // Every rule set of the art (Kategorien live in several, Books 4). The catalog names SKR04
    // Konten; another Kontenrahmen is translated through `skr04`.
    let inhalt: Vec<serde_json::Value> = alle
        .into_iter()
        .filter(|v| v.0 == art && (art != Art::Kontenrahmen || v.1 == "skr04"))
        .flat_map(|v| v.3.as_array().cloned().unwrap_or_default())
        .collect();
    serde_json::from_value(serde_json::Value::Array(inhalt)).expect("entries parse")
}

fn pruefen(r: &Regeln, kats: &[KategorieRegel], konten: &[KontoRegel], f: &Fall) -> Result<(), String> {
    if f.klasse.is_empty() || f.quelle_kb.is_empty() || f.norm.is_empty() {
        return Err("klasse, quelle_kb and norm are required".into());
    }
    let label = &f.gegeben.kategorie;
    let s = schluessel(label).ok_or_else(|| format!("no Kategorie mapped for {label:?}"))?;
    let k = kats
        .iter()
        .find(|k| k.schluessel == s)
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
    let Some(e) = &f.erwartet else {
        // Open in the kb: the Kategorie must not book silently.
        return match (f.erwartet_status.as_deref(), &f.grund, &k.nachfrage) {
            (Some("nicht_berechenbar"), Some(_), Some(_)) => Ok(()),
            _ => Err(format!(
                "{s}: open in the kb, but the Kategorie does not ask (nachfrage)"
            )),
        };
    };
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
    let offen =
        e.behandlung == "Vorsteuer nach Beleg" || (e.behandlung == "Vorsteuer aus Rechnung" && e.steuersatz.is_none());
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
        key(&e.behandlung, e.steuersatz.as_deref()).ok_or_else(|| format!("treatment {:?} not mapped", e.behandlung))?
    };
    if !k.steuerschluessel.values().any(|v| v == soll) {
        return Err(format!("{s}: keys {:?}, expected {soll}", k.steuerschluessel));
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
        let nr = frei
            .get("konto_skr04")
            .and_then(toml::Value::as_str)
            .unwrap_or_default();
        let konto = konten
            .iter()
            .find(|x| x.nummer == k.konto_fuer("VST_KEINE"))
            .ok_or("Konto")?;
        let posten: String = konto.posten.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
        let soll_p: String = format!(
            "GuV{}",
            frei.get("guv_posten").and_then(toml::Value::as_str).unwrap_or_default()
        )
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
    let regel = r.schluessel.iter().find(|x| x.schluessel == soll).ok_or("key")?;
    if regel.zusammenfassende_meldung != e.zusammenfassende_meldung {
        return Err(format!(
            "{soll}: Zusammenfassende Meldung {}",
            regel.zusammenfassende_meldung
        ));
    }
    for kz in &e.kennzahlen {
        let Some(nr) = &kz.kz else { continue };
        let rolle = match kz.rolle.as_str() {
            "Bemessungsgrundlage" => "basis",
            "Steuer" => "steuer",
            "Vorsteuer" => "vorsteuer",
            x => return Err(format!("role {x}")),
        };
        let _ = &kz.bedingung;
        let feld = r.def.felder.iter().find(|x| x.kennzahl.as_deref() == Some(nr.as_str()));
        let trifft = feld.is_some_and(|x| {
            x.auswahl
                .iter()
                .any(|a| a.rolle == rolle && a.schluessel.iter().any(|y| y == soll))
                || x.aus.is_some() && rolle == "steuer"
        });
        if !trifft {
            return Err(format!(
                "{soll}: Kz {nr} ({rolle}) not selected by the Formulardefinition"
            ));
        }
    }
    let konto = konten
        .iter()
        .find(|x| x.nummer == k.konto)
        .ok_or_else(|| format!("Konto {} not in the Kontenrahmen", k.konto))?;
    if let Some(nr) = e.konto_skr04.as_str()
        && nr != k.konto
    {
        return Err(format!("{s}: Konto {}, catalog {nr}", k.konto));
    }
    // Where the kb names no Konto the number comes from the publisher's SKR04 list for 2026, checked
    // there (kontenrahmen-skr04, nummer_geprueft).
    if e.konto_skr04.as_str().is_none() && !konto.nummer_geprueft && konto.steuerschluessel.is_none() {
        return Err(format!("{s}: Konto {} not checked against the SKR04 list", k.konto));
    }
    if let Some(p) = e.guv_posten.as_str() {
        let ist: String = konto.posten.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
        let soll: String = format!("GuV{p}")
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .collect();
        if ist != soll {
            return Err(format!("{s}: GuV position {}, catalog {p}", konto.posten));
        }
    }
    Ok(())
}

/// (cases, passed, failures).
pub fn alle(r: &Regeln) -> (usize, usize, Vec<String>) {
    let kats: Vec<KategorieRegel> = eintraege(Art::Kategorie);
    let konten: Vec<KontoRegel> = eintraege(Art::Kontenrahmen);
    let dir = crate::wurzel().join("tests/cases/katalog/kategorien");
    let mut dateien: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|x| x.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "toml"))
        .collect();
    dateien.sort();
    let (mut n, mut ok, mut fehler) = (0, 0, vec![]);
    let mut ids = BTreeMap::new();
    for p in dateien {
        let d: Datei = toml::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap_or_else(|e| panic!("{p:?}: {e}"));
        for f in d.fall {
            n += 1;
            let r = if ids.insert(f.id.clone(), ()).is_some() {
                Err("duplicate id".into())
            } else {
                pruefen(r, &kats, &konten, &f)
            };
            match r {
                Ok(()) => ok += 1,
                Err(e) => fehler.push(format!("{} [{} | {}]: {e}", f.id, f.quelle_kb, f.norm)),
            }
        }
    }
    (n, ok, fehler)
}
