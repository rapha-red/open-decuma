//! Formulardefinition "Einkommensteuererklärung 2025" (ADR 0037): the values of the forms as the
//! household enters them in Mein ELSTER, selected from the Angaben and the engine's results. Each
//! value carries its line where a kb document names the line, else the heading of its section
//! (`zeile` none). The computed tax is not a value of the form: the Finanzamt computes it.
//!
//! Lines: kb `einkommensteuer/ueberblick-und-veranlagung.md` (Hauptvordruck), `anlage-n-arbeitnehmer.md`
//! (Anlage N), `sonderausgaben-vorsorge-kinder.md` (Vorsorgeaufwand, Sonderausgaben, Kind,
//! Außergewöhnliche Belastungen), `anlage-r-renten.md` (Anlage R, Vorsorgeaufwand Zeilen 16 und 18),
//! `anlage-v-vermietung.md` (Anlage V), `anlage-s-g-aus-euer.md` (Anlage S und G).

use rust_decimal::Decimal;
use serde::Serialize;

use crate::veranlagung::{AufwandArt, Einkunftsart, Ergebnis, Haushalt, Rente, Traeger, Veranlagungsart};

#[derive(Clone, Debug, PartialEq, Serialize, schemars::JsonSchema)]
pub struct Formularwert {
    /// Stable key of the value in the Meldungsstand: `<anlage>[.<person a|b>][.<objekt n>].<zeile or name>`.
    pub schluessel: String,
    /// Hauptvordruck, N, Vorsorgeaufwand, Sonderausgaben, Kind, Außergewöhnliche Belastungen,
    /// Haushaltsnahe Aufwendungen, V, R, S, G.
    pub anlage: &'static str,
    /// 0 Person A, 1 Person B; none for a joint form.
    pub person: Option<usize>,
    pub objekt: Option<usize>,
    pub zeile: Option<u32>,
    /// The official wording of the line, or the heading of the section where no line is documented.
    pub bezeichnung: &'static str,
    /// As the form expects it: a decimal with a point, a date YYYY-MM-DD, or a text.
    pub wert: String,
    /// kb document the line is read from.
    pub quelle: &'static str,
}

const UEBERBLICK: &str = "einkommensteuer/ueberblick-und-veranlagung.md";
const N: &str = "einkommensteuer/anlage-n-arbeitnehmer.md";
const SA: &str = "einkommensteuer/sonderausgaben-vorsorge-kinder.md";
const R: &str = "einkommensteuer/anlage-r-renten.md";
const V: &str = "einkommensteuer/anlage-v-vermietung.md";
const SG: &str = "einkommensteuer/anlage-s-g-aus-euer.md";

/// Lines of the forms 2025 the kb does not document, so the Formulardefinition leaves them out
/// (the generated list of unsupported cases): (form, lines, reason).
pub const NICHT_UNTERSTUETZT: &[(&str, &str, &str)] = &[
    ("Hauptvordruck", "8 bis 17, 21 bis 29, 30 bis 33", "Personal data and bank account: entered in Mein ELSTER from the master data"),
    ("N", "4 bis 17 außer 5", "Further numbers of the Lohnsteuerbescheinigung: line per number not documented; transmitted by the employer"),
    ("N", "27 bis 83", "Werbungskosten: only the sections are documented, not every single line"),
    ("Vorsorgeaufwand", "4 bis 15, 19 bis 55", "Lines of the employee's contributions not documented one by one; transmitted electronically"),
    ("Kind", "alle", "Lines of the Anlage Kind not documented (two different ranges for Kinderbetreuungskosten)"),
    ("Sonderausgaben", "5 bis 12", "Spenden: only the range is documented"),
    ("Haushaltsnahe Aufwendungen", "alle", "Lines not documented"),
    ("Außergewöhnliche Belastungen", "23 bis 41", "Only the range is documented"),
    ("S", "7 bis 9", "Further freiberufliche Tätigkeit: lines not documented"),
    ("G", "17 bis 41, 53, 54", "Further Mitunternehmer and a second Betrieb for § 35 EStG: lines not documented"),
    ("V", "36 bis 45, 49 bis 54, 79, 84, 88, 89", "Special depreciation, Geldbeschaffungskosten, Renten, Umsatzsteuer, partial reduction: outside the scope"),
    ("KAP, SO, AUS, L, AV, Unterhalt, V-FeWo, V-Sonstige, R-AV/bAV, R-AUS", "alle", "Outside the scope of this Erklärung"),
];

fn betrag(x: Decimal) -> String {
    x.normalize().to_string()
}

fn person_key(i: usize) -> &'static str {
    if i == 0 { "a" } else { "b" }
}

/// The values of the forms for the household's chosen Veranlagungsart. For Einzelveranlagung of
/// spouses each Person's Meldung takes the values with her `person` (and the joint ones).
pub fn werte(h: &Haushalt, e: &Ergebnis) -> Vec<Formularwert> {
    let mut out = vec![];
    let mut add = |anlage, person: Option<usize>, objekt: Option<usize>, zeile: Option<u32>, name: &str, bezeichnung, wert: String, quelle| {
        let mut k = anlage_key(anlage).to_string();
        if let Some(p) = person {
            k.push('.');
            k.push_str(person_key(p));
        }
        if let Some(o) = objekt {
            k.push_str(&format!(".{}", o + 1));
        }
        k.push('.');
        k.push_str(&zeile.map_or(name.to_string(), |z| format!("z{z}{}", if name.is_empty() { String::new() } else { format!(".{name}") })));
        out.push(Formularwert {
            schluessel: k,
            anlage,
            person,
            objekt,
            zeile,
            bezeichnung,
            wert,
            quelle,
        });
    };
    add(
        "Hauptvordruck",
        None,
        None,
        Some(19),
        "",
        "Veranlagungsart",
        match e.gewaehlt {
            Veranlagungsart::Zusammenveranlagung => "Zusammenveranlagung",
            Veranlagungsart::EinzelveranlagungEhegatten => "Einzelveranlagung von Ehegatten",
            Veranlagungsart::Einzelveranlagung => "Einzelveranlagung",
        }
        .into(),
        UEBERBLICK,
    );
    for (pi, p) in h.personen.iter().enumerate() {
        let pp = Some(pi);
        let lohn: Decimal = p.lohn.iter().map(|l| l.bruttoarbeitslohn).sum();
        if !p.lohn.is_empty() {
            add("N", pp, None, Some(5), "", "Bruttoarbeitslohn", betrag(lohn), N);
            if let Some(w) = &p.wege {
                add("N", pp, None, None, "wege.tage", "Wege zwischen Wohnung und erster Tätigkeitsstätte: Arbeitstage", w.arbeitstage.to_string(), N);
                add("N", pp, None, None, "wege.km", "Wege zwischen Wohnung und erster Tätigkeitsstätte: einfache Entfernung in km", w.entfernung_km.to_string(), N);
            }
            if p.tage_zu_hause > 0 {
                add("N", pp, None, Some(58), "", "Tagespauschale: Anzahl der Tage", p.tage_zu_hause.to_string(), N);
            }
            for (name, b, bez) in [
                ("arbeitsmittel", p.arbeitsmittel, "Arbeitsmittel"),
                ("kontofuehrung", p.kontofuehrung, "Weitere Werbungskosten: Kontoführung"),
                ("weitere", p.weitere_werbungskosten, "Weitere Werbungskosten"),
            ] {
                if b != Decimal::ZERO {
                    add("N", pp, None, None, name, bez, betrag(b), N);
                }
            }
            if p.fortbildung != Decimal::ZERO {
                add("N", pp, None, Some(60), "", "Fortbildungskosten", betrag(p.fortbildung), N);
            }
        }
        if p.vorsorge.kv != Decimal::ZERO {
            add("Vorsorgeaufwand", pp, None, Some(16), "", "Beiträge zur Krankenversicherung", betrag(p.vorsorge.kv), R);
        }
        if p.vorsorge.pv != Decimal::ZERO {
            add("Vorsorgeaufwand", pp, None, Some(18), "", "Beiträge zur Pflegeversicherung", betrag(p.vorsorge.pv), R);
        }
        let kist = p.kirchensteuer_gezahlt - p.kirchensteuer_erstattet;
        if kist != Decimal::ZERO {
            add("Sonderausgaben", pp, None, Some(4), "", "Gezahlte Kirchensteuer", betrag(kist), UEBERBLICK);
        }
        for (ri, r) in p.renten.iter().enumerate() {
            let o = Some(ri);
            match r {
                Rente::Basis(b) => {
                    add("R", pp, o, Some(4), "", "Rentenbetrag", betrag(b.jahresbetrag), R);
                    if let Some(a) = b.anpassungsbetrag {
                        add("R", pp, o, Some(5), "", "Rentenanpassungsbetrag", betrag(a), R);
                    }
                    add("R", pp, o, Some(6), "", "Beginn der Rente", b.beginn.to_string(), R);
                }
                Rente::Privat { beginn, jahresbetrag } => {
                    add("R", pp, o, Some(13), "", "Rentenbetrag", betrag(*jahresbetrag), R);
                    add("R", pp, o, Some(14), "", "Beginn der Rente", beginn.to_string(), R);
                }
            }
        }
        let mut erster = [true, true];
        for b in e.betriebe.iter().filter(|b| b.person == pi) {
            let (anlage, i) = match b.einkunftsart {
                Some(Einkunftsart::SelbstaendigeArbeit) => ("S", 0),
                Some(Einkunftsart::Gewerbebetrieb) => ("G", 1),
                _ => continue,
            };
            if erster[i] {
                erster[i] = false;
                add(anlage, pp, None, Some(4), "", "Genaue Bezeichnung der Tätigkeit", b.bezeichnung.clone(), SG);
                add(anlage, pp, None, Some(6), "", "Gewinn", betrag(b.gewinn.trunc()), SG);
            } else if anlage == "G" {
                add(anlage, pp, None, Some(10), "", "Weitere Betriebe: Gewinn", betrag(b.gewinn.trunc()), SG);
            }
            if let Some(g) = &b.gewerbesteuer {
                add("G", pp, None, Some(51), "gewerbeertrag", "Gewerbeertrag", betrag(g.gewerbeertrag), SG);
                add("G", pp, None, Some(51), "freibetrag", "Freibetrag", betrag(g.freibetrag), SG);
                add("G", pp, None, Some(51), "messbetrag", "Gewerbesteuer-Messbetrag", betrag(g.messbetrag), SG);
                add("G", pp, None, Some(52), "hebesatz", "Hebesatz", betrag(g.hebesatz), SG);
                add("G", pp, None, Some(52), "gewerbesteuer", "Tatsächlich zu zahlende Gewerbesteuer", betrag(g.gewerbesteuer), SG);
            }
        }
    }
    for v in &e.anlagen_v {
        for (z, b) in &v.zeilen {
            if *z == 86 {
                continue;
            }
            add("V", None, Some(v.objekt), Some(*z), "", zeile_v(*z), betrag(*b), V);
        }
        for (pi, b) in v.zurechnung.iter().enumerate().take(h.personen.len()) {
            if *b != Decimal::ZERO {
                add("V", Some(pi), Some(v.objekt), Some(86), "", "Zurechnung des Betrags aus Zeile 85", betrag(*b), V);
            }
        }
    }
    let summe = |art: AufwandArt| -> Decimal { h.aufwendungen.iter().filter(|a| a.art == art).map(|a| a.betrag).sum() };
    for (art, anlage, name, bez, q) in [
        (AufwandArt::Kinderbetreuung, "Kind", "kinderbetreuung", "Kinderbetreuungskosten", SA),
        (AufwandArt::Spende, "Sonderausgaben", "spenden", "Zuwendungen (Spenden und Mitgliedsbeiträge)", SA),
        (AufwandArt::Krankheitskosten, "Außergewöhnliche Belastungen", "krankheitskosten", "Andere außergewöhnliche Belastungen: Krankheitskosten", SA),
        (AufwandArt::Handwerker, "Haushaltsnahe Aufwendungen", "handwerker", "Handwerkerleistungen: Arbeitskosten", SA),
        (AufwandArt::HaushaltsnaheDienstleistung, "Haushaltsnahe Aufwendungen", "dienstleistungen", "Haushaltsnahe Dienstleistungen: Arbeitskosten", SA),
        (AufwandArt::Minijob, "Haushaltsnahe Aufwendungen", "minijob", "Haushaltsnahe geringfügige Beschäftigung", SA),
        (AufwandArt::SonstigeVorsorge, "Vorsorgeaufwand", "sonstige", "Weitere sonstige Vorsorgeaufwendungen", SA),
    ] {
        let b = summe(art);
        if b != Decimal::ZERO {
            add(anlage, None, None, None, name, bez, betrag(b), q);
        }
    }
    if h.haelftig && e.gewaehlt == Veranlagungsart::EinzelveranlagungEhegatten && h.aufwendungen.iter().any(|a| a.getragen == Traeger::Gemeinsam) {
        add("Sonstiges", None, None, Some(21), "", "Antrag auf hälftige Aufteilung", "1".into(), "einkommensteuer/zusammenveranlagung.md");
    }
    out
}

fn anlage_key(a: &str) -> &'static str {
    match a {
        "Hauptvordruck" => "est1a",
        "N" => "n",
        "Vorsorgeaufwand" => "vorsorge",
        "Sonderausgaben" => "sa",
        "Kind" => "kind",
        "Außergewöhnliche Belastungen" => "agb",
        "Haushaltsnahe Aufwendungen" => "haushaltsnahe",
        "V" => "v",
        "R" => "r",
        "S" => "s",
        "G" => "g",
        _ => "sonstiges",
    }
}

fn zeile_v(z: u32) -> &'static str {
    match z {
        15 => "Mieteinnahmen für Wohnungen ohne Umlagen",
        20 => "Umlagen, verrechnet mit Erstattungen",
        21 => "Nachzahlungen oder Erstattungen aus der Nebenkostenabrechnung des Vorjahres",
        32 => "Summe der Einnahmen",
        35 => "Absetzung für Abnutzung des Gebäudes",
        48 => "Schuldzinsen",
        55 => "Voll abzuziehende Erhaltungsaufwendungen",
        57 => "Zu verteilende Erhaltungsaufwendungen: Gesamtaufwand",
        60 => "Zu verteilende Erhaltungsaufwendungen: davon in diesem Jahr abzuziehen",
        63 | 66 | 69 | 72 => "Anteil aus verteilten Erhaltungsaufwendungen früherer Jahre",
        75 => "Umgelegte Kosten",
        78 => "Nicht umgelegte Kosten",
        82 => "Sonstige Kosten",
        83 => "Summe der Werbungskosten",
        85 => "Überschuss",
        87 => "Kürzung der Werbungskosten wegen verbilligter Vermietung in Prozent",
        _ => "Anlage V",
    }
}
