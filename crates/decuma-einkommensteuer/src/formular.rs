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

use crate::veranlagung::{
    AufwandArt, Einkunftsart, EntryLine, Ergebnis, Haushalt, Rente, Traeger, Veranlagungsart, entry_line,
};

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
    /// Entered by the person on a line of a topic Decuma does not compute ("von dir eingetragen").
    pub own_entry: bool,
    // The kb document the line is read from: internal (ADR 0039), never serialised.
    #[serde(skip_serializing)]
    #[schemars(skip)]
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
    (
        "Hauptvordruck",
        "8 bis 17, 21 bis 29, 30 bis 33",
        "Personal data and bank account: entered in Mein ELSTER from the master data",
    ),
    (
        "N",
        "4 bis 17 außer 5",
        "Further numbers of the Lohnsteuerbescheinigung: line per number not documented; transmitted by the employer",
    ),
    (
        "N",
        "27 bis 83",
        "Werbungskosten: only the sections are documented, not every single line",
    ),
    (
        "Vorsorgeaufwand",
        "4 bis 15, 19 bis 55",
        "Lines of the employee's contributions not documented one by one; transmitted electronically",
    ),
    (
        "Kind",
        "alle",
        "Lines of the Anlage Kind not documented (two different ranges for Kinderbetreuungskosten)",
    ),
    ("Sonderausgaben", "5 bis 12", "Spenden: only the range is documented"),
    ("Haushaltsnahe Aufwendungen", "alle", "Lines not documented"),
    (
        "Außergewöhnliche Belastungen",
        "23 bis 41",
        "Only the range is documented",
    ),
    ("S", "7 bis 9", "Further freiberufliche Tätigkeit: lines not documented"),
    (
        "G",
        "17 bis 41, 53, 54",
        "Further Mitunternehmer and a second Betrieb for § 35 EStG: lines not documented",
    ),
    (
        "V",
        "36 bis 45, 49 bis 54, 79, 84, 88, 89",
        "Special depreciation, Geldbeschaffungskosten, Renten, Umsatzsteuer, partial reduction: outside the scope",
    ),
    (
        "SO, AUS, L, AV, Unterhalt, V-FeWo, V-Sonstige, R-AUS",
        "alle",
        "Outside the scope of this Erklärung (the topics of veranlagung::NOT_COMPUTED name where they go)",
    ),
];

fn betrag(x: Decimal) -> String {
    x.normalize().to_string()
}

fn person_key(i: usize) -> &'static str {
    if i == 0 { "a" } else { "b" }
}

/// Shared Mietobjekt under Einzelveranlagung of spouses: how each declares a share is not settled.
pub const V_GETEILT: crate::Offen = crate::offen(
    "anlage_v_geteilt",
    crate::OffenArt::Freigabe,
    "Die vermietete Wohnung gehört euch beiden, und ihr wählt die Einzelveranlagung. Tragt die Anlage V dann in Mein ELSTER selbst ein.",
    "You own the let flat together and choose separate assessment. Enter the Anlage V in Mein ELSTER yourselves then.",
);

/// The values of the forms for the household's chosen Veranlagungsart (`fuer` none), or for the
/// Meldung of one Person under Einzelveranlagung of spouses (`fuer` = her index): her own values and
/// her share of the joint costs (half each with the Antrag, else what she bore; § 26a Abs. 2 EStG).
pub fn werte(h: &Haushalt, e: &Ergebnis) -> Vec<Formularwert> {
    werte_fuer(h, e, None)
}

pub fn werte_fuer(h: &Haushalt, e: &Ergebnis, fuer: Option<usize>) -> Vec<Formularwert> {
    let mein = |p: usize| fuer.is_none_or(|f| f == p);
    let mut out = vec![];
    let mut add = |anlage,
                   person: Option<usize>,
                   objekt: Option<usize>,
                   zeile: Option<u32>,
                   name: &str,
                   bezeichnung,
                   wert: String,
                   quelle| {
        let mut k = anlage_key(anlage).to_string();
        if let Some(p) = person {
            k.push('.');
            k.push_str(person_key(p));
        }
        if let Some(o) = objekt {
            k.push_str(&format!(".{}", o + 1));
        }
        k.push('.');
        k.push_str(&zeile.map_or(name.to_string(), |z| {
            format!(
                "z{z}{}",
                if name.is_empty() {
                    String::new()
                } else {
                    format!(".{name}")
                }
            )
        }));
        out.push(Formularwert {
            schluessel: k,
            anlage,
            person,
            objekt,
            zeile,
            bezeichnung,
            wert,
            quelle,
            own_entry: false,
        });
    };
    let haupt = (
        "Hauptvordruck",
        match e.gewaehlt {
            Veranlagungsart::Zusammenveranlagung => "Zusammenveranlagung",
            Veranlagungsart::EinzelveranlagungEhegatten => "Einzelveranlagung von Ehegatten",
            Veranlagungsart::Einzelveranlagung => "Einzelveranlagung",
        }
        .to_string(),
        UEBERBLICK,
    );
    add(haupt.0, None, None, Some(19), "", "Veranlagungsart", haupt.1, haupt.2);
    for (pi, p) in h.personen.iter().enumerate() {
        if !mein(pi) {
            continue;
        }
        let pp = Some(pi);
        let lohn: Decimal = p.lohn.iter().map(|l| l.bruttoarbeitslohn).sum();
        if !p.lohn.is_empty() {
            add("N", pp, None, Some(5), "", "Bruttoarbeitslohn", betrag(lohn), N);
            if let Some(w) = &p.wege {
                add(
                    "N",
                    pp,
                    None,
                    None,
                    "wege.tage",
                    "Wege zwischen Wohnung und erster Tätigkeitsstätte: Arbeitstage",
                    w.arbeitstage.to_string(),
                    N,
                );
                add(
                    "N",
                    pp,
                    None,
                    None,
                    "wege.km",
                    "Wege zwischen Wohnung und erster Tätigkeitsstätte: einfache Entfernung in km",
                    w.entfernung_km.to_string(),
                    N,
                );
            }
            if p.tage_zu_hause > 0 {
                add(
                    "N",
                    pp,
                    None,
                    Some(58),
                    "",
                    "Tagespauschale: Anzahl der Tage",
                    p.tage_zu_hause.to_string(),
                    N,
                );
            }
            for (name, b, bez) in [
                ("arbeitsmittel", p.arbeitsmittel, "Arbeitsmittel"),
                ("kontofuehrung", p.kontofuehrung, "Weitere Werbungskosten: Kontoführung"),
                ("weitere", p.weitere_werbungskosten, "Weitere Werbungskosten"),
                ("union_dues", p.union_dues, "Gewerkschaftsbeiträge"),
            ] {
                if b != Decimal::ZERO {
                    add("N", pp, None, None, name, bez, betrag(b), N);
                }
            }
            if p.fortbildung != Decimal::ZERO {
                add(
                    "N",
                    pp,
                    None,
                    Some(60),
                    "",
                    "Fortbildungskosten",
                    betrag(p.fortbildung),
                    N,
                );
            }
        }
        if p.vorsorge.kv != Decimal::ZERO {
            add(
                "Vorsorgeaufwand",
                pp,
                None,
                Some(16),
                "",
                "Beiträge zur Krankenversicherung",
                betrag(p.vorsorge.kv),
                R,
            );
        }
        if p.vorsorge.pv != Decimal::ZERO {
            add(
                "Vorsorgeaufwand",
                pp,
                None,
                Some(18),
                "",
                "Beiträge zur Pflegeversicherung",
                betrag(p.vorsorge.pv),
                R,
            );
        }
        // Line 4 holds the Kirchensteuer withheld with the Lohnsteuer as well as what was paid besides
        // it, including the Kirchensteuer on Kapitalerträge taxed at the normal rate (ERiC rule
        // 101180001 of E10 2025, Anleitung zur Anlage Sonderausgaben), apart from what was refunded.
        let gezahlt = p.kirchensteuer_gezahlt + p.lohn.iter().map(|l| l.kirchensteuer).sum::<Decimal>();
        for (name, b, bez) in [
            ("gezahlt", gezahlt, "Gezahlte Kirchensteuer"),
            ("erstattet", p.kirchensteuer_erstattet, "Erstattete Kirchensteuer"),
        ] {
            if b != Decimal::ZERO {
                add("Sonderausgaben", pp, None, Some(4), name, bez, betrag(b), UEBERBLICK);
            }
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
                add(
                    anlage,
                    pp,
                    None,
                    Some(4),
                    "",
                    "Genaue Bezeichnung der Tätigkeit",
                    b.bezeichnung.clone(),
                    SG,
                );
                add(anlage, pp, None, Some(6), "", "Gewinn", betrag(b.gewinn.trunc()), SG);
            } else if anlage == "G" {
                add(
                    anlage,
                    pp,
                    None,
                    Some(10),
                    "",
                    "Weitere Betriebe: Gewinn",
                    betrag(b.gewinn.trunc()),
                    SG,
                );
            }
            if let Some(g) = &b.gewerbesteuer {
                add(
                    "G",
                    pp,
                    None,
                    Some(51),
                    "gewerbeertrag",
                    "Gewerbeertrag",
                    betrag(g.gewerbeertrag),
                    SG,
                );
                add(
                    "G",
                    pp,
                    None,
                    Some(51),
                    "freibetrag",
                    "Freibetrag",
                    betrag(g.freibetrag),
                    SG,
                );
                add(
                    "G",
                    pp,
                    None,
                    Some(51),
                    "messbetrag",
                    "Gewerbesteuer-Messbetrag",
                    betrag(g.messbetrag),
                    SG,
                );
                add("G", pp, None, Some(52), "hebesatz", "Hebesatz", betrag(g.hebesatz), SG);
                add(
                    "G",
                    pp,
                    None,
                    Some(52),
                    "gewerbesteuer",
                    "Tatsächlich zu zahlende Gewerbesteuer",
                    betrag(g.gewerbesteuer),
                    SG,
                );
            }
        }
    }
    for v in &e.anlagen_v {
        let anteil_a = h.mietobjekte[v.objekt].anteil_a_prozent;
        let eigentuemer = if anteil_a == Decimal::ONE_HUNDRED {
            Some(0)
        } else if anteil_a == Decimal::ZERO {
            Some(1)
        } else {
            None
        };
        if let Some(f) = fuer
            && eigentuemer != Some(f)
        {
            continue;
        }
        for (z, b) in &v.zeilen {
            if *z == 86 {
                continue;
            }
            add("V", None, Some(v.objekt), Some(*z), "", zeile_v(*z), betrag(*b), V);
        }
        for (pi, b) in v.zurechnung.iter().enumerate().take(h.personen.len()) {
            if *b != Decimal::ZERO && mein(pi) {
                add(
                    "V",
                    Some(pi),
                    Some(v.objekt),
                    Some(86),
                    "",
                    "Zurechnung des Betrags aus Zeile 85",
                    betrag(*b),
                    V,
                );
            }
        }
    }
    let anteil = |t: Traeger| -> Decimal {
        match (fuer, t) {
            (None, _) => Decimal::ONE,
            (Some(_), Traeger::Gemeinsam) => Decimal::new(5, 1),
            (Some(0), Traeger::A) | (Some(1), Traeger::B) => Decimal::ONE,
            _ => Decimal::ZERO,
        }
    };
    // One value per child, recipient and kind of insurance: each goes to its own line or Anlage Kind.
    // A cost without that detail keeps the plain key; the official data set cannot place it.
    let mut summen: Vec<(AufwandArt, Option<usize>, String, Decimal)> = vec![];
    for a in &h.aufwendungen {
        let unter = match a.art {
            AufwandArt::Spende => a.recipient.map(snake),
            AufwandArt::SonstigeVorsorge => a.insurance.map(snake),
            _ => None,
        };
        let objekt = (a.art == AufwandArt::Kinderbetreuung).then_some(a.kind).flatten();
        let b = a.betrag * anteil(a.getragen);
        match summen
            .iter_mut()
            .find(|s| s.0 == a.art && s.1 == objekt && s.2 == unter.clone().unwrap_or_default())
        {
            Some(s) => s.3 += b,
            None => summen.push((a.art, objekt, unter.unwrap_or_default(), b)),
        }
    }
    for (art, anlage, name, bez, q) in [
        (
            AufwandArt::Kinderbetreuung,
            "Kind",
            "kinderbetreuung",
            "Kinderbetreuungskosten",
            SA,
        ),
        (
            AufwandArt::Spende,
            "Sonderausgaben",
            "spenden",
            "Zuwendungen (Spenden und Mitgliedsbeiträge)",
            SA,
        ),
        (
            AufwandArt::Krankheitskosten,
            "Außergewöhnliche Belastungen",
            "krankheitskosten",
            "Andere außergewöhnliche Belastungen: Krankheitskosten",
            SA,
        ),
        (
            AufwandArt::Handwerker,
            "Haushaltsnahe Aufwendungen",
            "handwerker",
            "Handwerkerleistungen: Arbeitskosten",
            SA,
        ),
        (
            AufwandArt::HaushaltsnaheDienstleistung,
            "Haushaltsnahe Aufwendungen",
            "dienstleistungen",
            "Haushaltsnahe Dienstleistungen: Arbeitskosten",
            SA,
        ),
        (
            AufwandArt::Minijob,
            "Haushaltsnahe Aufwendungen",
            "minijob",
            "Haushaltsnahe geringfügige Beschäftigung",
            SA,
        ),
        (
            AufwandArt::SonstigeVorsorge,
            "Vorsorgeaufwand",
            "sonstige",
            "Weitere sonstige Vorsorgeaufwendungen",
            SA,
        ),
    ] {
        for (_, objekt, unter, b) in summen.iter().filter(|s| s.0 == art) {
            if *b != Decimal::ZERO {
                let name = if unter.is_empty() {
                    name.to_string()
                } else {
                    format!("{name}.{unter}")
                };
                // The key keeps its name (the line number would change it); the label names the line.
                let bez = bezeichnung_nach_art(unter).unwrap_or(bez);
                add(anlage, None, *objekt, None, &name, bez, betrag(*b), q);
            }
        }
    }
    if h.haelftig
        && e.gewaehlt == Veranlagungsart::EinzelveranlagungEhegatten
        && h.aufwendungen.iter().any(|a| a.getragen == Traeger::Gemeinsam)
    {
        add(
            "Sonstiges",
            None,
            None,
            Some(21),
            "",
            "Antrag auf hälftige Aufteilung",
            "1".into(),
            "einkommensteuer/zusammenveranlagung.md",
        );
    }
    // Anlage KAP as computed (kb anlage-kap.md, "Steuerbescheinigung und Zeilen"): per Person of the
    // computation that files her Meldung; the Anträge as "Ja" (the data set writes the field as 1).
    let rechnungen: Vec<&crate::veranlagung::Rechnung> = match e.gewaehlte() {
        Some(r) => vec![r],
        None => e.einzeln.iter().collect(),
    };
    for kp in rechnungen
        .iter()
        .filter_map(|r| r.kapital.as_ref())
        .flat_map(|k| &k.personen)
        .filter(|kp| mein(kp.person))
    {
        let antraege = kp
            .antraege
            .iter()
            .filter(|(_, b)| **b)
            .map(|(z, _)| (z, "Ja".to_string()));
        let mut zeilen: Vec<(&String, String)> =
            antraege.chain(kp.zeilen.iter().map(|(z, b)| (z, betrag(*b)))).collect();
        zeilen.sort_by_key(|(z, _)| z.parse::<u32>().unwrap_or(0));
        for (z, wert) in zeilen {
            out.push(Formularwert {
                schluessel: format!("kap.{}.z{z}", person_key(kp.person)),
                anlage: "KAP",
                person: Some(kp.person),
                objekt: None,
                zeile: z.parse().ok(),
                bezeichnung: crate::kapital::zeile_text(z),
                wert,
                quelle: "einkommensteuer/anlage-kap.md",
                own_entry: false,
            });
        }
    }
    // Own entries of a topic answered with yes, summed per Person and line (several brokers add up).
    let mut eigene: std::collections::BTreeMap<(usize, &str, usize), (Decimal, &EntryLine)> = Default::default();
    for o in &h.own_entries {
        let Some((n, l)) = entry_line(&o.form, &o.line) else {
            continue;
        };
        if mein(o.person) && crate::veranlagung::topic_not_computed(h, n.topic) {
            // In the order of the topic's line list (26a after 26).
            let i = n
                .entry_lines
                .iter()
                .position(|x| std::ptr::eq(x, l))
                .unwrap_or_default();
            eigene.entry((o.person, l.form, i)).or_insert((Decimal::ZERO, l)).0 += o.amount;
        }
    }
    for ((pi, form, _), (b, l)) in eigene {
        let line = l.line;
        // A line Decuma computes as well (lines 17 to 23 of the Anlage KAP) holds the sum.
        let schluessel = format!("{form}.{}.z{line}", person_key(pi));
        if let Some(w) = out.iter_mut().find(|w| w.schluessel == schluessel) {
            w.wert = betrag(w.wert.parse::<Decimal>().unwrap_or_default() + b);
            continue;
        }
        out.push(Formularwert {
            schluessel: format!("{form}.{}.z{line}", person_key(pi)),
            anlage: match form {
                "kap" => "KAP",
                "n" => "N",
                "est1a" => "Hauptvordruck",
                _ => "R-AV/bAV",
            },
            person: Some(pi),
            objekt: None,
            zeile: line.parse().ok(),
            // `zeile` holds numbers only: a line such as 26a names itself in the wording.
            // ponytail: one such line today; a `line` text field when a second comes.
            bezeichnung: match (form, line) {
                ("kap", "26a") => "Prozess- und Verzugszinsen (Zeile 26a)",
                _ => l.label,
            },
            wert: betrag(b),
            quelle: if form == "kap" {
                "einkommensteuer/anlage-kap.md"
            } else {
                "einkommensteuer/interview-merkmale-und-fragen.md"
            },
            own_entry: true,
        });
    }
    out
}

/// The label of a Spende by recipient (Anlage Sonderausgaben 2025, lines 5 to 8) and of a weitere
/// sonstige Vorsorgeaufwendung by insurance (Anlage Vorsorgeaufwand 2025, lines 44 to 48).
fn bezeichnung_nach_art(unter: &str) -> Option<&'static str> {
    Some(match unter {
        "germany" => "Zuwendungen für steuerbegünstigte Zwecke an Empfänger im Inland",
        "eu_eea" => "Zuwendungen für steuerbegünstigte Zwecke an Empfänger im EU-/EWR-Ausland",
        "political_party" => "Mitgliedsbeiträge und Spenden an politische Parteien",
        "voters_association" => "Mitgliedsbeiträge und Spenden an unabhängige Wählervereinigungen",
        "unemployment" => "Beiträge zu Versicherungen gegen Arbeitslosigkeit",
        "disability" => "Beiträge zu Erwerbs- und Berufsunfähigkeitsversicherungen",
        "accident_liability_risk" => "Beiträge zu Unfall-, Haftpflicht- und Risikoversicherungen",
        "pension_with_capital_option_before2005" => {
            "Rentenversicherungen mit Kapitalwahlrecht und Kapitallebensversicherungen (Beginn vor 2005)"
        }
        "pension_before2005" => "Rentenversicherungen ohne Kapitalwahlrecht (Beginn vor 2005)",
        _ => return None,
    })
}

/// The serde name of a unit enum value (`eu_eea`).
fn snake<T: Serialize>(v: T) -> String {
    serde_json::to_value(v)
        .ok()
        .and_then(|v| v.as_str().map(String::from))
        .unwrap_or_default()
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
