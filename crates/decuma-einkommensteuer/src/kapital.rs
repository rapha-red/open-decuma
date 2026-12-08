//! Anlage KAP 2025, first scope (kb `einkommensteuer/anlage-kap.md`, "Folgen für die Software"):
//! Kapitalerträge with German withholding from the Steuerbescheinigungen (Muster I, Fassung 2022)
//! with the Anträge of lines 4, 5 and 6, and income without withholding at a broker abroad
//! (interest, dividends, sales of single securities, no investment funds). Loss offsetting in the
//! order of BMF vom 14.05.2025 Rn. 118, Sparer-Pauschbetrag (§ 20 Abs. 9 EStG), the tax
//! (e - 4q) / (4 + k) of § 32d Abs. 1 EStG with Solidaritätszuschlag (§ 4 Satz 4 SolZG) and
//! Kirchensteuer, the credit of withheld taxes rounded up per tax (§ 36 Abs. 3 EStG). The
//! Günstigerprüfung (§ 32d Abs. 6 EStG) compares two Veranlagungen and lives in `veranlagung`.

use std::collections::BTreeMap;

use rust_decimal::{Decimal, RoundingStrategy};
use serde::{Deserialize, Serialize};

use crate::{Fehlt, Offen, OffenArt, Parameter, cent_ab, offen};

const Z: Decimal = Decimal::ZERO;

// --- Angaben ----------------------------------------------------------------------------------

/// A Steuerbescheinigung of a German bank for 2025 (Muster I, Fassung BMF vom 23.05.2022): the
/// fields the Anlage KAP 2025 takes.
#[derive(Clone, Debug, Default, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Steuerbescheinigung {
    /// The bank that issued it.
    #[serde(default)]
    pub issuer: String,
    /// Höhe der Kapitalerträge (line 7).
    #[serde(default)]
    pub kapitalertraege: Decimal,
    /// Of which gains from the sale of shares (line 8).
    #[serde(default)]
    pub aktiengewinne: Decimal,
    /// Not offset loss without share losses (line 12).
    #[serde(default)]
    pub verlust_ohne_aktien: Decimal,
    /// Not offset loss from the sale of shares (line 13).
    #[serde(default)]
    pub verlust_aktien: Decimal,
    /// The losses of lines 12 and 13 are certified (Verlustbescheinigung, § 43a Abs. 3 Satz 4 EStG);
    /// without it the bank carries them forward itself.
    #[serde(default)]
    pub verlustbescheinigung: bool,
    /// Losses from Termingeschäfte still shown apart for 2025 (line 14).
    #[serde(default)]
    pub verlust_termingeschaefte: Decimal,
    /// Losses from default, write-off or transfer of worthless assets (line 15).
    #[serde(default)]
    pub verlust_ausfall: Decimal,
    /// Sparer-Pauschbetrag used (line 16, or 17 when the certificate is not declared).
    #[serde(default)]
    pub sparer_pauschbetrag: Decimal,
    /// Withheld Kapitalertragsteuer, Solidaritätszuschlag, Kirchensteuer (lines 37 to 39).
    #[serde(default)]
    pub kapitalertragsteuer: Decimal,
    #[serde(default)]
    pub solidaritaetszuschlag: Decimal,
    #[serde(default)]
    pub kirchensteuer: Decimal,
    /// Foreign tax the bank credited (line 40) and creditable foreign tax not yet credited (line 41).
    #[serde(default)]
    pub quellensteuer_angerechnet: Decimal,
    #[serde(default)]
    pub quellensteuer_nicht_angerechnet: Decimal,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ForeignKind {
    Interest,
    Dividend,
    /// Gain (positive) or loss (negative) from the sale of shares (Aktien).
    ShareSale,
    /// Gain or loss from the sale of other single securities (bonds, certificates) or a
    /// Termingeschäft.
    OtherSale,
    /// A distribution or sale of an investment fund (ETF): Anlage KAP-INV, not computed.
    InvestmentFund,
}

/// An amount in a currency with the rate of its day (units of the currency per euro; none: euro).
#[derive(Clone, Debug, Default, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Converted {
    pub amount: Decimal,
    #[serde(default)]
    pub rate: Option<Decimal>,
}

impl Converted {
    fn eur(&self) -> Decimal {
        match self.rate {
            Some(k) if !k.is_zero() => self.amount / k,
            _ => self.amount,
        }
    }
}

/// Income at a broker or bank abroad, without German withholding (lines 19 to 23, 41).
#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ForeignItem {
    pub kind: ForeignKind,
    /// The income on the day of receipt, or for a sale the proceeds after costs on the day of sale
    /// (a gain or loss when `acquisition` is none).
    #[serde(flatten)]
    pub amount: Converted,
    /// A sale: the acquisition costs on the day of acquisition (§ 20 Abs. 4 Satz 1 EStG).
    #[serde(default)]
    pub acquisition: Option<Converted>,
    /// Foreign tax paid, in the currency of `amount`.
    #[serde(default)]
    pub quellensteuer: Option<Decimal>,
    /// The part of it the foreign state refunds under its treaty (0 when none).
    #[serde(default)]
    pub ermaessigungsanspruch: Option<Decimal>,
    /// A sale of only part of the units of one security bought at several times: which acquisition
    /// costs apply is not computed yet; the person enters lines 19 and 20, 22 or 23 herself.
    #[serde(default)]
    pub teilverkauf_aus_mehreren_kaufposten: bool,
}

impl ForeignItem {
    /// The amount in euro: income, or proceeds minus acquisition costs.
    pub fn eur(&self) -> Decimal {
        self.amount.eur() - self.acquisition.as_ref().map_or(Z, Converted::eur)
    }
}

/// The Kapitalerträge of one Person.
#[derive(Clone, Debug, Default, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Kapital {
    #[serde(default)]
    pub steuerbescheinigungen: Vec<Steuerbescheinigung>,
    #[serde(default)]
    pub foreign: Vec<ForeignItem>,
    /// Line 4: Antrag auf Günstigerprüfung.
    #[serde(default)]
    pub guenstigerpruefung: bool,
    /// Line 5: Antrag auf Überprüfung des Steuereinbehalts; none: set where it lowers the tax.
    #[serde(default)]
    pub ueberpruefung: Option<bool>,
    /// Sparer-Pauschbetrag a bank used on income not declared (line 17, besides certificates entered).
    #[serde(default)]
    pub sparer_pauschbetrag_nicht_erklaert: Decimal,
    /// Remaining loss carry-forwards of the last Bescheid: from shares and other.
    #[serde(default)]
    pub verlustvortrag_aktien: Decimal,
    #[serde(default)]
    pub verlustvortrag_sonstige: Decimal,
}

impl Kapital {
    pub fn leer(&self) -> bool {
        self.steuerbescheinigungen.is_empty()
            && self.foreign.is_empty()
            && !self.guenstigerpruefung
            && self.sparer_pauschbetrag_nicht_erklaert.is_zero()
    }
}

/// The lines of the Anlage KAP 2025 this module fills, as printed (Jahresdokumentation E10 2025,
/// "KAP - Felder", Drucktext).
pub const ZEILEN: &[(&str, &str)] = &[
    ("4", "Ich beantrage die Günstigerprüfung für sämtliche Kapitalerträge."),
    (
        "5",
        "Ich beantrage eine Überprüfung des Steuereinbehalts für bestimmte Kapitalerträge.",
    ),
    (
        "6",
        "Ich bin kirchensteuerpflichtig und habe Kapitalerträge erzielt, von denen Kapitalertragsteuer, aber keine Kirchensteuer einbehalten wurde.",
    ),
    ("7", "Kapitalerträge"),
    ("8", "In Zeile 7 enthaltene Gewinne aus Aktienveräußerungen"),
    (
        "12",
        "Nicht ausgeglichene Verluste ohne Verluste aus der Veräußerung von Aktien",
    ),
    ("13", "Nicht ausgeglichene Verluste aus der Veräußerung von Aktien"),
    ("14", "Verluste aus Termingeschäften"),
    (
        "15",
        "Verluste aus der ganzen oder teilweisen Uneinbringlichkeit einer Kapitalforderung, Ausbuchung, Übertragung wertlos gewordener Wirtschaftsgüter oder aus einem sonstigen Ausfall",
    ),
    (
        "16",
        "In Anspruch genommener Sparer-Pauschbetrag, der auf die in den Zeilen 7 bis 15, 30 und 33 erklärten Kapitalerträge entfällt",
    ),
    (
        "17",
        "In Anspruch genommener Sparer-Pauschbetrag, der auf die in der Anlage KAP nicht erklärten Kapitalerträge entfällt",
    ),
    (
        "19",
        "Ausländische Kapitalerträge (ohne Beträge laut den Zeilen 26a und 52)",
    ),
    (
        "20",
        "In den Zeilen 18 und 19 enthaltene Gewinne aus Aktienveräußerungen",
    ),
    (
        "22",
        "In den Zeilen 18 und 19 enthaltene Verluste ohne Verluste aus der Veräußerung von Aktien",
    ),
    (
        "23",
        "In den Zeilen 18 und 19 enthaltene Verluste aus der Veräußerung von Aktien",
    ),
    ("37", "Kapitalertragsteuer"),
    ("38", "Solidaritätszuschlag"),
    ("39", "Kirchensteuer zur Kapitalertragsteuer"),
    ("40", "Angerechnete ausländische Steuern"),
    ("41", "Anrechenbare noch nicht angerechnete ausländische Steuern"),
];

/// The printed text of a line.
pub fn zeile_text(z: &str) -> &'static str {
    ZEILEN.iter().find(|(n, _)| *n == z).map_or("", |(_, t)| t)
}

// --- Open points --------------------------------------------------------------------------------

pub const ERMAESSIGUNGSANSPRUCH: Offen = offen(
    "kap_ermaessigungsanspruch",
    OffenArt::Rueckfrage,
    "Für eine ausländische Quellensteuer fehlt, ob der Staat nach einem Abkommen einen Teil erstattet (Ermäßigungsanspruch). Gib den Betrag an, gegebenenfalls 0.",
    "A foreign withholding tax has no statement whether the state refunds part of it under a treaty. Enter the refundable amount, 0 if none.",
);
pub const INVESTMENTFONDS: Offen = offen(
    "kap_investmentfonds",
    OffenArt::Freigabe,
    "Erträge aus Investmentfonds (zum Beispiel ETFs) im Ausland gehören in die Anlage KAP-INV, die Decuma noch nicht rechnet. Nimm sie hier heraus und trag sie in Mein ELSTER in die Anlage KAP-INV ein.",
    "Income from investment funds (for example ETFs) abroad belongs in Anlage KAP-INV, which Decuma does not compute yet. Remove it here and enter it in Anlage KAP-INV in Mein ELSTER.",
);
pub const TEILVERKAUF: Offen = offen(
    "kap_teilverkauf_mehrere_kaufposten",
    OffenArt::NotComputed,
    "Du hast nur einen Teil der Stücke eines Wertpapiers verkauft, die du zu verschiedenen Zeitpunkten gekauft hattest. Den Gewinn dieses Verkaufs rechnet Decuma noch nicht. Trag ihn selbst in Anlage KAP, Zeile 19, ein, und dazu einen Gewinn aus Aktien in Zeile 20, einen Verlust aus Aktien in Zeile 23 oder einen anderen Verlust in Zeile 22.",
    "You sold only part of the units of a security you had bought at different times. Decuma does not compute the gain of this sale yet. Enter it yourself in Anlage KAP, line 19, and also a gain from shares in line 20, a loss from shares in line 23 or another loss in line 22.",
);
pub const GUENSTIGER_BEIDE: Offen = offen(
    "kap_guenstigerpruefung_beide",
    OffenArt::Rueckfrage,
    "Bei der Zusammenveranlagung gilt die Günstigerprüfung nur für die Kapitalerträge von euch beiden. Soll sie für beide gelten?",
    "Under joint assessment the Günstigerprüfung covers the capital income of both of you. Should it apply to both?",
);
pub const ZEILE_17_GUENSTIGER: Offen = offen(
    "kap_zeile_17_guenstigerpruefung",
    OffenArt::Rueckfrage,
    "Mit der Günstigerprüfung gehören alle Kapitalerträge in die Erklärung. Ein Sparer-Pauschbetrag auf nicht erklärte Erträge zeigt, dass eine Steuerbescheinigung fehlt: Trag sie ein.",
    "With the Günstigerprüfung all capital income belongs in the return. A Sparer-Pauschbetrag used on income not declared shows that a Steuerbescheinigung is missing: enter it.",
);
pub const GUENSTIGER_KIRCHENSTEUER: Offen = offen(
    "kap_guenstigerpruefung_kirchensteuer",
    OffenArt::Schaetzung,
    "Mit Kirchensteuerpflicht vergleicht das Finanzamt in der Günstigerprüfung auch die Kirchensteuer nach dem Recht deines Landes. Die Schätzung rechnet die Kapitalerträge mit 25 Prozent.",
    "With church tax the tax office's comparison includes the church tax by the law of your Land. The estimate taxes the capital income at 25 percent.",
);
pub const VERLUST_EHEGATTEN: Offen = offen(
    "kap_verlust_ehegatten",
    OffenArt::Schaetzung,
    "Eine Person hat einen Verlust aus Kapitalvermögen, die andere Erträge. Das Finanzamt gleicht beides zwischen euch aus; die Schätzung rechnet jede Person für sich.",
    "One person has a loss from capital income, the other income. The tax office offsets them between you; the estimate computes each person alone.",
);
pub const VERLUST_ZUORDNUNG: Offen = offen(
    "kap_verlust_zuordnung",
    OffenArt::Schaetzung,
    "Ein Verlust aus einem Wertpapierverkauf trifft im selben Jahr auf Gewinne aus Aktien und einen Verlustvortrag aus Aktien. Wie das Finanzamt ihn zuordnet, ändert die Steuer; die Schätzung nennt hier keine Zahl.",
    "A loss from a securities sale meets gains from shares and a carried-forward share loss in the same year. How the tax office allocates it changes the tax; the estimate gives no figure here.",
);
pub const VERLUST_BEI_BANK: Offen = offen(
    "kap_verlust_bei_der_bank",
    OffenArt::Fachlich,
    "Ein Verlust ohne Verlustbescheinigung bleibt bei der Bank und wird dort ins Folgejahr übertragen; er zählt in dieser Erklärung nicht.",
    "A loss without a loss certificate stays with the bank and is carried forward there; it does not count in this return.",
);

// --- Result -------------------------------------------------------------------------------------

/// Why the Anlage KAP is filed (§ 32d Abs. 3, 4, 6 EStG, § 43 Abs. 5 EStG).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Anlass {
    /// The withholding settles the tax (§ 43 Abs. 5 EStG).
    #[default]
    NichtNoetig,
    /// Income without withholding or Kirchensteuer not withheld (§ 32d Abs. 3, § 51a Abs. 2d EStG).
    Pflicht,
    /// The Antrag of line 5 lowers the tax (§ 32d Abs. 4 EStG).
    AntragLohnt,
    /// An Antrag of line 4 or 5 is made.
    Antrag,
}

/// One Person's Anlage KAP.
#[derive(Clone, Debug, Default, Serialize, schemars::JsonSchema)]
pub struct KapPerson {
    pub person: usize,
    pub anlass: Anlass,
    /// Lines 4, 5, 6 (true when ticked).
    pub antraege: BTreeMap<String, bool>,
    /// The amount lines by their number ("7", "19", "41"); a line not filled is absent.
    pub zeilen: BTreeMap<String, Decimal>,
    /// The share of the Sparer-Pauschbetrag deducted in the Veranlagung.
    pub sparer_pauschbetrag: Decimal,
    /// Einkünfte aus Kapitalvermögen after loss offsetting and Sparer-Pauschbetrag.
    pub einkuenfte: Decimal,
    /// Foreign tax credited (§ 32d Abs. 5 EStG).
    pub quellensteuer: Decimal,
    /// Remaining loss carry-forwards: shares, other.
    pub verlustvortrag_aktien: Decimal,
    pub verlustvortrag_sonstige: Decimal,
    /// The tax of § 32d Abs. 1 EStG on `einkuenfte` and its Zuschläge.
    pub einkommensteuer: Decimal,
    pub solidaritaetszuschlag: Decimal,
    pub kirchensteuer: Decimal,
    /// Withheld taxes credited (lines 37 to 39), when the certificates are assessed.
    pub anrechnung_kapitalertragsteuer: Decimal,
    pub anrechnung_solidaritaetszuschlag: Decimal,
    pub anrechnung_kirchensteuer: Decimal,
    /// The certificates are assessed again (line 4 or 5); with line 6 alone only the Kirchensteuer is.
    pub neu_berechnet: bool,
}

/// The Anlage KAP of one computation (one Person, or both under the Zusammenveranlagung).
#[derive(Clone, Debug, Default, Serialize, schemars::JsonSchema)]
pub struct KapErgebnis {
    pub personen: Vec<KapPerson>,
    /// Sums over the Personen.
    pub einkuenfte: Decimal,
    pub quellensteuer: Decimal,
    /// Foreign tax creditable before the cap of the tax of § 32d Abs. 1 (for the Günstigerprüfung).
    pub quellensteuer_anrechenbar: Decimal,
    pub einkommensteuer: Decimal,
    pub solidaritaetszuschlag: Decimal,
    pub kirchensteuer: Decimal,
    /// Rounded up to full euro per tax (§ 36 Abs. 3 EStG).
    pub anrechnung_kapitalertragsteuer: Decimal,
    pub anrechnung_solidaritaetszuschlag: Decimal,
    pub anrechnung_kirchensteuer: Decimal,
    /// The Günstigerprüfung is applied for (line 4, both Personen under the Zusammenveranlagung).
    pub guenstigerpruefung: bool,
    pub offen: Vec<Offen>,
}

impl KapErgebnis {
    /// Credited withheld taxes in total.
    pub fn anrechnung(&self) -> Decimal {
        self.anrechnung_kapitalertragsteuer + self.anrechnung_solidaritaetszuschlag + self.anrechnung_kirchensteuer
    }
}

fn auf(x: Decimal) -> Decimal {
    x.round_dp_with_strategy(0, RoundingStrategy::ToPositiveInfinity)
}

/// The pots of one Person after the loss offsetting of Rn. 118, before the Sparer-Pauschbetrag.
struct Topf {
    summe: Decimal,
    vortrag_aktien: Decimal,
    vortrag_sonstige: Decimal,
    zuordnung_offen: bool,
}

/// Loss offsetting in the order of BMF vom 14.05.2025 Rn. 118 (§ 20 Abs. 6 EStG): shares of the
/// year, other income of the year (a remaining other loss also against share gains), the share
/// carry-forward against remaining share gains, the other carry-forward against what remains.
fn verrechnen(aktien: &[Decimal], sonstige: &[Decimal], vortrag_aktien: Decimal, vortrag_sonstige: Decimal) -> Topf {
    let mut a: Decimal = aktien.iter().sum();
    let mut va = vortrag_aktien;
    if a < Z {
        va += -a;
        a = Z;
    }
    let mut s: Decimal = sonstige.iter().sum();
    // Whether a loss of the year first reduces share gains or other income is not decided when a
    // share carry-forward follows (kb "Offene Punkte").
    let zuordnung_offen = sonstige.iter().any(|x| *x < Z) && a > Z && va > Z;
    if s < Z && a > Z {
        let m = a.min(-s);
        a -= m;
        s += m;
    }
    let m = a.min(va);
    a -= m;
    va -= m;
    let mut summe = a + s;
    let mut vs = vortrag_sonstige;
    if summe > Z {
        let m = summe.min(vs);
        summe -= m;
        vs -= m;
    } else {
        vs += -summe;
        summe = Z;
    }
    Topf {
        summe,
        vortrag_aktien: va,
        vortrag_sonstige: vs,
        zuordnung_offen,
    }
}

/// What one Person declares and how (before the Sparer-Pauschbetrag).
struct Erklaert {
    topf: Topf,
    /// Foreign tax creditable (after the treaty claim, at most the rate per item), certificates' 40 and 41.
    quellensteuer: Decimal,
    zeilen: BTreeMap<String, Decimal>,
    /// Withheld taxes of the declared certificates (exact).
    kapest: Decimal,
    solz: Decimal,
    kist: Decimal,
}

fn add(z: &mut BTreeMap<String, Decimal>, k: &str, v: Decimal) {
    if !v.is_zero() {
        *z.entry(k.into()).or_insert(Z) += v;
    }
}

fn erklaeren(
    p: &Parameter,
    k: &Kapital,
    zertifikate: bool,
    offen: &mut Vec<Offen>,
    pi: usize,
) -> Result<Erklaert, Fehlt> {
    let hoechst = p.d("kapital", "quellensteuer_hoechstens")?;
    let (mut aktien, mut sonstige) = (vec![], vec![]);
    let mut z = BTreeMap::new();
    let mut q = Z;
    let (mut kapest, mut solz, mut kist) = (Z, Z, Z);
    if zertifikate {
        for b in &k.steuerbescheinigungen {
            add(&mut z, "7", b.kapitalertraege);
            add(&mut z, "8", b.aktiengewinne);
            aktien.push(b.aktiengewinne);
            sonstige.push(b.kapitalertraege - b.aktiengewinne);
            if b.verlustbescheinigung {
                add(&mut z, "12", b.verlust_ohne_aktien);
                add(&mut z, "13", b.verlust_aktien);
                sonstige.push(-b.verlust_ohne_aktien);
                aktien.push(-b.verlust_aktien);
            } else if b.verlust_ohne_aktien > Z || b.verlust_aktien > Z {
                push(offen, VERLUST_BEI_BANK.fuer(pi));
            }
            add(&mut z, "14", b.verlust_termingeschaefte);
            add(&mut z, "15", b.verlust_ausfall);
            sonstige.push(-b.verlust_termingeschaefte - b.verlust_ausfall);
            add(&mut z, "37", b.kapitalertragsteuer);
            add(&mut z, "38", b.solidaritaetszuschlag);
            add(&mut z, "39", b.kirchensteuer);
            add(&mut z, "40", b.quellensteuer_angerechnet);
            add(&mut z, "41", b.quellensteuer_nicht_angerechnet);
            q += b.quellensteuer_angerechnet + b.quellensteuer_nicht_angerechnet;
            kapest += b.kapitalertragsteuer;
            solz += b.solidaritaetszuschlag;
            kist += b.kirchensteuer;
        }
        // Line 16 is filled for declared certificates, "gegebenenfalls 0".
        z.insert(
            "16".into(),
            k.steuerbescheinigungen.iter().map(|b| b.sparer_pauschbetrag).sum(),
        );
    }
    let mut ausland = false;
    for f in &k.foreign {
        if f.kind == ForeignKind::InvestmentFund {
            push(offen, INVESTMENTFONDS.fuer(pi));
            continue;
        }
        ausland = true;
        if f.teilverkauf_aus_mehreren_kaufposten {
            push(offen, TEILVERKAUF.fuer(pi));
            continue;
        }
        let b = f.eur();
        add(&mut z, "19", b);
        match f.kind {
            ForeignKind::ShareSale if b > Z => add(&mut z, "20", b),
            ForeignKind::ShareSale => add(&mut z, "23", -b),
            _ if b < Z => add(&mut z, "22", -b),
            _ => {}
        }
        if f.kind == ForeignKind::ShareSale {
            aktien.push(b);
        } else {
            sonstige.push(b);
        }
        if let Some(qs) = f.quellensteuer.filter(|x| *x > Z) {
            let Some(erm) = f.ermaessigungsanspruch else {
                push(offen, ERMAESSIGUNGSANSPRUCH.fuer(pi));
                continue;
            };
            let kurs = Converted {
                amount: qs - erm,
                rate: f.amount.rate,
            };
            let anrechenbar = cent_ab(kurs.eur().max(Z).min(b.max(Z) * hoechst));
            add(&mut z, "41", anrechenbar);
            q += anrechenbar;
        }
    }
    if ausland && !z.contains_key("19") {
        z.insert("19".into(), Z);
    }
    Ok(Erklaert {
        topf: verrechnen(&aktien, &sonstige, k.verlustvortrag_aktien, k.verlustvortrag_sonstige),
        quellensteuer: q,
        zeilen: z,
        kapest,
        solz,
        kist,
    })
}

fn push(v: &mut Vec<Offen>, o: Offen) {
    if !v.contains(&o) {
        v.push(o);
    }
}

/// The cent of the tax of § 32d Abs. 1 EStG and of its Kirchensteuer: the configured rule
/// `kapital_rundung.steuer` (half-up, § 51a Abs. 2d Satz 1 EStG with BMF vom 14.05.2025 Rn. 183a).
fn cent_32d(p: &Parameter, x: Decimal) -> Result<Decimal, Fehlt> {
    Ok(match p.wert("kapital_rundung", "steuer")?.as_str() {
        Some("cent_kaufmaennisch") => x.round_dp_with_strategy(2, RoundingStrategy::MidpointAwayFromZero),
        _ => cent_ab(x),
    })
}

/// The tax of § 32d Abs. 1 Satz 1 to 5 EStG: (e - 4q) / (4 + k) for a rate of 25 Prozent, the
/// foreign tax at most what makes it zero, to the cent (`cent_32d`). Returns (tax, credited foreign
/// tax).
pub fn steuer_32d(
    p: &Parameter,
    e: Decimal,
    q: Decimal,
    kirchensteuersatz: Decimal,
) -> Result<(Decimal, Decimal), Fehlt> {
    let satz = p.d("kapital", "satz")?;
    let n = Decimal::ONE / satz;
    let q = q.min(e * satz).max(Z);
    let roh = (e - n * q) / (n + kirchensteuersatz);
    Ok((cent_32d(p, roh)?.max(Z), q))
}

/// The Anlage KAP of the Personen of one computation. `kirchensteuer`: the rate per Person as a
/// fraction (0,09), zero without Kirchensteuerpflicht; `zusammen`: Zusammenveranlagung with the
/// joint Sparer-Pauschbetrag (§ 20 Abs. 9 Satz 2 und 3 EStG). Index `i` of `personen` is the
/// Person `nummern[i]` of the household.
pub fn rechnen(
    p: &Parameter,
    personen: &[&Kapital],
    nummern: &[usize],
    kirchensteuer: &[Decimal],
    zusammen: bool,
) -> Result<KapErgebnis, Fehlt> {
    let mut r = KapErgebnis::default();
    let guenstiger: Vec<bool> = personen.iter().map(|k| k.guenstigerpruefung).collect();
    if zusammen && guenstiger.iter().any(|g| *g) && !guenstiger.iter().all(|g| *g) {
        push(&mut r.offen, GUENSTIGER_BEIDE);
    }
    r.guenstigerpruefung = guenstiger.iter().all(|g| *g) && !guenstiger.is_empty();
    // The Person's variants: with line 5 and without.
    let mut wahl: Vec<(Erklaert, bool, bool)> = vec![];
    for (i, k) in personen.iter().enumerate() {
        let pi = nummern[i];
        if k.guenstigerpruefung && k.sparer_pauschbetrag_nicht_erklaert > Z {
            push(&mut r.offen, ZEILE_17_GUENSTIGER.fuer(pi));
        }
        let mit_zert = !k.steuerbescheinigungen.is_empty();
        let zeile6 = kirchensteuer[i] > Z
            && k.steuerbescheinigungen
                .iter()
                .any(|b| b.kapitalertragsteuer > Z && b.kirchensteuer.is_zero());
        let ueberpruefung = match (k.guenstigerpruefung, k.ueberpruefung) {
            (true, _) => true,
            (_, Some(u)) => u,
            // Set where the reassessment of the certificates lowers the tax (exact withheld amounts:
            // the rounding up of the credit is no reason).
            (_, None) if mit_zert => {
                let mut o = vec![];
                let mit = erklaeren(p, k, true, &mut o, pi)?;
                let ohne = erklaeren(p, k, zeile6, &mut o, pi)?;
                let frei = p.d("kapital", "sparer_pauschbetrag")? - k.sparer_pauschbetrag_nicht_erklaert;
                let frei_ohne = if zeile6 {
                    frei
                } else {
                    frei - k
                        .steuerbescheinigungen
                        .iter()
                        .map(|b| b.sparer_pauschbetrag)
                        .sum::<Decimal>()
                };
                belastung(p, &mit, frei, kirchensteuer[i], true, zeile6)?
                    < belastung(p, &ohne, frei_ohne, kirchensteuer[i], false, zeile6)?
            }
            _ => false,
        };
        let deklariert = mit_zert && (ueberpruefung || zeile6);
        let x = erklaeren(p, k, deklariert, &mut r.offen, pi)?;
        wahl.push((x, ueberpruefung && mit_zert, zeile6));
    }
    // Sparer-Pauschbetrag (§ 20 Abs. 9 EStG): after the loss offsetting, reduced by what banks used
    // on income not declared, never creating a loss; jointly half each, the unused half to the other.
    let voll = p.d("kapital", "sparer_pauschbetrag")?;
    let nicht_erklaert: Vec<Decimal> = (0..personen.len())
        .map(|i| {
            let k = personen[i];
            let zert: Decimal = if wahl[i].0.zeilen.contains_key("16") {
                Z
            } else {
                k.steuerbescheinigungen.iter().map(|b| b.sparer_pauschbetrag).sum()
            };
            k.sparer_pauschbetrag_nicht_erklaert + zert
        })
        .collect();
    let anteil: Vec<Decimal> = (0..personen.len()).map(|i| voll - nicht_erklaert[i]).collect();
    let mut pausch: Vec<Decimal> = (0..personen.len())
        .map(|i| wahl[i].0.topf.summe.min(anteil[i]).max(Z))
        .collect();
    if zusammen && personen.len() == 2 {
        let gesamt = (p.d("kapital", "sparer_pauschbetrag_zusammen")? - nicht_erklaert[0] - nicht_erklaert[1]).max(Z);
        let mut rest = (gesamt - pausch[0] - pausch[1]).max(Z);
        for i in 0..2 {
            let m = rest.min(wahl[i].0.topf.summe - pausch[i]).max(Z);
            pausch[i] += m;
            rest -= m;
        }
        let summe: Vec<Decimal> = wahl.iter().map(|w| w.0.topf.summe).collect();
        let verlust = |i: usize| wahl[i].0.topf.vortrag_sonstige > personen[i].verlustvortrag_sonstige;
        if (verlust(0) && summe[1] > Z) || (verlust(1) && summe[0] > Z) {
            push(&mut r.offen, VERLUST_EHEGATTEN);
        }
    }
    for (i, (x, neu, zeile6)) in wahl.into_iter().enumerate() {
        let k = personen[i];
        let pi = nummern[i];
        if x.topf.zuordnung_offen {
            push(&mut r.offen, VERLUST_ZUORDNUNG.fuer(pi));
        }
        let e = x.topf.summe - pausch[i];
        let (t, q) = steuer_32d(p, e, x.quellensteuer, kirchensteuer[i])?;
        let x_q = x.quellensteuer;
        let mut kp = KapPerson {
            person: pi,
            zeilen: x.zeilen,
            sparer_pauschbetrag: pausch[i],
            einkuenfte: e,
            quellensteuer: q,
            verlustvortrag_aktien: x.topf.vortrag_aktien,
            verlustvortrag_sonstige: x.topf.vortrag_sonstige,
            neu_berechnet: neu,
            ..Default::default()
        };
        let ausland = kp.zeilen.contains_key("19");
        // With line 6 alone the withheld Kapitalertragsteuer stays final; only the Kirchensteuer
        // is assessed on the tax of the formula (§ 51a Abs. 2d EStG).
        kp.einkommensteuer = if zeile6 && !neu { (t - x.kapest).max(Z) } else { t };
        kp.solidaritaetszuschlag = soli(p, kp.einkommensteuer)?;
        // Each Person with her own rate k (§ 32d Abs. 1 Satz 5 EStG).
        kp.kirchensteuer = cent_32d(p, t * kirchensteuer[i])?;
        if neu {
            kp.anrechnung_kapitalertragsteuer = x.kapest;
            kp.anrechnung_solidaritaetszuschlag = x.solz;
            kp.anrechnung_kirchensteuer = x.kist;
        }
        kp.anlass = if ausland || zeile6 {
            Anlass::Pflicht
        } else if neu && k.ueberpruefung.is_none() && !k.guenstigerpruefung {
            Anlass::AntragLohnt
        } else if neu || k.guenstigerpruefung {
            Anlass::Antrag
        } else {
            Anlass::NichtNoetig
        };
        if kp.anlass == Anlass::NichtNoetig {
            // The withholding settles the tax: no Anlage KAP for this Person.
            kp.zeilen.clear();
            kp.einkommensteuer = Z;
            kp.solidaritaetszuschlag = Z;
            kp.kirchensteuer = Z;
        } else {
            kp.antraege.insert("4".into(), k.guenstigerpruefung);
            kp.antraege.insert("5".into(), neu);
            kp.antraege.insert("6".into(), zeile6);
            // Line 17 is filed with the Anlage ("gegebenenfalls 0"), never with line 4.
            if !k.guenstigerpruefung {
                kp.zeilen.insert("17".into(), nicht_erklaert[i]);
            }
        }
        r.einkuenfte += kp.einkuenfte;
        r.quellensteuer += kp.quellensteuer;
        r.quellensteuer_anrechenbar += x_q;
        r.einkommensteuer += kp.einkommensteuer;
        r.kirchensteuer += kp.kirchensteuer;
        r.anrechnung_kapitalertragsteuer += kp.anrechnung_kapitalertragsteuer;
        r.anrechnung_solidaritaetszuschlag += kp.anrechnung_solidaritaetszuschlag;
        r.anrechnung_kirchensteuer += kp.anrechnung_kirchensteuer;
        r.personen.push(kp);
    }
    // Once on the tax of the computation, under the Zusammenveranlagung the joint one (§ 3 Abs. 2
    // SolZG): never a sum of cut per-Person amounts.
    r.solidaritaetszuschlag = soli(p, r.einkommensteuer)?;
    r.anrechnung_kapitalertragsteuer = auf(r.anrechnung_kapitalertragsteuer);
    r.anrechnung_solidaritaetszuschlag = auf(r.anrechnung_solidaritaetszuschlag);
    r.anrechnung_kirchensteuer = auf(r.anrechnung_kirchensteuer);
    Ok(r)
}

/// What one Person pays on her declared capital income net of the credited withheld taxes, with the
/// Sparer-Pauschbetrag `frei` left for it (the comparison for line 5).
fn belastung(
    p: &Parameter,
    x: &Erklaert,
    frei: Decimal,
    k: Decimal,
    neu: bool,
    zeile6: bool,
) -> Result<Decimal, Fehlt> {
    let e = (x.topf.summe - frei.max(Z)).max(Z);
    let (t, _) = steuer_32d(p, e, x.quellensteuer, k)?;
    let est = if zeile6 && !neu { (t - x.kapest).max(Z) } else { t };
    let angerechnet = if neu { x.kapest + x.solz + x.kist } else { Z };
    Ok(est + soli(p, est)? + cent_32d(p, t * k)? - angerechnet)
}

/// Solidaritätszuschlag on the tax of § 32d Abs. 3 and 4 EStG: always the full rate, no
/// Freigrenze, fractions of a cent dropped (§ 3 Abs. 3 Satz 2, § 4 Satz 3 und 4 SolZG).
pub fn soli(p: &Parameter, steuer: Decimal) -> Result<Decimal, Fehlt> {
    Ok(cent_ab(steuer * p.d("kapital", "solz_satz")?))
}
