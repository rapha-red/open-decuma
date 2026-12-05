//! Geringwertige Wirtschaftsgüter and Sammelposten (Books 4 block 3, verdict 5a; kb
//! buchfuehrung/hardware-gwg-nutzungsdauer.md, § 6 Abs. 2 and 2a EStG): how an acquisition is
//! treated by its net cost and the choice of the year, and the yearly dissolution of the pools.
//! The limits are rule data (`grenze` `gwg`). And the question before a line that may be such an
//! acquisition is proposed as an expense (`asset_guard`).

use crate::eingang::{Feld, PositionFelder, ZeileFelder, Zustand};
use crate::erfassung::BelegdatenEingabe;
use decuma_commands::{Ctx, Error};
use decuma_core::{Betrag, Uuid};
use rust_decimal::RoundingStrategy;
use serde_json::{Value, json};

/// The limits of the year (rule data `grenze` `gwg`), each included.
#[derive(Debug, Clone, Copy)]
pub struct Grenzen {
    pub aufwand: Betrag,
    pub gwg: Betrag,
    pub sammelposten: Betrag,
    /// The rounding of a fifth (entry `rundung_fuenftel`).
    pub rundung: Rundung,
}

/// The rounding of a fifth of a Sammelposten (a parameter, no source gives one).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rundung {
    /// To the cent, half away from zero (the default).
    Kaufmaennisch,
    /// Cut to the cent.
    Abgeschnitten,
}

impl Rundung {
    pub fn aus(wert: &str) -> Option<Self> {
        match wert {
            "kaufmaennisch" => Some(Rundung::Kaufmaennisch),
            "abgeschnitten" => Some(Rundung::Abgeschnitten),
            _ => None,
        }
    }
}

/// The choice of the Wirtschaftsjahr for every asset above the expense limit up to the pool
/// limit (§ 6 Abs. 2a Satz 5 EStG: one choice for all assets of the year).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wahl {
    Sofortabzug,
    Sammelposten,
}

/// The treatment of one acquisition, with its Konten in SKR04 (asset, expense).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Behandlung {
    /// Up to the expense limit: an expense of its kind.
    Aufwand,
    /// GWG: asset 0670, written off in full in the year of acquisition on 6260.
    Gwg,
    /// Into the pool of the year: 0675, dissolved by one fifth per year on 6264.
    Sammelposten,
    /// An ordinary asset with Absetzung für Abnutzung.
    Anlage,
}

impl Behandlung {
    /// (asset Konto, expense Konto) in SKR04, kb section "Konten und Buchung in SKR04 und SKR03".
    pub fn konten(self) -> Option<(&'static str, &'static str)> {
        match self {
            Behandlung::Gwg => Some(("0670", "6260")),
            Behandlung::Sammelposten => Some(("0675", "6264")),
            Behandlung::Aufwand | Behandlung::Anlage => None,
        }
    }
}

/// The cost of one acquisition (kb buchfuehrung/hardware-gwg-nutzungsdauer.md, "Folgen für die
/// Software"). The limits are held against the Nettowert: the price without any Vorsteuer it
/// contains, deductible or not (§ 6 Abs. 2 Satz 1 EStG; R 9b Abs. 2 Satz 1 und 2 EStR). Booked,
/// written off or put into the pool are the Anschaffungskosten: with the Vorsteuer that is not
/// deductible (§ 9b Abs. 1 EStG; R 9b Abs. 1 Satz 1 EStR).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Kosten {
    pub nettowert: Betrag,
    pub anschaffungskosten: Betrag,
}

impl Kosten {
    /// A price that contains no Vorsteuer, or whose Vorsteuer is deducted: both are the price.
    pub fn netto(b: Betrag) -> Self {
        Kosten {
            nettowert: b,
            anschaffungskosten: b,
        }
    }
}

/// A line that is a purchase itself: its base line, or a line posted without a key; not a tax line.
pub fn kauf(rolle: Option<&str>) -> bool {
    matches!(rolle, None | Some("basis"))
}

/// The Kosten of the purchase line `i` among the Soll lines of a Buchung in their order (Konto,
/// amount, role): the line, plus the Vorsteuer that is not deductible booked on its Konto after it
/// (journal::ableiten) up to the next purchase line (§ 9b Abs. 1 EStG; R 9b Abs. 1 Satz 1 EStR).
/// One line is one Wirtschaftsgut: the limits hold per asset (§ 6 Abs. 2 Satz 1 EStG).
pub fn kosten_der_zeile(zeilen: &[(String, Betrag, Option<String>)], i: usize) -> Kosten {
    let (konto, basis, _) = &zeilen[i];
    let nicht_abziehbar: Betrag = zeilen[i + 1..]
        .iter()
        .take_while(|z| !kauf(z.2.as_deref()))
        .filter(|z| &z.0 == konto && z.2.as_deref() == Some("nicht_abziehbar"))
        .map(|z| z.1)
        .sum();
    Kosten {
        nettowert: *basis,
        anschaffungskosten: *basis + nicht_abziehbar,
    }
}

/// The highest rate of the Steuerschlüssel of a Kontenplan: no invoice shows more tax.
pub fn hoechster_satz(plan: &crate::journal::Plan) -> Betrag {
    plan.schluessel.iter().filter_map(|r| r.satz).max().unwrap_or_default()
}

/// What is wrong with the tax an invoice shows on a line without a rate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Steuerangabe {
    /// Not given, and the treatment depends on it.
    Fehlt,
    /// Below 0 or above the tax at the highest rate.
    Unmoeglich,
}

/// The Kosten of a line booked without a rate (a Mandant without Vorsteuerabzug, or a price with
/// no tax shown): the Nettowert is the price without the tax the invoice shows (R 9b Abs. 2 Satz 1
/// und 2 EStR), at most the tax at `satz`, the highest rate. Unknown, the price is the Nettowert
/// only where the treatment is the same at every possible tax; else it is asked.
pub fn ohne_satz(
    k: Kosten,
    steuer: Option<Betrag>,
    satz: Betrag,
    art: Option<&Anlageart>,
    g: &Grenzen,
) -> Result<Kosten, Steuerangabe> {
    let hoechstens = crate::regeln::steuer_aus_brutto(k.nettowert, satz);
    let ohne = |s: Betrag| Kosten {
        nettowert: k.nettowert - s,
        ..k
    };
    match steuer {
        Some(s) if s < Betrag::ZERO || s > hoechstens => Err(Steuerangabe::Unmoeglich),
        Some(s) => Ok(ohne(s)),
        None => {
            let klasse = |k: Kosten| {
                let mit = |w| match art {
                    Some(a) => einordnen_art(a, k, Some(w), g),
                    None => einordnen(k, Some(w), g),
                };
                (k.nettowert > g.aufwand, mit(Wahl::Sofortabzug), mit(Wahl::Sammelposten))
            };
            if klasse(k) == klasse(ohne(hoechstens)) {
                Ok(k)
            } else {
                Err(Steuerangabe::Fehlt)
            }
        }
    }
}

/// The refusal for a tax shown that is missing or impossible; `zeile` the line of a capture,
/// `feld` the input that takes it.
pub fn steuerangabe_fehler(zeile: Option<usize>, feld: &str, e: Steuerangabe) -> decuma_commands::Error {
    let (en, de) = zeile.map_or((String::new(), String::new()), |n| {
        (format!("line {n}: "), format!("Zeile {n}: "))
    });
    match e {
        Steuerangabe::Fehlt => decuma_commands::validation(
            format!("{en}the GWG limits count the price without the tax the invoice shows (R 9b Abs. 2 EStR); give {feld} (0 if it shows none)"),
            format!("{de}Für die Grenzen der geringwertigen Wirtschaftsgüter zählt der Preis ohne die ausgewiesene Steuer. Gib an, wie viel Steuer die Rechnung ausweist (0, wenn keine)."),
        )
        .next(format!("Give {feld} as the invoice shows it."))
        .next_de("Ausgewiesene Steuer der Rechnung angeben"),
        Steuerangabe::Unmoeglich => decuma_commands::validation(
            format!("{en}{feld} must lie between 0 and the tax at the highest rate"),
            format!("{de}Die ausgewiesene Steuer muss zwischen 0 und der Steuer zum höchsten Steuersatz liegen."),
        ),
    }
}

/// The treatment of an acquisition of an abnutzbares bewegliches, selbständig nutzbares asset by
/// its Nettowert. Between the expense limit and the pool limit the choice of the year decides;
/// without it the product asks (Err) and books only the acquisition. Selbständige Nutzbarkeit and
/// private co-use are the person's answers, asked before.
pub fn einordnen(k: Kosten, wahl: Option<Wahl>, g: &Grenzen) -> Result<Behandlung, &'static str> {
    let netto = k.nettowert;
    if netto <= g.aufwand {
        return Ok(Behandlung::Aufwand);
    }
    if netto > g.sammelposten {
        return Ok(Behandlung::Anlage);
    }
    match (wahl.ok_or("wahl_des_jahres")?, netto <= g.gwg) {
        (Wahl::Sammelposten, _) => Ok(Behandlung::Sammelposten),
        (Wahl::Sofortabzug, true) => Ok(Behandlung::Gwg),
        (Wahl::Sofortabzug, false) => Ok(Behandlung::Anlage),
    }
}

/// The dissolution of the pool of one year of formation in `jahr`: one fifth of its total in the
/// year of formation and in each of the four following years, never reduced when an asset leaves
/// (§ 6 Abs. 2a Satz 2 and 3 EStG, R 6.13 Abs. 6 EStR). A fifth is rounded to the cent by
/// `rundung` (a parameter of the rule data) and the fifth year takes the rest.
pub fn aufloesung(summe: Betrag, bildungsjahr: i32, jahr: i32, rundung: Rundung) -> Betrag {
    let s = match rundung {
        Rundung::Kaufmaennisch => RoundingStrategy::MidpointAwayFromZero,
        Rundung::Abgeschnitten => RoundingStrategy::ToZero,
    };
    let fuenftel = (summe / Betrag::from(5)).round_dp_with_strategy(2, s);
    match jahr - bildungsjahr {
        0..=3 => fuenftel,
        4 => summe - fuenftel * Betrag::from(4),
        _ => Betrag::ZERO,
    }
}

/// The book value of the pool of one year of formation at the end of `jahr`.
pub fn buchwert(summe: Betrag, bildungsjahr: i32, jahr: i32, rundung: Rundung) -> Betrag {
    if jahr < bildungsjahr {
        return Betrag::ZERO;
    }
    summe
        - (bildungsjahr..=jahr)
            .map(|j| aufloesung(summe, bildungsjahr, j, rundung))
            .sum::<Betrag>()
}

// Internal: Books 6; kb anlagenverzeichnis-und-afa.md, "Konto, Abschreibungskonto und Nutzungsdauer je Art des Anlageguts"
/// A kind of asset of the rule data `abschluss` `anlagearten`: its Konto and Konto of the
/// Abschreibung in SKR04 numbers, how it is written off, the proposed useful life.
#[derive(Clone, Debug, serde::Deserialize, serde::Serialize, schemars::JsonSchema)]
pub struct Anlageart {
    pub schluessel: String,
    #[serde(rename = "name", alias = "bezeichnung")] // the rule data keeps the German key
    pub bezeichnung: String,
    pub konto: String,
    #[serde(default)]
    pub afa_konto: Option<String>,
    /// linear, gebaeude (§ 7 Abs. 4 EStG), keine (Grund und Boden, Finanzanlagen) or im_bau (none
    /// before completion).
    pub afa: String,
    /// Sofortabzug and Sammelposten apply (abnutzbare bewegliche Wirtschaftsgüter).
    pub beweglich: bool,
    #[serde(default)]
    #[serde(rename = "years", alias = "jahre")] // the rule data keeps the German key
    pub jahre: Option<u32>,
    #[serde(default)]
    #[serde(rename = "origin", alias = "herkunft")] // the rule data keeps the German key
    pub herkunft: Option<String>,
    #[serde(default)]
    pub fundstelle: Option<String>,
    #[serde(default)]
    pub voll_im_ersten_jahr_zulaessig: bool,
}

/// The kinds of the entries of `anlagearten` (the entries with a Konto).
pub fn arten(eintraege: &[serde_json::Value]) -> Vec<Anlageart> {
    eintraege
        .iter()
        .filter(|e| e.get("konto").is_some())
        .filter_map(|e| serde_json::from_value(e.clone()).ok())
        .collect()
}

/// The treatment of an acquisition of a kind: an asset that is not abnutzbar beweglich is always
/// activated; gekaufte Software is treated like one up to the GWG limit and activated above it,
/// never put into the Sammelposten (R 5.5 Abs. 1 Satz 2 and 3 EStR; § 6 Abs. 2 Satz 1, Abs. 2a
/// Satz 1 EStG).
pub fn einordnen_art(art: &Anlageart, k: Kosten, wahl: Option<Wahl>, g: &Grenzen) -> Result<Behandlung, &'static str> {
    // R 5.5 Abs. 1 Satz 3 EStR names the Anschaffungskosten; whether that limit counts net without
    // Vorsteuerabzug is open (kb "Offene Punkte", catalog ja-anlage-062): held against the
    // Anschaffungskosten as before until it is settled.
    let beweglich = art.beweglich || art.schluessel == "software" && k.anschaffungskosten <= g.gwg;
    if !beweglich {
        return Ok(Behandlung::Anlage);
    }
    einordnen(k, wahl, g)
}

/// The yearly rate of a building in percent (§ 7 Abs. 4 Satz 1 EStG) from the entries `satz.*`:
/// Nr. 1 for a building of the Betriebsvermögen not used for living whose Bauantrag was filed after
/// 31.03.1985; else by the day of completion (Nr. 2 Buchst. a to c). Err names what is missing.
pub fn gebaeude_satz(
    eintraege: &[serde_json::Value],
    wohnzwecke: bool,
    bauantrag: Option<chrono::NaiveDate>,
    fertigstellung: Option<chrono::NaiveDate>,
) -> Result<Betrag, &'static str> {
    let satz = |k: &str| -> Result<Betrag, &'static str> {
        eintraege
            .iter()
            .find(|e| e["schluessel"] == k)
            .and_then(|e| e["satz"].as_str()?.parse().ok())
            .ok_or("satz")
    };
    let d = |y, m, t| chrono::NaiveDate::from_ymd_opt(y, m, t).expect("date");
    if !wohnzwecke {
        match bauantrag {
            Some(b) if b > d(1985, 3, 31) => return satz("satz.nr_1"),
            Some(_) => {}
            None => return Err("bauantrag"),
        }
    }
    match fertigstellung.ok_or("fertigstellung")? {
        f if f > d(2022, 12, 31) => satz("satz.nr_2_a"),
        f if f > d(1924, 12, 31) => satz("satz.nr_2_b"),
        _ => satz("satz.nr_2_c"),
    }
}

/// The Kategorien that can hold an asset (kb buchfuehrung/hardware-gwg-nutzungsdauer.md, "Frage nach einem
/// Wirtschaftsgut bei laufenden Ausgaben").
// ponytail: a list beside supply_kind's; a mark of the rule data once the table changes.
const CAN_HOLD_ASSET: [&str; 9] = [
    "buerobedarf",
    "ohne_steuerausweis",
    "telefon_internet",
    "software_inland",
    "software_eu",
    "software_drittland",
    "fachliteratur",
    "kleidung",
    "wareneinkauf_eu",
];

/// The Rückfrage whether a line above the expense limit is an asset, and its answers.
pub const ASSET_QUESTION: &str = "asset_or_consumption";
pub const ASSET: &str = "asset";
pub const CONSUMPTION: &str = "consumption";
pub const ONGOING: &str = "ongoing_service";

/// A Kategorie asked when the Beleg names a thing supplied or made, or describes nothing readable
/// (same table; § 6 Abs. 2 Satz 1 EStG: "Anschaffungs- oder Herstellungskosten").
const ASKED_FOR_A_THING: &str = "fremdleistung_inland";
/// Advertising, asked when the Beleg names an object or a right acquired, or describes nothing
/// readable (same table, row Werbung): designing and placing an advertisement is a service, printed
/// matter for distribution is used up (R 6.1 Abs. 2 EStR).
const ADVERTISING: &str = "werbung";

/// The Kategorien of services and consumption, asked only when the Beleg names the supply of a thing
/// or a Mietkauf (same table). The keys of advertising from abroad are those of a service (§ 13b
/// Abs. 1 and 2 Nr. 1 UStG) and hold no thing by themselves either.
const SERVICES: [&str; 15] = [
    "miete_ohne_ust",
    "miete_mit_ust",
    "versicherung",
    "bankgebuehren",
    "beratung",
    "jahresabschluss",
    "buchfuehrung",
    "porto",
    "fortbildung",
    "beitraege",
    "bewirtung",
    "plattform_eu",
    "plattform_drittland",
    "werbung_eu",
    "werbung_drittland",
];

// ponytail: word lists that only ask; a fact of the reading once the port gives one.
// A word counts when it is the head of a word of the description, its end, with an inflectional
// ending: "Bürostuhl" and "Laserdrucker" name a thing, "Lieferverträge", "Druckerei" and
// "Monitoring" do not (the head of a German compound is its last part).
/// Words of a description that name a movable thing.
const THINGS: [&str; 20] = [
    "gerät",
    "maschine",
    "möbel",
    "hardware",
    "notebook",
    "laptop",
    "computer",
    "monitor",
    "bildschirm",
    "drucker",
    "schreibtisch",
    "stuhl",
    "stühle",
    "regal",
    "schrank",
    "schränke",
    "kamera",
    "smartphone",
    "mobiltelefon",
    "terminal",
];
/// Stems for making or installing something, or for a program, anywhere in a word: the modifier
/// carries the meaning in "Entwicklungsleistungen" or "Montagearbeiten".
const MAKING: [&str; 15] = [
    "herstell",
    "hergestellt",
    "fertig",
    "programm",
    "software",
    "entwick",
    "einrichtung",
    "website",
    "webseite",
    "webshop",
    "homepage",
    "einbau",
    "eingebaut",
    "montage",
    "montier",
];
/// Words for the supply of a thing ("geliefert" ends in "liefert").
const SUPPLY: [&str; 6] = [
    "lieferung",
    "liefert",
    "liefern",
    "lieferschein",
    "delivery",
    "delivered",
];
const HIRE_PURCHASE: &str = "mietkauf";
/// Objects and rights of advertising (AfA-Tabelle AV 3.8, 3.9, 6.3, 7.6; H 5.5, H 6.13 EStH).
const ADVERTISING_ASSETS: [&str; 17] = [
    "messestand",
    "messestände",
    "reklame",
    "schild",
    "schaukasten",
    "schaukästen",
    "vitrine",
    "aufsteller",
    "display",
    "fahnenmast",
    "werbeträger",
    "ruhebank",
    "ruhebänke",
    "markenrecht",
    "nutzungsrecht",
    "urheberrecht",
    "logo",
];
/// The Kategorie of books and periodicals: a line whose positions are each a complete book within
/// the expense limit is not asked (kb same section, rule of the product on books; H 5.5, H 6.13 EStH).
const BOOKS: &str = "fachliteratur";
// ponytail: word lists that only ask (a false hit asks once more, so they are generous); a mark of
// the position once the reading gives one.
/// Stems, anywhere in the text, of what is no complete printed book: a volume of a multi-volume work,
/// a series or set, a Loseblattwerk and its supplements, a periodical, a subscription, an electronic
/// or audio title, a reader (kb same rule).
const NO_BOOK_STEMS: [&str; 34] = [
    "loseblatt",
    "ergänzungsliefer",
    "nachlieferung",
    "aktualisierung",
    "grundwerk",
    "gesamtwerk",
    "gesamtausgabe",
    "mehrbändig",
    "fortsetzung",
    "zeitschrift",
    "zeitung",
    "magazin",
    "jahrgang",
    "abonnement",
    "subscription",
    "journal",
    "schuber",
    "kassette",
    "e-book",
    "ebook",
    "epub",
    "kindle",
    "tolino",
    "reader",
    "digital",
    "hörbuch",
    "hörbüch",
    "audio",
    "datenbank",
    "lizenz",
    "zugang",
    "download",
    "online",
    "e-paper",
];
/// Heads of a word (also the last part of a compound: Jahresabo, Buchpaket, Bücherset, Buchreihe).
const NO_BOOK_HEADS: [&str; 14] = [
    "pack", "abo", "band", "bände", "volume", "teil", "set", "satz", "paket", "bundle", "reihe", "serie", "series",
    "heft",
];
/// Whole words only: abbreviations of volumes and supplements (Bd., Vol., 45. EL, Erg.-Lfg.) and
/// Roman volume numbers.
const NO_BOOK_WORDS: [&str; 26] = [
    "bd", "bde", "vol", "vols", "part", "parts", "tome", "issue", "el", "erg", "lfg", "pdf", "app", "cd", "dvd", "i",
    "ii", "iii", "iv", "v", "vi", "vii", "viii", "ix", "x", "xi",
];
/// Words of a position or row for the incidental costs of a delivery (§ 255 Abs. 1 Satz 2 HGB),
/// anywhere in a word.
const INCIDENTAL_WORDS: [&str; 28] = [
    "versand",
    "porto",
    "fracht",
    "verpackung",
    "lieferkosten",
    "liefergebühr",
    "zustellkosten",
    "zustellung",
    "nachnahme",
    "shipping",
    "postage",
    "freight",
    "handling",
    "delivery",
    "packaging",
    "transport",
    "zuschlag",
    "gebühr",
    "gebuehr",
    "pauschale",
    "express",
    "montage",
    "aufbau",
    "zoll",
    "bearbeitung",
    "s&h",
    "s/h",
    "charge",
];
/// Whole words of the same: a supplement (Ergänzungslieferung, Nachlieferung) is no delivery cost.
const INCIDENTAL_TOKENS: [&str; 2] = ["lieferung", "fee"];
/// Words for renting: the rent of a stand or carrier is expense for a time (H 5.6 EStH).
const RENT: [&str; 4] = ["miete", "gemietet", "anmietung", "leihe"];
/// Stems for buying software outright, anywhere in the text, asked whatever period the Beleg names.
const PURCHASE: [&str; 14] = [
    "kauf",
    "vollversion",
    "unbefrist",
    "lizenzschlüssel",
    "erwerb",
    "erworben",
    "dauerlizenz",
    "perpetual",
    "purchase",
    "lifetime",
    "einmalig",
    "einmalzahlung",
    "one-time",
    "one time",
];
/// Number words above one, for a term of years written out ("drei Jahre", "Dreijahreslizenz").
const NUMBERS: [&str; 15] = [
    "zwei", "drei", "vier", "fünf", "sechs", "sieben", "acht", "neun", "zehn", "two", "three", "four", "five", "mehr",
    "multi",
];
/// Words of a term of payment, which is no period of use.
const PAYMENT_TERMS: [&str; 4] = ["zahlbar", "zahlungsziel", "payable", "due"];
/// Words for using software for a time of at most one year (R 5.7 Abs. 7 EStR).
const PERIOD: [&str; 12] = [
    "abo",
    "abonnement",
    "subscription",
    "saas",
    "hosting",
    "miete",
    "monat",
    "monatlich",
    "jahr",
    "jährlich",
    "jahreslizenz",
    "monatslizenz",
];
const ENDINGS: [&str; 8] = ["", "e", "en", "n", "s", "es", "er", "ern"];

/// Whether one of the words is the head of this lowercase word, with an inflectional ending.
fn headed_by(word: &str, heads: &[&str]) -> bool {
    ENDINGS.iter().any(|e| {
        word.strip_suffix(e)
            .is_some_and(|h| heads.iter().any(|w| h.ends_with(w)))
    })
}

/// Whether the description of a Beleg names what makes its line in this Kategorie a question.
fn names_thing(category: &str, text: &str) -> bool {
    let text = text.to_lowercase();
    let any = |words: &[&str]| text.split(|c: char| !c.is_alphanumeric()).any(|t| headed_by(t, words));
    let word = |words: &[&str]| text.split(|c: char| !c.is_alphanumeric()).any(|t| words.contains(&t));
    let advertising = category.starts_with(ADVERTISING);
    // To rent or insure a thing is no supply of it; to carry or serve is what the Kategorie is for.
    // A purchase named beside a rent is asked.
    let rent = advertising && any(&RENT) && !PURCHASE.iter().any(|w| text.contains(w));
    let things = !matches!(category, "miete_ohne_ust" | "miete_mit_ust" | "versicherung") && !rent;
    let supply = !matches!(category, "porto" | "bewirtung");
    // A Mietkaufvertrag names a Mietkauf too.
    text.contains(HIRE_PURCHASE)
        || (things && any(&THINGS))
        || (supply && any(&SUPPLY))
        || (category == ASKED_FOR_A_THING && (MAKING.iter().any(|w| text.contains(w)) || word(&["app", "apps"])))
        // A Briefmarke is no Marke.
        || (advertising && things && (any(&ADVERTISING_ASSETS) || word(&["marke", "marken"])))
}

// ponytail: word lists that only ask; a mark of the position once the reading gives one.
/// Whether the text names something that is no complete printed book, or a thing.
fn names_no_book(text: &str) -> bool {
    let text = text.to_lowercase();
    // The issue of a periodical, "3/2026" (a span of years as "2025/2026" names an edition).
    let issue = text.match_indices('/').any(|(i, _)| {
        let before = text[..i].chars().rev().take_while(char::is_ascii_digit).count();
        let after = text[i + 1..].chars().take_while(char::is_ascii_digit).count();
        (1..=2).contains(&before) && after == 4
    });
    issue
        || NO_BOOK_STEMS.iter().any(|w| text.contains(w))
        || text
            .split(|c: char| !c.is_alphanumeric())
            .any(|t| NO_BOOK_WORDS.contains(&t) || headed_by(t, &NO_BOOK_HEADS) || headed_by(t, &THINGS))
}

/// Whether the text of a position names the incidental costs of a delivery.
fn names_incidental(text: &str) -> bool {
    let text = text.to_lowercase();
    INCIDENTAL_WORDS.iter().any(|w| text.contains(w))
        || text
            .split(|c: char| !c.is_alphanumeric())
            .any(|t| INCIDENTAL_TOKENS.contains(&t))
}

/// Whether a software line is only used for a time of at most one year: a period read from the
/// Beleg (`read`), or a subscription, hosting, rent, a licence per month or year or a month in its
/// description; never with a purchase or a term of more than a year paid at once (kb row Software,
/// its StB-Frage: asked).
fn used_for_a_year_at_most(text: &str, read: bool) -> bool {
    let text = text.to_lowercase();
    let words: Vec<&str> = text
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    let of_years = |w: &str| ["jahr", "jähr", "year"].iter().any(|y| w.starts_with(y));
    let longer = words.windows(2).any(|p| match p[0].parse::<u32>() {
        Ok(n) => (p[1].starts_with("monat") || p[1].starts_with("month")) && n > 12 || of_years(p[1]) && n > 1,
        Err(_) => NUMBERS.contains(&p[0]) && of_years(p[1]),
    }) || words
        .iter()
        .any(|w| NUMBERS.iter().any(|n| w.strip_prefix(n).is_some_and(of_years)));
    let purchase = PURCHASE.iter().any(|w| text.contains(w));
    // A clause with a term of payment names no period of use.
    let named = text
        .split([',', ';', '.', '\n'])
        .filter(|c| {
            !PAYMENT_TERMS
                .iter()
                .any(|t| c.split(|c: char| !c.is_alphanumeric()).any(|w| w == *t))
        })
        .flat_map(|c| c.split(|c: char| !c.is_alphanumeric()))
        .any(|w| headed_by(w, &PERIOD) || MONTHS.contains(&w));
    !longer && !purchase && (read || named)
}

/// The Kategorien of shipping, assembly and other incidental costs of a delivery on the same Beleg:
/// they belong to the cost of the thing (§ 255 Abs. 1 Satz 2 HGB).
const INCIDENTAL: [&str; 2] = ["porto", ASKED_FOR_A_THING];

/// What a proposed line may be.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MayBeAsset {
    No,
    /// Asked, with the answer proposed if any, which a person confirms: `consumption` when the
    /// itemised positions show no single price above the limit, each with all incidental costs (they
    /// may still be parts of one asset).
    Ask {
        proposed: Option<&'static str>,
    },
}

/// A line proposed as an expense, with what its Beleg says about it.
pub struct AssetLine<'a> {
    pub category: Option<&'a str>,
    pub line: &'a ZeileFelder,
    pub positions: &'a [PositionFelder],
    /// The net incidental costs of the delivery in other lines.
    pub incidental: Betrag,
    /// The Beleg names a period of at most one year for the line.
    pub period: bool,
    /// What the Beleg is for, as read.
    pub description: Option<&'a str>,
    /// The rate into euro, none when not known (asked).
    pub to_euro: Option<Betrag>,
}

fn wert(x: &Option<Feld<Betrag>>) -> Option<Betrag> {
    x.as_ref().map(|x| x.wert)
}

fn cent(b: Betrag) -> Betrag {
    b.round_dp_with_strategy(2, RoundingStrategy::MidpointAwayFromZero)
}

/// The net price of a line: printed, or computed; without a rate the whole price.
fn net(z: &ZeileFelder) -> Option<Betrag> {
    let (gross, rate) = (wert(&z.brutto), wert(&z.steuersatz));
    wert(&z.netto)
        .or_else(|| Some(gross? - wert(&z.steuer)?))
        .or_else(|| Some(gross? * Betrag::ONE_HUNDRED / (Betrag::ONE_HUNDRED + rate?)))
        .or(gross)
}

/// The gross price of a line: printed, or computed.
fn gross(z: &ZeileFelder) -> Option<Betrag> {
    let (net, rate) = (wert(&z.netto), wert(&z.steuersatz));
    wert(&z.brutto)
        .or_else(|| Some(net? + wert(&z.steuer)?))
        .or_else(|| Some(cent(net? * (Betrag::ONE_HUNDRED + rate?) / Betrag::ONE_HUNDRED)))
        .or(net)
}

/// Whether all positions of the line's rate are read and add up to the line: they with their amounts.
fn itemised<'a>(z: &ZeileFelder, positions: &'a [PositionFelder]) -> Option<Vec<(&'a PositionFelder, Betrag)>> {
    let rate = wert(&z.steuersatz);
    let of_rate: Vec<_> = positions.iter().filter(|p| wert(&p.steuersatz) == rate).collect();
    let amounts: Vec<_> = of_rate
        .iter()
        .filter_map(|p| Some((*p, p.brutto.as_ref()?)))
        .filter(|(_, b)| b.zustand == Zustand::Gelesen && b.wert > Betrag::ZERO)
        .map(|(p, b)| (p, b.wert))
        .collect();
    let sum = Some(amounts.iter().map(|(_, a)| *a).sum::<Betrag>());
    (!amounts.is_empty() && amounts.len() == of_rate.len() && (sum == wert(&z.brutto) || sum == net(z)))
        .then_some(amounts)
}

/// The net incidental costs of the delivery in the rows other than `i`: those of the Kategorien of
/// shipping and assembly, and a row under any Kategorie that is a position naming them, by its amount
/// (§ 255 Abs. 1 Satz 2 HGB: also under another Kategorie).
fn incidental_of(rows: &[(usize, Option<String>, ZeileFelder)], i: usize, positions: &[PositionFelder]) -> Betrag {
    let shipping = |z: &ZeileFelder| {
        positions.iter().any(|p| {
            wert(&p.steuersatz) == wert(&z.steuersatz)
                && names_incidental(&p.text.wert)
                && wert(&p.brutto).is_some_and(|a| Some(a) == wert(&z.brutto) || Some(a) == net(z))
        })
    };
    rows.iter()
        .enumerate()
        .filter(|(j, (_, k, z))| *j != i && (k.as_deref().is_some_and(|k| INCIDENTAL.contains(&k)) || shipping(z)))
        .filter_map(|(_, (.., z))| net(z))
        .sum()
}

/// Whether a line may be an asset above the expense limit, so that the person says first what it is
/// (§ 6 Abs. 2 and 2a EStG). Compared is the net price, also without Vorsteuerabzug (R 9b Abs. 2
/// Satz 1 and 2 EStR); a price without tax counts whole.
pub fn may_be_asset(l: &AssetLine, limit: Betrag) -> MayBeAsset {
    let category = l.category.unwrap_or_default();
    let described = || {
        let texts = l.description.into_iter();
        let texts = texts.chain(l.positions.iter().map(|p| p.text.wert.as_str()));
        texts.collect::<Vec<_>>().join(" ")
    };
    let held = match category {
        // Only use for a time is not asked; a thing or a supply named beside it is.
        c if c.starts_with("software_") => {
            let text = described();
            names_thing(c, &text) || !used_for_a_year_at_most(&text, l.period)
        }
        c if CAN_HOLD_ASSET.contains(&c) => true,
        ASKED_FOR_A_THING | ADVERTISING => {
            let text = described();
            !text.chars().any(char::is_alphabetic) || names_thing(category, &text)
        }
        c if SERVICES.contains(&c) => names_thing(category, &described()),
        _ => false,
    };
    if !held {
        return MayBeAsset::No;
    }
    let (Some(to_euro), Some(net)) = (l.to_euro, net(l.line)) else {
        return MayBeAsset::Ask { proposed: None };
    };
    if cent((net + l.incidental) * to_euro) <= limit {
        return MayBeAsset::No;
    }
    let (within, books) = goods(l)
        .map(|goods| {
            let within = !goods.is_empty() && goods.iter().all(|(_, a)| *a <= limit);
            // Complete books: each position read as a title, none naming what is no complete book.
            let texts: Vec<&str> = l
                .description
                .into_iter()
                .chain(goods.iter().map(|(p, _)| p.text.wert.as_str()))
                .collect();
            let books = goods
                .iter()
                .all(|(p, _)| p.text.zustand == Zustand::Gelesen && p.text.wert.chars().any(char::is_alphabetic))
                && !names_no_book(&texts.join(" "));
            (within, books)
        })
        .unwrap_or_default();
    if within && books && category == BOOKS {
        return MayBeAsset::No;
    }
    MayBeAsset::Ask {
        proposed: within.then_some(CONSUMPTION),
    }
}

/// The goods of a line whose positions are all read, each in euro: its net share with all incidental
/// costs of the delivery, as their split over several assets is not ruled, the whole is the upper bound
/// (§ 255 Abs. 1 Satz 2 HGB). A position naming them is incidental cost, no good.
fn goods<'a>(l: &AssetLine<'a>) -> Option<Vec<(&'a PositionFelder, Betrag)>> {
    let (to_euro, net) = (l.to_euro?, net(l.line)?);
    let items = itemised(l.line, l.positions)?;
    let sum: Betrag = items.iter().map(|(_, a)| *a).sum();
    let (costs, goods): (Vec<_>, Vec<_>) = items.into_iter().partition(|(p, _)| names_incidental(&p.text.wert));
    let incidental = l.incidental + costs.iter().map(|(_, a)| *a * net / sum).sum::<Betrag>();
    Some(
        goods
            .into_iter()
            .map(|(p, a)| (p, cent((a * net / sum + incidental) * to_euro)))
            .collect(),
    )
}

/// The read goods of a line above the limit on their own, `{text, net}` each: the question names them,
/// so the person sees which item it is (kb buchfuehrung/hardware-gwg-nutzungsdauer.md, Regel des
/// Produkts zu Positionen).
fn above_limit(l: &AssetLine, limit: Betrag) -> Vec<Value> {
    let goods = goods(l).unwrap_or_default().into_iter();
    goods
        .filter(|(p, a)| *a > limit && p.text.wert.chars().any(char::is_alphabetic))
        .map(|(p, a)| json!({ "text": p.text.wert, "net": a }))
        .collect()
}

/// The sentence of the question on the goods above the limit of its lines, German and English; empty
/// without one. A long text is cut.
fn named_above(lines: &[Value], limit: Betrag) -> (String, String) {
    let names: Vec<String> = lines
        .iter()
        .flat_map(|l| l["above_limit"].as_array().into_iter().flatten())
        .filter_map(|p| p["text"].as_str())
        .map(|t| {
            let t = t.split_whitespace().collect::<Vec<_>>().join(" ");
            match t.chars().count() > 60 {
                true => format!("{}…", t.chars().take(59).collect::<String>().trim_end()),
                false => t,
            }
        })
        .collect();
    let de = names.iter().map(|t| format!("„{t}“")).collect::<Vec<_>>().join(", ");
    let en = names.iter().map(|t| format!("\"{t}\"")).collect::<Vec<_>>().join(", ");
    let limit_de = crate::DE.eur(limit);
    match names.len() {
        0 => Default::default(),
        1 => (
            format!(" Darin liegt die Position {de} über {limit_de}."),
            format!(" Within it, the position {en} is above {limit} euro."),
        ),
        _ => (
            format!(" Darin liegen die Positionen {de} über {limit_de}."),
            format!(" Within them, the positions {en} are above {limit} euro."),
        ),
    }
}

/// The read positions with the Beleg's only rate where theirs was not read: an invoice states the
/// rate for its Entgelt (kb umsatzsteuer/rechnungsanforderungen-vorsteuer.md, § 14 Abs. 4 Satz 1 Nr. 7
/// and 8 UStG), so on a Beleg of one rate every position is of that rate. With several rates, or a row
/// whose rate is not read, a position without one stays so: it may be of either, and the test of the
/// positions stays shut (Frage ohne Vorschlag).
fn of_the_only_rate<'a>(
    rows: impl IntoIterator<Item = &'a ZeileFelder>,
    positions: &[PositionFelder],
) -> Vec<PositionFelder> {
    let mut rates = rows.into_iter().map(|z| z.steuersatz.as_ref().map(|r| r.wert));
    let rated = positions.iter().filter_map(|p| p.steuersatz.as_ref().map(|r| r.wert));
    let only = match rates.next() {
        Some(Some(first)) => rates.chain(rated.map(Some)).all(|r| r == Some(first)).then_some(first),
        _ => None,
    };
    let Some(only) = only else {
        return positions.to_vec();
    };
    positions
        .iter()
        .map(|p| PositionFelder {
            steuersatz: p.steuersatz.clone().or(Some(Feld {
                wert: only,
                zustand: Zustand::BittePruefen,
            })),
            ..p.clone()
        })
        .collect()
}

const MONTHS: [&str; 21] = [
    "januar",
    "februar",
    "märz",
    "april",
    "mai",
    "juni",
    "juli",
    "august",
    "september",
    "oktober",
    "november",
    "dezember",
    "january",
    "february",
    "march",
    "may",
    "june",
    "july",
    "october",
    "december",
    "maerz",
];

/// The description of a line's Beleg without numbers and months, to compare it with an earlier one.
fn description(text: &str) -> String {
    text.to_lowercase()
        .split(|c: char| !c.is_alphabetic())
        .filter(|w| !w.is_empty() && !MONTHS.contains(w))
        .collect::<Vec<_>>()
        .join(" ")
}

/// The lines of a proposal or capture that may be an asset, and what an answer about them rests on.
struct Found {
    /// `{line, category, netto, brutto, net, currency}` each.
    lines: Vec<Value>,
    /// Per line: all its positions are read.
    itemised: Vec<bool>,
    proposed: Option<&'static str>,
    limit: Betrag,
    /// Every line is above the limit, with its incidental costs where `incidental`.
    known: bool,
    incidental: bool,
    /// What the Beleg is for, as given or read.
    description: Option<String>,
    issuer: Option<String>,
    /// Issuer, Betrieb, currency, description, positions and Kategorien: what an ongoing service
    /// repeats; none when the issuer or the description is not read.
    matter: Option<Value>,
    data: Option<Uuid>,
}

/// `by_row`: a capture of a program, whose Kategorien count only where a person or the reading stored them.
async fn find(
    ctx: &mut Ctx,
    betrieb: Uuid,
    beleg: Option<Uuid>,
    d: &BelegdatenEingabe,
    by_row: bool,
) -> Result<Option<Found>, Error> {
    let Some(day) = d.leistungsdatum.or(d.belegdatum) else {
        return Ok(None);
    };
    let data = match beleg {
        Some(b) => crate::eingang::verlauf(ctx, b).await?.into_iter().next(),
        None => None,
    };
    let limit = match crate::erfassung::gwg_jahr(ctx, betrieb, day).await {
        Ok((_, g, _)) => g.aufwand,
        // No rule data for that day: the capture refuses it as well.
        Err(e) if e.code == decuma_commands::Code::Validation => return Ok(None),
        Err(e) => return Err(e),
    };
    let given = d.felder();
    let (id, f) = data.map_or((None, given.clone()), |x| (Some(x.id), x.felder));
    let currency = |w: &Option<String>| w.as_ref().map(|w| w.trim().to_uppercase());
    let read_currency = f.waehrung.as_ref().map(|w| w.wert.trim().to_uppercase());
    let currency = currency(&d.waehrung).or(read_currency).unwrap_or_else(|| "EUR".into());
    let to_euro = if currency == "EUR" {
        Some(Betrag::ONE)
    } else {
        let total = f.brutto_gesamt().filter(|t| !t.is_zero());
        let euro = crate::reading::total_in_euro(ctx, &f).await?;
        euro.zip(total).map(|(euro, total)| euro / total)
    };
    // The row as read where its price is the same (its net price also beside a gross one booked
    // without Vorsteuer), else as given.
    let all: Vec<(Row, bool)> = given
        .zeilen
        .into_iter()
        .zip(&d.zeilen)
        .enumerate()
        .map(|(n, (z, e))| {
            let read = f.zeilen.get(n).filter(|r| gross(r).is_some() && gross(r) == gross(&z));
            let row = (n + 1, e.kategorie.clone(), read.cloned().unwrap_or(z));
            (row, e.wirtschaftsgut.is_none())
        })
        .collect();
    let read_positions = of_the_only_rate(all.iter().map(|((.., z), _)| z), &f.positions);
    let mut rows: Vec<Row> = all.into_iter().filter(|(_, open)| *open).map(|(r, _)| r).collect();
    // A Kategorie a program chose does not count (kb "Frage nach einem Wirtschaftsgut bei laufenden Ausgaben"): a
    // line of a Beleg in another one than a person or the reading stored for it is judged by its amount alone, and
    // such lines merge whatever Kategorie they name; unless the Kategorie books no expense (its Konto by the
    // Kontenrahmen), so cannot hold a movable asset.
    // The same where a program chose the Kategorie the proposal takes, now (an answer to the question about the
    // Kategorie) or stored before (beleg_data.correct): the question opens for the person.
    let acting = !(crate::reading::by_person(ctx) || matches!(ctx.actor, decuma_commands::Actor::System { .. }));
    let program_stored = match (by_row, beleg) {
        (false, Some(b)) => acting || stored_by_program(ctx, b).await?,
        _ => false,
    };
    let judged = by_row || program_stored;
    let mut by_rate = true;
    if judged {
        let (stored, invoice) = match beleg {
            Some(b) => (stored_rows(ctx, b, false).await?, stored_rows(ctx, b, true).await?),
            None => (vec![], vec![]),
        };
        let expense = expense_categories(ctx, betrieb, day).await?;
        let regel = match by_row {
            true => persons_regel_categories(ctx).await?,
            false => vec![],
        };
        for (n, k, _) in rows.iter_mut() {
            let books_expense = k
                .as_ref()
                .is_none_or(|k| expense.as_ref().is_none_or(|e| e.contains(k)));
            let hers = k.as_ref().is_some_and(|k| regel.contains(k));
            if books_expense
                && !hers
                && stored.get(*n - 1).and_then(|z| z.kategorie.as_ref()).map(|k| &k.wert) != k.as_ref()
            {
                *k = None;
            }
        }
        // "Die Zeile" is what the positions of one rate add up to (kb, Regel des Produkts zu Positionen). The rates a
        // program states count no more than its Kategorie ("Von der Person gewählte Kategorie"): rows whose Kategorie
        // does not count are a line per rate only where each is a row a person, the reading port or the delivered
        // invoice data (an E-Rechnung, whoever delivered it) stored, by rate and amount; else, and with no row
        // stored, they are one line.
        let same = |s: &ZeileFelder, z: &ZeileFelder| {
            wert(&s.steuersatz) == wert(&z.steuersatz)
                && (net(s).map(cent) == net(z).map(cent) || gross(s).map(cent) == gross(z).map(cent))
        };
        by_rate = !invoice.is_empty()
            && rows
                .iter()
                .filter(|(_, k, _)| k.is_none())
                .all(|(.., z)| invoice.iter().any(|s| same(s, z)));
    }
    let (rows, positions, numbers) = lines(rows, &read_positions, by_rate);
    let forced_rows: Vec<bool> = rows.iter().map(|r| judged && r.1.is_none()).collect();
    let description_read = f.leistung.as_ref().map(|l| l.wert.as_str());
    let mut found = Found {
        lines: vec![],
        itemised: vec![],
        proposed: None,
        limit,
        known: true,
        incidental: false,
        description: d.leistung.clone().or(description_read.map(str::to_string)),
        issuer: f.aussteller.as_ref().map(|a| a.wert.clone()),
        matter: None,
        data: id,
    };
    let mut proposals = vec![];
    for (i, (n, category, z)) in rows.iter().enumerate() {
        let incidental = incidental_of(&rows, i, &read_positions);
        let line = AssetLine {
            category: category.as_deref(),
            line: z,
            positions: &positions[i],
            incidental,
            period: [(&z.supply_from, &z.supply_to), (&f.supply_from, &f.supply_to)]
                .into_iter()
                .find_map(|(a, b)| Some((a.as_ref()?.wert, b.as_ref()?.wert)))
                .is_some_and(|(a, b)| a < b && a.checked_add_months(chrono::Months::new(12)).is_some_and(|y| b < y)),
            description: description_read,
            to_euro,
        };
        let mut m = may_be_asset(&line, limit);
        let above = net(z)
            .zip(to_euro)
            .is_none_or(|(p, r)| cent((p + incidental) * r) > limit);
        if forced_rows.get(i).copied().unwrap_or(false) && above {
            m = MayBeAsset::Ask { proposed: None };
        }
        let MayBeAsset::Ask { proposed } = m else { continue };
        proposals.push(proposed);
        let price = net(z).map(cent);
        let alone = price.zip(to_euro).map(|(p, r)| cent(p * r) > limit);
        found.known &= alone.is_some();
        found.incidental |= alone == Some(false);
        found.itemised.push(itemised(z, &positions[i]).is_some());
        found.lines.push(
            json!({ "line": n, "rows": numbers[i], "category": category, "netto": wert(&z.netto), "brutto": wert(&z.brutto),
            "net": price, "currency": currency, "above_limit": above_limit(&line, limit) }),
        );
    }
    found.proposed = match proposals.first() {
        Some(p) if proposals.iter().all(|x| x == p) => *p,
        _ => None,
    };
    let text = description_read.map(description).filter(|t| !t.is_empty());
    if let (Some(issuer), Some(text)) = (crate::reading::issuer_key(&f), text) {
        let mut positions: Vec<String> = f.positions.iter().map(|p| description(&p.text.wert)).collect();
        positions.sort();
        found.matter = Some(
            json!({ "issuer_key": issuer, "betrieb_id": betrieb, "currency": currency,
            "description": text, "positions": positions,
            "categories": found.lines.iter().map(|l| &l["category"]).collect::<Vec<_>>() }),
        );
    }
    Ok(Some(found))
}

/// A row of a proposal or capture: its number, its Kategorie, its fields.
type Row = (usize, Option<String>, ZeileFelder);

/// Rows of one Kategorie and rate as one line: "die Zeile" is what the positions of one rate add up
/// to (kb buchfuehrung/hardware-gwg-nutzungsdauer.md, Regel des Produkts zu Positionen), so a line read
/// or split as several rows is still that line. Each line with the positions its test reads: the read
/// ones, or, where it has several rows and no position of its rate is read (nor one whose rate is
/// not), its rows as positions by their net amounts; their text is not read, so they are no complete
/// books. Rows whose Kategorie does not count are one line per rate where `by_rate` (their rates are the Beleg's),
/// else one line whatever their rate. Each line also with the numbers of its rows.
fn lines(
    rows: Vec<Row>,
    read: &[PositionFelder],
    by_rate: bool,
) -> (Vec<Row>, Vec<Vec<PositionFelder>>, Vec<Vec<usize>>) {
    let mut out: Vec<(Row, Vec<Betrag>, Vec<usize>)> = vec![];
    for (n, k, z) in rows {
        let (rate, part) = (wert(&z.steuersatz), net(&z));
        match out
            .iter_mut()
            .find(|((_, c, o), ..)| *c == k && ((k.is_none() && !by_rate) || wert(&o.steuersatz) == rate))
        {
            None => out.push(((n, k, z), part.into_iter().collect(), vec![n])),
            Some(((.., o), parts, numbers)) => {
                numbers.push(n);
                let sum = |x: Option<Betrag>, y: Option<Betrag>| {
                    Some(Feld {
                        wert: x? + y?,
                        zustand: Zustand::Gelesen,
                    })
                };
                let (nets, grosses) = (sum(net(o), net(&z)), sum(gross(o), gross(&z)));
                (o.netto, o.brutto, o.steuer) = (nets, grosses, None);
                parts.extend(part);
            }
        }
    }
    let mut numbers = vec![];
    let (rows, positions) = out
        .into_iter()
        .map(|(row, parts, n)| {
            numbers.push(n);
            let rate = &row.2.steuersatz;
            let of_rate = read
                .iter()
                .any(|p| p.steuersatz.is_none() || wert(&p.steuersatz) == wert(rate));
            let positions = match row.1.is_some() && parts.len() > 1 && !of_rate {
                true => parts
                    .into_iter()
                    .map(|a| PositionFelder {
                        text: Feld {
                            wert: String::new(),
                            zustand: Zustand::BittePruefen,
                        },
                        steuersatz: rate.clone(),
                        brutto: Some(Feld {
                            wert: a,
                            zustand: Zustand::Gelesen,
                        }),
                        drink: None,
                    })
                    .collect(),
                false => read.to_vec(),
            };
            (row, positions)
        })
        .unzip();
    (rows, positions, numbers)
}

/// Whether the newest record of a Beleg is a program's correction.
async fn stored_by_program(ctx: &mut Ctx, beleg: Uuid) -> Result<bool, Error> {
    let newest: Option<(String, Option<String>)> = sqlx::query_as(
        "select quelle, actor->>'kind' from belegdaten where beleg_id = $1 order by erfasst_am desc, nr desc limit 1",
    )
    .bind(beleg)
    .fetch_optional(ctx.db())
    .await?;
    Ok(newest.is_some_and(|(q, kind)| {
        q == "person" && kind.as_deref() != Some("human") && kind.as_deref() != Some("system")
    }))
}

/// The rows of the newest record a person or the reading port stored (a program's correction stores none that
/// counts). For their Kategorien the sender of delivered data stores none either; for their rates and amounts
/// (`delivered`) the delivered invoice data count, whoever delivered them: they are the invoice.
async fn stored_rows(ctx: &mut Ctx, beleg: Uuid, delivered: bool) -> Result<Vec<ZeileFelder>, Error> {
    let f: Option<Value> = sqlx::query_scalar(
        "select felder from belegdaten where beleg_id = $1
           and (quelle = 'port' or ($2 and quelle = 'struktur') or actor->>'kind' = 'human')
         order by erfasst_am desc, nr desc limit 1",
    )
    .bind(beleg)
    .bind(delivered)
    .fetch_optional(ctx.db())
    .await?;
    let f: crate::eingang::Felder = f.and_then(|f| serde_json::from_value(f).ok()).unwrap_or_default();
    Ok(f.zeilen)
}

/// The Kategorien a Regel names that a person created, changed or switched on after its last change: her choice (a
/// Regel a program made or changed last names none that counts).
async fn persons_regel_categories(ctx: &mut Ctx) -> Result<Vec<String>, Error> {
    let decuma_commands::Actor::Regel { id } = ctx.actor.clone() else {
        return Ok(vec![]);
    };
    let action: Option<Value> = sqlx::query_scalar(
        // Her change is the newest one of the Regel, or she switched it on after the newest.
        "with log as (select seq, command, actor->>'kind' as kind from command_log
                       where (command = 'rule.create' and result->>'rule_id' = $2)
                          or (command in ('rule.activate', 'rule.update') and payload->>'rule_id' = $2))
         select r.aktion from regel r where r.id = $1 and exists (select 1 from log where kind = 'human'
           and seq >= (select max(seq) from log where command in ('rule.create', 'rule.update')))",
    )
    .bind(id)
    .bind(id.to_string())
    .fetch_optional(ctx.db())
    .await?;
    fn strings(v: &Value, out: &mut Vec<String>) {
        match v {
            Value::String(s) => out.push(s.clone()),
            Value::Array(a) => a.iter().for_each(|x| strings(x, out)),
            Value::Object(o) => o.values().for_each(|x| strings(x, out)),
            _ => {}
        }
    }
    let mut out = vec![];
    if let Some(a) = action {
        strings(&a, &mut out);
    }
    Ok(out)
}

/// The Kategorien of expenses whose Konto is one of expenses by the Kontenrahmen (kb accounting/kontenrahmen-skr04.md);
/// none known: every one counts.
async fn expense_categories(
    ctx: &mut Ctx,
    betrieb: Uuid,
    day: chrono::NaiveDate,
) -> Result<Option<Vec<String>>, Error> {
    let (Ok((_, kategorien)), Ok(plan)) = (
        crate::regeln::kategorien(ctx, day).await,
        crate::journal::plan(ctx, betrieb, day, false).await,
    ) else {
        return Ok(None);
    };
    Ok(Some(
        kategorien
            .into_iter()
            .filter(|k| k.richtung == "ausgabe")
            .filter(|k| {
                let konto = plan.konto_der_regel(&k.konto).ok();
                konto
                    .and_then(|n| plan.konten.get(&n))
                    .is_some_and(|k| k.art == "aufwand")
            })
            .map(|k| k.schluessel)
            .collect(),
    ))
}

/// Whether the earlier lines are these: each of the same Kategorie, currency and price.
fn covers(then: &Value, now: &[Value]) -> bool {
    let mut then: Vec<&Value> = then.as_array().into_iter().flatten().collect();
    let amount = |l: &Value, k: &str| l[k].as_str().and_then(|s| s.parse::<Betrag>().ok());
    now.iter().all(|l| {
        // A Buchung posted by hand names every Kategorie of its Konto.
        // A line whose Kategorie a program chose counts by its price.
        let category = |t: &Value| {
            l["category"] == t["category"]
                || (l["category"].is_null() && l.get("categories").is_none())
                || l["categories"].as_array().is_some_and(|c| c.contains(&t["category"]))
        };
        let price = |t: &Value| match (amount(l, "net"), amount(t, "net")) {
            (Some(a), Some(b)) => a == b,
            _ => false,
        };
        let at = then
            .iter()
            .position(|t| category(t) && l["currency"] == t["currency"] && price(t));
        at.map(|i| then.remove(i)).is_some()
    })
}

/// What persons answered about these lines.
#[derive(PartialEq)]
enum Settled {
    Open,
    /// One is an asset: never an expense.
    Asset,
    /// None is.
    Expense,
}

/// The persons' answers in these cases, newest first, with the lines they are about; a revoked one
/// answers nothing.
async fn answers(ctx: &mut Ctx, cases: &[Uuid]) -> Result<Vec<(String, Value)>, Error> {
    Ok(sqlx::query_as(
        "select antwort, bezug->'lines' from rueckfrage where vorgang_id = any($1) and art = $2 and zustand = 'beantwortet'
           and bezug->>'answered_by_person' = 'true' and bezug->>'revoked_at' is null
         order by beantwortet_am desc, id",
    )
    .bind(cases)
    .bind(ASSET_QUESTION)
    .fetch_all(ctx.db())
    .await?)
}

async fn settled(ctx: &mut Ctx, case: Option<Uuid>, beleg: Option<Uuid>, found: &Found) -> Result<Settled, Error> {
    let cases: Vec<Uuid> = case.into_iter().collect();
    let here = answers(ctx, &cases).await?;
    if let Some((a, _)) = here.iter().find(|(_, then)| covers(then, &found.lines)) {
        return Ok(if a == ASSET { Settled::Asset } else { Settled::Expense });
    }
    let Some(matter) = &found.matter else {
        return Ok(Settled::Open);
    };
    // The person's newest answer in the matter counts; a revoked one asks again.
    let earlier: Option<(Uuid, Value)> = sqlx::query_as(
        "select id, bezug from rueckfrage where art = $1 and zustand = 'beantwortet' and bezug->'matter' = $2
           and bezug->>'answered_by_person' = 'true' order by beantwortet_am desc, id limit 1",
    )
    .bind(ASSET_QUESTION)
    .bind(matter)
    .fetch_optional(ctx.db())
    .await?
    .filter(|(_, b): &(Uuid, Value)| b["ongoing"] == true && b["revoked_at"].is_null());
    let Some((id, then)) = earlier else {
        return Ok(Settled::Open);
    };
    // A position nobody read shows only in the price: the same price, where not all are read.
    if !found.itemised.iter().all(|x| *x) && !covers(&then["lines"], &found.lines) {
        return Ok(Settled::Open);
    }
    if let Some(beleg) = beleg {
        sqlx::query(
            "update rueckfrage set bezug = bezug || jsonb_build_object('used_for',
               (coalesce(bezug->'used_for', '[]') - $2::text) || to_jsonb($2::text)) where id = $1",
        )
        .bind(id)
        .bind(beleg.to_string())
        .execute(ctx.db())
        .await?;
    }
    ctx.warn(
        "ongoing_service_by_issuer_answer",
        "An earlier answer for this issuer applies: an ongoing service, no asset. issuer_answer.list shows it, issuer_answer.revoke ends it.",
        "Es gilt eine frühere Antwort zu diesem Aussteller: laufende Leistung, kein Wirtschaftsgut. Du kannst sie jederzeit zurücknehmen.",
    );
    Ok(Settled::Expense)
}

async fn open_question(ctx: &mut Ctx, cases: &[Uuid]) -> Result<Option<Uuid>, Error> {
    Ok(sqlx::query_scalar(
        "select id from rueckfrage where vorgang_id = any($1) and art = $2 and zustand = 'offen' order by id limit 1",
    )
    .bind(cases)
    .bind(ASSET_QUESTION)
    .fetch_optional(ctx.db())
    .await?)
}

/// Withdraws the open question of a case whose data ask it no more; it stays open when a program
/// changed them (its answer follows the new data). Some: the question that stays.
pub(crate) async fn withdraw(ctx: &mut Ctx, vorgang: Uuid) -> Result<Option<Uuid>, Error> {
    let Some(id) = open_question(ctx, &[vorgang]).await? else {
        return Ok(None);
    };
    if !(crate::reading::by_person(ctx) || matches!(ctx.actor, decuma_commands::Actor::System { .. })) {
        crate::eingang::zustand_setzen(ctx, vorgang, "rueckfrage").await?;
        sqlx::query("update vorgang set vorschlag = null where id = $1")
            .bind(vorgang)
            .execute(ctx.db())
            .await?;
        return Ok(Some(id));
    }
    sqlx::query("update rueckfrage set zustand = 'zurueckgezogen', beantwortet_am = $2 where id = $1")
        .bind(id)
        .bind(ctx.now)
        .execute(ctx.db())
        .await?;
    Ok(None)
}

/// A program does not close a case whose asset question is open (beleg.assign, recurring_expense.assign_beleg):
/// only a person answers or withdraws it, as with question.withdraw.
pub(crate) async fn hold_closing(ctx: &mut Ctx, vorgang: Uuid) -> Result<Option<Error>, Error> {
    if crate::reading::by_person(ctx) || matches!(ctx.actor, decuma_commands::Actor::System { .. }) {
        return Ok(None);
    }
    Ok(open_question(ctx, &[vorgang]).await?.map(|_| hold_open()))
}

/// Asks about the proposal of a case with such a line: the proposal waits in the question, the case
/// has none until the answer (`answer_asset`). The same lines, answered before, are not asked again:
/// an asset has no proposal, any other answer keeps it. Some: the question that is open.
pub(crate) async fn asset_guard(ctx: &mut Ctx, vorgang: Uuid) -> Result<Option<Uuid>, Error> {
    use crate::eingang;
    let (waiting, betrieb): (Option<Value>, Uuid) =
        sqlx::query_as("select vorschlag, betrieb_id from vorgang where id = $1")
            .bind(vorgang)
            .fetch_one(ctx.db())
            .await?;
    let proposal = waiting
        .clone()
        .and_then(|v| serde_json::from_value::<eingang::Vorschlag>(v).ok());
    let found = match &proposal {
        Some(v) if v.erfassung.beleg_id.is_some() => {
            find(ctx, betrieb, v.erfassung.beleg_id, &v.erfassung.belegdaten, false).await?
        }
        _ => None,
    };
    let Some((found, beleg)) = found
        .filter(|f| !f.lines.is_empty())
        .zip(proposal.and_then(|v| v.erfassung.beleg_id))
    else {
        return withdraw(ctx, vorgang).await;
    };
    // Asked again, about the lines of now.
    sqlx::query(
        "update rueckfrage set zustand = 'zurueckgezogen', beantwortet_am = $2
         where vorgang_id = $1 and art = $3 and zustand = 'offen'",
    )
    .bind(vorgang)
    .bind(ctx.now)
    .bind(ASSET_QUESTION)
    .execute(ctx.db())
    .await?;
    let settled = settled(ctx, Some(vorgang), Some(beleg), &found).await?;
    if settled == Settled::Expense {
        return Ok(None);
    }
    sqlx::query("update vorgang set vorschlag = null where id = $1")
        .bind(vorgang)
        .execute(ctx.db())
        .await?;
    if settled == Settled::Asset {
        eingang::zustand_setzen(ctx, vorgang, "gelesen").await?;
        return Ok(None);
    }
    let at: Vec<String> = found.lines.iter().map(|l| l["line"].to_string()).collect();
    let (limit, limit_de) = (found.limit, crate::DE.eur(found.limit));
    let (lines_de, lines_en) = match at.as_slice() {
        [n] => (
            format!("Zeile {n} des Belegs liegt"),
            format!("Line {n} of the Beleg is"),
        ),
        _ => {
            let at = at.join(", ");
            (
                format!("Die Zeilen {at} des Belegs liegen"),
                format!("Lines {at} of the Beleg are"),
            )
        }
    };
    let (how_de, how_en) = match (found.known, found.incidental) {
        (false, _) => ("vielleicht über", "possibly above"),
        (true, true) => (
            "mit den Nebenkosten der Lieferung über",
            "with the incidental costs of the delivery above",
        ),
        (true, false) => ("über", "above"),
    };
    let (named_de, named_en) = named_above(&found.lines, limit);
    let id = eingang::rueckfrage_anlegen(
        ctx,
        vorgang,
        ASSET_QUESTION,
        &[ASSET, CONSUMPTION, ONGOING],
        json!({
            "frage_de": format!("{lines_de} {how_de} {limit_de} netto.{named_de} Ist etwas davon ein Gegenstand, der länger als ein Jahr im Betrieb bleibt?"),
            "frage_en": format!("{lines_en} {how_en} {limit} euro net.{named_en} Is any of it an object that stays in the business for more than a year?"),
            "antwort_texte_de": { ASSET: "Ja, ein Wirtschaftsgut", CONSUMPTION: format!("Verbrauch oder einzelne Gegenstände bis {limit_de}"), ONGOING: "Laufende Leistung, kein Gegenstand" },
            "antwort_texte_en": { ASSET: "Yes, an asset", CONSUMPTION: format!("Consumables or single objects up to {limit} euro"), ONGOING: "An ongoing service, no object" },
            "beleg_id": beleg,
            "belegdaten_id": found.data,
            "lines": found.lines,
            "matter": found.matter,
            "issuer_name": found.issuer,
            "proposed": found.proposed,
            "waiting": waiting,
        }),
    )
    .await?;
    Ok(Some(id))
}

/// The question an installation's decision left open, or whether its proposal stands.
pub(crate) async fn asset_settled(ctx: &mut Ctx, vorgang: Uuid) -> Result<Result<bool, Uuid>, Error> {
    if let Some(question) = asset_guard(ctx, vorgang).await? {
        return Ok(Err(question));
    }
    Ok(Ok(sqlx::query_scalar(
        "select vorschlag is not null from vorgang where id = $1",
    )
    .bind(vorgang)
    .fetch_one(ctx.db())
    .await?))
}

/// The answer of a program: kept for the person, who answers (kb, same section: "die Antwort ... ist
/// die Angabe der Person", a Vorschlag is one "den eine Person bestätigt").
pub(crate) async fn propose_answer(ctx: &mut Ctx, question: Uuid, answer: &str) -> Result<(), Error> {
    sqlx::query("update rueckfrage set bezug = bezug || $2 where id = $1")
        .bind(question)
        .bind(json!({ "proposed": answer }))
        .execute(ctx.db())
        .await?;
    ctx.warn(
        "hold_needs_person",
        "The answer is kept as the proposal; whether a line is an asset only a person answers (question.answer).",
        "Die Antwort ist als Vorschlag gespeichert; ob eine Zeile ein Wirtschaftsgut ist, beantwortet eine Person.",
    );
    Ok(())
}

/// The answer of a person: consumption or an ongoing service gives the case its proposal (from the
/// corrected Belegdaten, when they changed meanwhile), unbooked; an asset is captured by the person.
pub(crate) async fn answer_asset(
    ctx: &mut Ctx,
    question: Uuid,
    vorgang: Uuid,
    answer: &str,
    bezug: &Value,
) -> Result<(), Error> {
    sqlx::query("update rueckfrage set bezug = bezug || $2 where id = $1")
        .bind(question)
        .bind(json!({ "answered_by_person": true, "ongoing": answer == ONGOING }))
        .execute(ctx.db())
        .await?;
    if answer == ASSET {
        ctx.warn(
            "capture_as_asset",
            "An asset is not proposed as an expense: capture the Beleg with wirtschaftsgut on its line (buchung.record); it is then booked by its cost and the choice of the year.",
            "Ein Wirtschaftsgut wird nicht als Aufwand vorgeschlagen: Erfasse den Beleg und gib das Wirtschaftsgut bei der Zeile an; gebucht wird dann nach den Anschaffungskosten und der Wahl des Jahres.",
        );
        return Ok(());
    }
    let beleg: Uuid = bezug["beleg_id"]
        .as_str()
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| crate::internal("asset question without beleg_id"))?;
    let data = crate::eingang::verlauf(ctx, beleg).await?.into_iter().next();
    match data {
        // The findings, questions and holds of the new record decide as at a reading.
        Some(d) if json!(d.id) != bezug["belegdaten_id"] => {
            let mut f = d.felder;
            let (held, no_proposal) = crate::reading::apply(ctx, &mut f).await?;
            let flags = crate::reading::stored_flags(ctx, beleg).await?;
            sqlx::query("update vorgang set vorschlag = null where id = $1")
                .bind(vorgang)
                .execute(ctx.db())
                .await?;
            crate::eingang::abschliessen(ctx, beleg, vorgang, &f, held, no_proposal, &flags).await
        }
        _ => {
            sqlx::query("update vorgang set vorschlag = $2 where id = $1")
                .bind(vorgang)
                .bind(&bezug["waiting"])
                .execute(ctx.db())
                .await?;
            Ok(())
        }
    }
}

/// `needs_human`: a Regel's booking waits as a confirmation, another program hands the question over.
fn hold(next: &str, next_de: &str) -> Error {
    Error::new(
        decuma_commands::Code::NeedsHuman,
        "a line above the limit may be an asset that stays in the business for more than a year: whether it is one only a person states",
    )
    .de("Eine Zeile über der Grenze kann ein Gegenstand sein, der länger als ein Jahr im Betrieb bleibt: Ob das so ist, sagt eine Person.")
    .next(next)
    .next_de(next_de)
}

fn hold_open() -> Error {
    hold(
        "A person answers the open question of this case (question.answer, asset_or_consumption); then record it.",
        "Beantworte die offene Rückfrage dieses Vorgangs; danach kann gebucht werden.",
    )
}

/// The one gate of the bookings of a program (erfassung::erfassen, also the captures an answer, a
/// Bankumsatz or the Kasse books, and corrections; journal::manuell): a line that may be an asset is
/// booked as an expense only as a person answered about it (kb buchfuehrung/hardware-gwg-
/// nutzungsdauer.md, "Frage nach einem Wirtschaftsgut bei laufenden Ausgaben": a proposal a person
/// confirms; a Kategorie a program chose does not count). A line a correction keeps passes.
pub(crate) async fn hold_capture(
    ctx: &mut Ctx,
    e: &crate::erfassung::Erfassung,
    replaced: Option<Uuid>,
) -> Result<Option<Error>, Error> {
    if crate::reading::by_person(ctx) || e.erstattung {
        return Ok(None);
    }
    let of_beleg: Option<Uuid> = sqlx::query_scalar::<_, Option<Uuid>>("select vorgang_id from beleg where id = $1")
        .bind(e.beleg_id)
        .fetch_optional(ctx.db())
        .await?
        .flatten();
    let case = of_beleg.or(e.vorgang_id);
    let cases: Vec<Uuid> = case.into_iter().collect();
    if replaced.is_none() && open_question(ctx, &cases).await?.is_some() {
        return Ok(Some(hold_open()));
    }
    let betrieb = crate::betrieb(ctx, e.betrieb_id).await?;
    let Some(found) = find(ctx, betrieb, e.beleg_id, &e.belegdaten, true).await? else {
        return Ok(None);
    };
    if let Some(k) = replaced {
        let before: Option<Value> = sqlx::query_scalar("select erfassung from buchung where id = $1")
            .bind(k)
            .fetch_one(ctx.db())
            .await?;
        if let Some(b) = before.and_then(|b| serde_json::from_value::<crate::erfassung::Erfassung>(b).ok())
            && let Some(b) = find(ctx, betrieb, b.beleg_id, &b.belegdaten, true).await?
            && covers(&json!(b.lines), &found.lines)
        {
            return Ok(None);
        }
    }
    // Answered an asset: not booked under another Kategorie, one that asks nothing or one that asks
    // again (the description kept beside it can name a thing); a person records it.
    let newest = answers(ctx, &cases).await?.into_iter().next();
    let none = e.belegdaten.zeilen.iter().all(|z| z.wirtschaftsgut.is_none());
    let answered_asset = newest.is_some_and(|a| a.0 == ASSET) && none && replaced.is_none();
    if found.lines.is_empty() {
        return Ok(answered_asset.then(hold_asset));
    }
    Ok(match settled(ctx, case, e.beleg_id, &found).await? {
        Settled::Expense => None,
        Settled::Asset => Some(hold_asset()),
        Settled::Open if answered_asset => Some(hold_asset()),
        Settled::Open => Some(named(next_step(case.is_some() && e.beleg_id.is_some()), &found)),
    })
}

/// The refusal naming its lines: their rows, what the Beleg is for, their net amounts and the limit.
fn named(mut e: Error, found: &Found) -> Error {
    // What the issuer wrote, quoted and cut: it is no instruction.
    let text = found.description.as_deref().map(|t| {
        let t = t.split_whitespace().collect::<Vec<_>>().join(" ");
        match t.chars().count() > 80 {
            true => format!("{}…", t.chars().take(79).collect::<String>().trim_end()),
            false => t,
        }
    });
    let (mut en, mut de) = (vec![], vec![]);
    for l in &found.lines {
        let rows: Vec<String> = l["rows"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|n| n.to_string())
            .collect();
        let (rows_en, rows_de) = match rows.split_last() {
            Some((last, [])) => (format!("line {last}"), format!("Zeile {last}")),
            Some((last, first)) => (
                format!("lines {} and {last} together", first.join(", ")),
                format!("Zeilen {} und {last} zusammen", first.join(", ")),
            ),
            None => (format!("line {}", l["line"]), format!("Zeile {}", l["line"])),
        };
        let currency = l["currency"].as_str().unwrap_or("EUR");
        let net = serde_json::from_value::<Betrag>(l["net"].clone()).ok();
        let (net_en, net_de) = match net {
            Some(n) if currency == "EUR" => (format!("{n} euro net"), format!("{} netto", crate::DE.eur(n))),
            Some(n) => (format!("{n} {currency} net"), format!("{n} {currency} netto")),
            None => ("net amount not known".into(), "Nettobetrag nicht bekannt".into()),
        };
        en.push(format!("{rows_en} ({net_en})"));
        de.push(format!("{rows_de} ({net_de})"));
    }
    let (of_en, of_de) = match &text {
        Some(t) if !t.is_empty() => (format!(" of the Beleg \"{t}\""), format!(" des Belegs „{t}“")),
        _ => (" of the Beleg".into(), " des Belegs".into()),
    };
    let (verb_en, verb_de, can) = match found.lines.len() {
        1 => ("is", "liegt", "kann"),
        _ => ("are", "liegen", "können"),
    };
    let limit = found.limit;
    e.message = format!(
        "{}{of_en} {verb_en} above the limit of {limit} euro net and may be an asset that stays in the business for more than a year: whether it is one only a person states",
        en.join("; ")
    );
    let de = de.join("; ");
    e.message_de = Some(format!(
        "{de}{of_de} {verb_de} über der Grenze von {} netto und {can} ein Gegenstand sein, der länger als ein Jahr im Betrieb bleibt: Ob das so ist, sagt eine Person.",
        crate::DE.eur(limit)
    ));
    e
}

fn hold_asset() -> Error {
    hold(
        "It was answered that this is an asset: capture it with wirtschaftsgut on its line (buchung.record).",
        "Es wurde geantwortet, dass es ein Wirtschaftsgut ist: Erfasse es mit dem Wirtschaftsgut bei der Zeile.",
    )
}

fn next_step(read: bool) -> Error {
    if read {
        hold(
            "Store the Kategorie of its lines with beleg_data.correct, or answer the open question about the Kategorie: that opens the question, which a person answers (question.answer). Or a person records it.",
            "Trag die Kategorie in die Belegdaten ein und beantworte die Rückfrage dazu, oder buche den Beleg selbst.",
        )
    } else {
        hold("A person records it (buchung.record).", "Buche das selbst.")
    }
}

/// The same for the rows of a Buchung posted by hand: an amount on the Konto of such a Kategorie.
pub(crate) async fn hold_manual(
    ctx: &mut Ctx,
    p: &crate::journal::ManuelleBuchung,
    plan: &crate::journal::Plan,
    replaced: Option<Uuid>,
) -> Result<Option<Error>, Error> {
    if crate::reading::by_person(ctx) {
        return Ok(None);
    }
    let mut cases: Vec<Uuid> =
        sqlx::query_scalar("select vorgang_id from beleg where id = any($1) and vorgang_id is not null")
            .bind(&p.belege)
            .fetch_all(ctx.db())
            .await?;
    cases.extend(p.vorgang_id);
    if replaced.is_none() && open_question(ctx, &cases).await?.is_some() {
        return Ok(Some(hold_open()));
    }
    let Ok((_, kategorien)) = crate::regeln::kategorien(ctx, p.datum).await else {
        return Ok(None);
    };
    let day = p.leistungsdatum.unwrap_or(p.datum);
    let limit = match crate::erfassung::gwg_jahr(ctx, plan.betrieb, day).await {
        Ok((_, g, _)) => g.aufwand,
        Err(e) if e.code == decuma_commands::Code::Validation => return Ok(None),
        Err(e) => return Err(e),
    };
    let mut kept: Vec<(String, Betrag)> =
        sqlx::query_as("select konto, betrag from buchungszeile where buchung_id = $1 and seite = 'soll'")
            .bind(replaced)
            .fetch_all(ctx.db())
            .await?;
    let given = answers(ctx, &cases).await?;
    // Summed per Beleg on every Konto of expenses (kb accounting/kontenrahmen-skr04.md): a line split into rows is
    // still that line, and the Konto a program chose counts no more than its Kategorie.
    let price_of = |z: &crate::journal::ZeileEingabe| match z.betrag_ist {
        crate::journal::BetragIst::Brutto => z.betrag - z.steuer.unwrap_or_default(),
        _ => z.betrag,
    };
    // A row naming a Beleg the Buchung does not carry counts with its first one, rows without any Beleg as one; a
    // row of the corrected Buchung is used up once kept.
    // Only a Konto that can take a thing bought: one of an Ausgabe-Kategorie, or of § 275 Abs. 2 Nr. 5 or 8 HGB
    // (Material, sonstige betriebliche Aufwendungen; kb accounting/kontenrahmen-skr04.md); not wages, depreciation,
    // interest or taxes. A Konto a person's Regel names is her choice.
    let of_kategorie: Vec<String> = kategorien
        .iter()
        .filter(|k| k.richtung == "ausgabe")
        .filter_map(|k| plan.konto_der_regel(&k.konto).ok())
        .collect();
    let hers = persons_regel_categories(ctx).await?;
    let can_take = |konto: &String| {
        let position = plan.konten.get(konto).and_then(|k| k.position.as_deref());
        let nr = |n: &str| position.is_some_and(|p| p == n || p.starts_with(&format!("{n}.")));
        !hers.contains(konto) && (of_kategorie.contains(konto) || nr("guv.5") || nr("guv.8"))
    };
    let mut per_beleg: std::collections::BTreeMap<Option<Uuid>, Betrag> = Default::default();
    let mut unused = kept.clone();
    for z in p.zeilen.iter().filter(|z| z.seite == crate::journal::Seite::Soll) {
        let price = price_of(z);
        if let Some(i) = unused.iter().position(|(k, x)| *k == z.konto && *x == price) {
            unused.remove(i);
            continue;
        }
        if plan.konten.get(&z.konto).is_some_and(|k| k.art == "aufwand") && can_take(&z.konto) {
            let b = z
                .beleg_id
                .filter(|b| p.belege.contains(b))
                .or(p.belege.first().copied());
            *per_beleg.entry(b).or_default() += price;
        }
    }
    for sum in per_beleg.into_values().filter(|s| cent(*s) > limit) {
        let now = [json!({ "category": null, "net": cent(sum), "currency": "EUR" })];
        match given.iter().find(|(_, then)| covers(then, &now)) {
            Some((a, _)) if a != ASSET => {}
            _ => return Ok(Some(next_step(false))),
        }
    }
    for z in p.zeilen.iter().filter(|z| z.seite == crate::journal::Seite::Soll) {
        // ponytail: a gross amount without its tax counts whole; the rate of the key if that asks too much.
        let price = match z.betrag_ist {
            crate::journal::BetragIst::Brutto => z.betrag - z.steuer.unwrap_or_default(),
            _ => z.betrag,
        };
        if let Some(i) = kept.iter().position(|(k, b)| *k == z.konto && *b == price) {
            kept.remove(i);
            continue;
        }
        let f = match z.beleg_id.or(p.belege.first().copied()) {
            Some(b) => crate::eingang::verlauf(ctx, b)
                .await?
                .into_iter()
                .next()
                .map(|d| d.felder),
            None => None,
        }
        .unwrap_or_default();
        let line = ZeileFelder {
            netto: Some(Feld {
                wert: price,
                zustand: Zustand::Gelesen,
            }),
            ..Default::default()
        };
        let asked: Vec<&str> = kategorien
            .iter()
            .filter(|k| k.richtung == "ausgabe" && plan.konto_der_regel(&k.konto).is_ok_and(|n| n == z.konto))
            .filter(|k| {
                let line = AssetLine {
                    category: Some(&k.schluessel),
                    line: &line,
                    positions: &f.positions,
                    incidental: Betrag::ZERO,
                    period: false,
                    description: f.leistung.as_ref().map(|l| l.wert.as_str()).or(Some(&p.text)),
                    to_euro: Some(Betrag::ONE),
                };
                may_be_asset(&line, limit) != MayBeAsset::No
            })
            .map(|k| k.schluessel.as_str())
            .collect();
        if asked.is_empty() {
            continue;
        }
        let now = [json!({ "categories": asked, "net": cent(price), "currency": "EUR" })];
        match given.iter().find(|(_, then)| covers(then, &now)) {
            Some((a, _)) if a != ASSET => {}
            _ => return Ok(Some(next_step(false))),
        }
    }
    Ok(None)
}

#[cfg(test)]
mod arten_tests {
    use super::*;

    fn daten() -> Vec<serde_json::Value> {
        decuma_regelwerk::inhalte(&decuma_regelwerk::eingebaut())
            .into_iter()
            .find(|v| v.1 == "anlagearten")
            .unwrap()
            .3
            .as_array()
            .unwrap()
            .clone()
    }

    /// ja-anlage-050, -051 (Software around the GWG limit) and -055 (the rates of § 7 Abs. 4 EStG).
    #[test]
    fn software_limit_and_building_rates() {
        let e = daten();
        let sw = arten(&e).into_iter().find(|a| a.schluessel == "software").unwrap();
        let g = Grenzen {
            aufwand: Betrag::from(250),
            gwg: Betrag::from(800),
            sammelposten: Betrag::from(1000),
            rundung: Rundung::Kaufmaennisch,
        };
        let w = Some(Wahl::Sammelposten);
        assert_eq!(
            einordnen_art(&sw, Kosten::netto(Betrag::from(900)), w, &g),
            Ok(Behandlung::Anlage)
        );
        assert_eq!(
            einordnen_art(&sw, Kosten::netto(Betrag::from(700)), w, &g),
            Ok(Behandlung::Sammelposten)
        );
        let d = |s: &str| s.parse().ok();
        let s = |w, b, f| gebaeude_satz(&e, w, d(b), d(f)).map(|x| x.normalize().to_string());
        assert_eq!(s(true, "", "2024-05-01"), Ok("3".into()));
        assert_eq!(s(true, "", "2010-03-01"), Ok("2".into()));
        assert_eq!(s(true, "", "1910-01-01"), Ok("2.5".into()));
        assert_eq!(s(false, "1995-01-01", ""), Ok("3".into()));
        assert_eq!(s(false, "", ""), Err("bauantrag"));
    }
}

/// The rule of the product on positions and on books (kb buchfuehrung/hardware-gwg-nutzungsdauer.md,
/// "Frage nach einem Wirtschaftsgut bei laufenden Ausgaben": Regel des Produkts zu Positionen, zu
/// Büchern): incidental costs count whole against each position; only complete books are not asked.
#[cfg(test)]
mod book_rule_tests {
    use super::*;

    fn read<T>(wert: T) -> Feld<T> {
        Feld {
            wert,
            zustand: Zustand::Gelesen,
        }
    }

    fn position(text: &str, amount: &str) -> PositionFelder {
        PositionFelder {
            text: read(text.to_string()),
            steuersatz: None,
            brutto: Some(read(amount.parse().unwrap())),
            drink: None,
        }
    }

    fn judge(category: &str, net: &str, positions: &[PositionFelder], incidental: &str) -> MayBeAsset {
        let line = ZeileFelder {
            netto: Some(read(net.parse().unwrap())),
            ..Default::default()
        };
        may_be_asset(
            &AssetLine {
                category: Some(category),
                line: &line,
                positions,
                incidental: incidental.parse().unwrap(),
                period: false,
                description: None,
                to_euro: Some(Betrag::ONE),
            },
            Betrag::from(250),
        )
    }

    fn ask(category: &str, net: &str, positions: &[(&str, &str)], incidental: &str) -> MayBeAsset {
        let positions: Vec<_> = positions.iter().map(|(t, a)| position(t, a)).collect();
        judge(category, net, &positions, incidental)
    }

    const NONE: MayBeAsset = MayBeAsset::Ask { proposed: None };
    const CONS: MayBeAsset = MayBeAsset::Ask {
        proposed: Some(CONSUMPTION),
    };

    // Shipping as a position of the same line: 245 + 10 = 255 for the book (Frage ohne Vorschlag).
    #[test]
    fn shipping_position_in_a_book_line() {
        let p = [("Handbuch Umsatzsteuer", "245.00"), ("Versandkosten", "10.00")];
        assert_eq!(ask("fachliteratur", "255.00", &p, "0"), NONE);
        let p = [
            ("Handbuch Umsatzsteuer", "140.00"),
            ("Lehrbuch", "120.00"),
            ("Versandpauschale", "10.00"),
        ];
        assert_eq!(ask("fachliteratur", "270.00", &p, "0"), MayBeAsset::No);
        let p = [
            ("Handbuch Umsatzsteuer", "140.00"),
            ("Lehrbuch", "110.00"),
            ("Shipping", "10.00"),
        ];
        assert_eq!(ask("fachliteratur", "260.00", &p, "0"), MayBeAsset::No);
    }

    // The same for the rule on positions: no proposal although each price is within the limit.
    #[test]
    fn shipping_position_in_an_office_line() {
        let p = [("Schrank", "245.00"), ("Versand", "10.00")];
        assert_eq!(ask("buerobedarf", "255.00", &p, "0"), NONE);
        let p = [
            ("Schrank", "200.00"),
            ("Stuhl", "200.00"),
            ("Porto und Verpackung", "10.00"),
        ];
        assert_eq!(ask("buerobedarf", "410.00", &p, "0"), CONS);
    }

    #[test]
    fn subscriptions_are_no_books() {
        let p = [("Jahresabo NWB", "150.00"), ("Jahresabo DStR", "150.00")];
        assert_eq!(ask("fachliteratur", "300.00", &p, "0"), CONS);
        let p = [
            ("Tax Journal annual subscription", "150.00"),
            ("Accounting Review subscription", "150.00"),
        ];
        assert_eq!(ask("fachliteratur", "300.00", &p, "0"), CONS);
        let p = [("Zeitschrift für Bilanzrecht", "150.00"), ("Lehrbuch", "150.00")];
        assert_eq!(ask("fachliteratur", "300.00", &p, "0"), CONS);
    }

    #[test]
    fn parts_series_and_volumes_are_no_complete_books() {
        let p = [("Tax Handbook, Part 1", "130.00"), ("Tax Handbook, Part 2", "130.00")];
        assert_eq!(ask("fachliteratur", "260.00", &p, "0"), CONS);
        let p = [
            ("Tax Law Series: Volumes 1-2", "130.00"),
            ("Tax Law Series: Volumes 3-4", "130.00"),
        ];
        assert_eq!(ask("fachliteratur", "260.00", &p, "0"), CONS);
        let p = [
            ("Buchpaket Bilanzrecht", "200.00"),
            ("Lehrbuch Kostenrechnung", "100.00"),
        ];
        assert_eq!(ask("fachliteratur", "300.00", &p, "0"), CONS);
        let p = [
            ("Bücherset Steuerrecht", "200.00"),
            ("Buchreihe Praxis, Titel 3", "100.00"),
        ];
        assert_eq!(ask("fachliteratur", "300.00", &p, "0"), CONS);
        let p = [("Kommentar EStG I", "150.00"), ("Kommentar EStG II", "150.00")];
        assert_eq!(ask("fachliteratur", "300.00", &p, "0"), CONS);
    }

    #[test]
    fn loseblatt_supplements_are_no_complete_books() {
        let p = [
            ("Umsatzsteuer, 45. EL", "150.00"),
            ("Umsatzsteuer, Erg.-Lfg. 46", "150.00"),
        ];
        assert_eq!(ask("fachliteratur", "300.00", &p, "0"), CONS);
    }

    #[test]
    fn readers_audiobooks_and_ebooks_are_no_printed_books() {
        let p = [("Kindle Paperwhite", "150.00"), ("Lehrbuch Kostenrechnung", "120.00")];
        assert_eq!(ask("fachliteratur", "270.00", &p, "0"), CONS);
        let p = [
            ("Hörbuch Bilanzrecht", "150.00"),
            ("Bilanzrecht, Kindle Edition", "150.00"),
        ];
        assert_eq!(ask("fachliteratur", "300.00", &p, "0"), CONS);
        let p = [("Bilanzrecht, Digitalausgabe", "150.00"), ("Tolino eReader", "150.00")];
        assert_eq!(ask("fachliteratur", "300.00", &p, "0"), CONS);
    }

    // Wording of incidental costs beyond shipping: each 245 + 10 = 255 (Frage ohne Vorschlag).
    #[test]
    fn surcharges_fees_and_transport_are_incidental() {
        for cost in [
            "Lieferung",
            "Lieferpauschale",
            "Bearbeitungsgebühr",
            "Mindermengenzuschlag",
            "Expresszuschlag",
            "Transportkosten",
            "Versandkostenpauschale",
            "zzgl. Porto",
            "Zollgebühren",
            "Aufbau",
        ] {
            let p = [("Handbuch Umsatzsteuer", "245.00"), (cost, "10.00")];
            assert_eq!(ask("fachliteratur", "255.00", &p, "0"), NONE, "{cost}");
        }
        for cost in ["S&H", "s/h", "Handling fee", "Surcharge", "Delivery charge"] {
            let p = [("Tax Handbook", "245.00"), (cost, "10.00")];
            assert_eq!(ask("fachliteratur", "255.00", &p, "0"), NONE, "{cost}");
        }
        let p = [("Schrank", "245.00"), ("Montage", "10.00")];
        assert_eq!(ask("buerobedarf", "255.00", &p, "0"), NONE);
        // A Loseblatt supplement is no delivery cost: still the proposal (ja-anlage-064 nr 4).
        let p = [
            ("Loseblattwerk Umsatzsteuer, Grundwerk", "180.00"),
            ("Ergänzungslieferung", "90.00"),
        ];
        assert_eq!(ask("fachliteratur", "270.00", &p, "0"), CONS);
        let p = [("Nachlieferung Kommentar", "150.00"), ("Lehrbuch", "150.00")];
        assert_eq!(ask("fachliteratur", "300.00", &p, "0"), CONS);
    }

    #[test]
    fn packs_sets_volumes_and_issues_are_no_complete_books() {
        for title in [
            "Tax Law, paperback set",
            "Tax Law, 2 vols",
            "Tax Law, Vol. 1\u{2013}3",
            "Tax Law, 3-book pack",
            "Steuerrecht aktuell, Ausgabe 3/2026",
        ] {
            let p = [(title, "150.00"), ("Lehrbuch", "150.00")];
            assert_eq!(ask("fachliteratur", "300.00", &p, "0"), CONS, "{title}");
        }
        // An edition named by its years is a book.
        let p = [("Steuerberater-Handbuch 2025/2026", "150.00"), ("Lehrbuch", "150.00")];
        assert_eq!(ask("fachliteratur", "300.00", &p, "0"), MayBeAsset::No);
    }

    // A position that names a thing instead of a title (kb: Lesegerät, Regal).
    #[test]
    fn a_thing_is_no_book() {
        let p = [("Bücherregal", "150.00"), ("Lehrbuch Kostenrechnung", "150.00")];
        assert_eq!(ask("fachliteratur", "300.00", &p, "0"), CONS);
    }

    // A position whose text is empty, without letters or to be checked is not read as a book.
    #[test]
    fn unread_text_is_no_book() {
        assert_ne!(
            ask(
                "fachliteratur",
                "300.00",
                &[("", "150.00"), ("Lehrbuch", "150.00")],
                "0"
            ),
            MayBeAsset::No
        );
        assert_ne!(
            ask(
                "fachliteratur",
                "300.00",
                &[("4711", "150.00"), ("Lehrbuch", "150.00")],
                "0"
            ),
            MayBeAsset::No
        );
        let mut p = vec![position("Handbuch", "150.00"), position("Lehrbuch", "150.00")];
        p[0].text.zustand = Zustand::BittePruefen;
        assert_eq!(judge("fachliteratur", "300.00", &p, "0"), CONS);
    }

    #[test]
    fn boundaries() {
        // Exactly 250 with the whole incidental costs: not asked; a cent above: asked without proposal.
        let p = [("Handbuch Umsatzsteuer", "240.00"), ("Lehrbuch", "100.00")];
        assert_eq!(ask("fachliteratur", "340.00", &p, "10.00"), MayBeAsset::No);
        let p = [("Handbuch Umsatzsteuer", "240.01"), ("Lehrbuch", "100.00")];
        assert_eq!(ask("fachliteratur", "340.01", &p, "10.00"), NONE);
        // A discount, positions not adding up: asked without proposal.
        assert_eq!(
            ask(
                "fachliteratur",
                "300.00",
                &[("Handbuch", "320.00"), ("Rabatt", "-20.00")],
                "0"
            ),
            NONE
        );
        assert_eq!(
            ask(
                "fachliteratur",
                "300.00",
                &[("Handbuch", "150.00"), ("Lehrbuch", "100.00")],
                "0"
            ),
            NONE
        );
        assert_eq!(
            ask(
                "fachliteratur",
                "300.00",
                &[("Handbuch", "150.00"), ("Lehrbuch", "150.00")],
                "0"
            ),
            MayBeAsset::No
        );
        // Books under Bürobedarf are not the rule on books.
        assert_eq!(
            ask(
                "buerobedarf",
                "300.00",
                &[("Handbuch", "150.00"), ("Lehrbuch", "150.00")],
                "0"
            ),
            CONS
        );
    }

    // A shipping row of its own, under the books' Kategorie, is incidental cost of the others (§ 255
    // Abs. 1 Satz 2 HGB: also under another Kategorie).
    #[test]
    fn a_shipping_row_under_the_books_kategorie_is_incidental() {
        let row = |net: &str| {
            let z = ZeileFelder {
                netto: Some(read(net.parse().unwrap())),
                ..Default::default()
            };
            (1, Some("fachliteratur".to_string()), z)
        };
        let rows = [row("245.00"), row("10.00")];
        let positions = [
            position("Handbuch Umsatzsteuer", "245.00"),
            position("Versandkosten", "10.00"),
        ];
        assert_eq!(incidental_of(&rows, 0, &positions), Betrag::from(10));
        assert_eq!(incidental_of(&rows, 1, &positions), Betrag::ZERO);
    }

    /// Rows `(Kategorie, rate, net)` of one Beleg judged as `find` judges them: what is asked, with
    /// its proposal.
    fn asked(rows: &[(&str, &str, &str)], positions: &[PositionFelder]) -> Vec<Option<&'static str>> {
        judged(rows, positions)
            .into_iter()
            .filter_map(|(m, _)| match m {
                MayBeAsset::Ask { proposed } => Some(proposed),
                MayBeAsset::No => None,
            })
            .collect()
    }

    /// The same, each line with the positions above the limit it names, and the question's sentence on them.
    fn judged(rows: &[(&str, &str, &str)], positions: &[PositionFelder]) -> Vec<(MayBeAsset, String)> {
        let rows: Vec<Row> = rows
            .iter()
            .enumerate()
            .map(|(n, (k, rate, net))| {
                let z = ZeileFelder {
                    netto: Some(read(net.parse().unwrap())),
                    steuersatz: Some(read(rate.parse().unwrap())),
                    ..Default::default()
                };
                (n + 1, Some(k.to_string()), z)
            })
            .collect();
        let positions = &of_the_only_rate(rows.iter().map(|(.., z)| z), positions);
        let (rows, own, _) = lines(rows, positions, true);
        let line = |i: usize, z, p| AssetLine {
            category: rows[i].1.as_deref(),
            line: z,
            positions: p,
            incidental: incidental_of(&rows, i, positions),
            period: false,
            description: None,
            to_euro: Some(Betrag::ONE),
        };
        let limit = Betrag::from(250);
        let judged = rows.iter().zip(&own).enumerate();
        judged
            .map(|(i, ((.., z), p))| {
                let l = line(i, z, p);
                let named = json!({ "above_limit": above_limit(&l, limit) });
                (may_be_asset(&l, limit), named_above(&[named], limit).0)
            })
            .collect()
    }

    fn at_19(text: &str, amount: &str) -> PositionFelder {
        PositionFelder {
            steuersatz: Some(read("19".parse().unwrap())),
            ..position(text, amount)
        }
    }

    const OFFICE: &str = "buerobedarf";

    // "Die Zeile" is what all positions of one rate add up to, within one Kategorie (l.112, l.130): a
    // line read as two rows, each part at most 250, is asked with the proposal (ja-anlage-066 nr 1).
    #[test]
    fn a_line_read_as_rows_of_one_kategorie_and_rate_is_one_line() {
        let rows = [(OFFICE, "19", "220.00"), (OFFICE, "19", "60.00")];
        assert_eq!(asked(&rows, &[]), [Some(CONSUMPTION)]);
    }

    // l.130 "Liegt die ganze Zeile bei höchstens 250 Euro netto, wird nicht gefragt" (ja-anlage-061 nr 5,
    // ja-anlage-066 nr 2).
    #[test]
    fn rows_of_one_line_at_most_250_together_are_not_asked() {
        let rows = [(OFFICE, "19", "200.00"), (OFFICE, "19", "50.00")];
        assert!(asked(&rows, &[]).is_empty());
    }

    // l.130 "Ein Stückpreis über 250 Euro … Frage ohne Vorschlag": a part above the limit bounds no piece.
    #[test]
    fn a_part_above_250_asks_without_proposal() {
        let rows = [(OFFICE, "19", "300.00"), (OFFICE, "19", "60.00")];
        assert_eq!(asked(&rows, &[]), [None]);
    }

    // Positions "des Steuersatzes" (l.130): rows of another rate are another line (§ 22 Abs. 2 Nr. 1
    // Satz 2 UStG; ja-anlage-066 nr 3).
    #[test]
    fn rows_of_another_rate_are_another_line() {
        let rows = [(OFFICE, "19", "200.00"), (OFFICE, "7", "100.00")];
        assert!(asked(&rows, &[]).is_empty());
    }

    // Only the Kategorie a program chose does not count (l.134), the rate does (l.130): rows without a Kategorie
    // that counts are a line per rate where their rates are the Beleg's, else one line.
    #[test]
    fn rows_whose_kategorie_does_not_count_are_a_line_per_rate() {
        let row = |n: usize, rate: &str, net: &str| -> Row {
            let z = ZeileFelder {
                netto: Some(read(net.parse().unwrap())),
                steuersatz: Some(read(rate.parse().unwrap())),
                ..Default::default()
            };
            (n, None, z)
        };
        let nets = |by_rate| {
            let rows = vec![row(1, "19", "180.00"), row(2, "7", "120.00"), row(3, "19", "30.00")];
            let (rows, _, numbers) = lines(rows, &[], by_rate);
            let nets: Vec<String> = rows.iter().map(|(.., z)| net(z).unwrap().to_string()).collect();
            (nets, numbers)
        };
        assert_eq!(
            nets(true),
            (vec!["210.00".into(), "120.00".into()], vec![vec![1, 3], vec![2]])
        );
        assert_eq!(nets(false), (vec!["330.00".into()], vec![vec![1, 2, 3]]));
    }

    // A Kategorie that cannot hold an object is no part of the line (l.112, l.125; ja-anlage-066 nr 4).
    #[test]
    fn a_row_of_a_service_is_no_part_of_the_line() {
        let rows = [(OFFICE, "19", "200.00"), ("beratung", "19", "100.00")];
        assert!(asked(&rows, &[]).is_empty());
    }

    // Shipping of the delivery in a row of its own counts whole against each part (l.130, § 255 Abs. 1
    // Satz 2 HGB): 120 + 120 with 15 is asked, each part with it 135 (ja-anlage-066 nr 5).
    #[test]
    fn shipping_in_a_row_of_its_own_counts_against_each_part() {
        let rows = [
            (OFFICE, "19", "120.00"),
            (OFFICE, "19", "120.00"),
            ("porto", "19", "15.00"),
        ];
        assert_eq!(asked(&rows, &[]), [Some(CONSUMPTION)]);
    }

    // Read positions of the rate win over the parts (l.130): one position of 280 is a single price
    // above the limit.
    #[test]
    fn read_positions_of_the_rate_win_over_the_rows() {
        let rows = [(OFFICE, "19", "220.00"), (OFFICE, "19", "60.00")];
        assert_eq!(asked(&rows, &[at_19("Drucker", "280.00")]), [None]);
    }

    // Read complete books are not asked (l.131, ja-anlage-064 nr 1); parts are no read titles, so the
    // same rows without positions are asked with the proposal.
    #[test]
    fn only_read_books_spare_the_question_not_parts() {
        let rows = [(BOOKS, "19", "150.00"), (BOOKS, "19", "136.00")];
        let books = [
            at_19("Handbuch Umsatzsteuer", "150.00"),
            at_19("Lehrbuch Bilanzrecht", "136.00"),
        ];
        assert!(asked(&rows, &books).is_empty());
        assert_eq!(asked(&rows, &[]), [Some(CONSUMPTION)]);
    }

    // l.130 "Sind alle Positionen des Steuersatzes gelesen …": an invoice states the rate for its
    // Entgelt (rechnungsanforderungen-vorsteuer.md l.42, l.43), so on a Beleg of one rate a read
    // position without a printed rate is one of that rate. Each piece with the shipping at most 250:
    // the proposal; the same positions read with their rate: the same.
    #[test]
    fn unrated_positions_of_a_single_rate_beleg_are_of_its_rate() {
        let rows = [(OFFICE, "19", "299.00")];
        let p = [
            ("Bürostuhl", "178.00"),
            ("Schreibtischlampe", "42.00"),
            ("Aktenregal", "69.00"),
            ("Versandkosten", "10.00"),
        ];
        let unrated: Vec<_> = p.iter().map(|(t, a)| position(t, a)).collect();
        assert_eq!(asked(&rows, &unrated), [Some(CONSUMPTION)]);
        let rated: Vec<_> = p.iter().map(|(t, a)| at_19(t, a)).collect();
        assert_eq!(asked(&rows, &rated), [Some(CONSUMPTION)]);
    }

    // l.130 "Ein Stückpreis über 250 Euro …: Frage ohne Vorschlag"; l.128 a device on a phone bill is
    // asked: the question names the position above the limit, so the person sees which item it is.
    #[test]
    fn an_unrated_position_above_250_is_named_in_the_question() {
        let rows = [("telefon_internet", "19", "588.95")];
        let p = [
            position("Grundgebühr Mobilfunk", "39.95"),
            position("Smartphone Modell Beispiel X 128 GB", "549.00"),
        ];
        let judged = judged(&rows, &p);
        assert_eq!(judged.len(), 1);
        assert_eq!(judged[0].0, NONE);
        assert_eq!(
            judged[0].1,
            " Darin liegt die Position „Smartphone Modell Beispiel X 128 GB“ über 250,00 €."
        );
    }

    // A position without a rate on a Beleg of several rates may belong to either (l.130 "des
    // Steuersatzes"): the per-position test stays shut, the question comes without proposal, even
    // where the unrated positions add up to one line.
    #[test]
    fn unrated_positions_of_a_beleg_of_several_rates_give_no_proposal() {
        let rows = [(OFFICE, "19", "299.00"), (BOOKS, "7", "100.00")];
        let p = [
            position("Bürostuhl", "178.00"),
            position("Schreibtischlampe", "42.00"),
            position("Aktenregal", "79.00"),
        ];
        assert_eq!(asked(&rows, &p), [None]);
    }
}
