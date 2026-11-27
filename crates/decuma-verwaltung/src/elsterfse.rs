//! The Fragebogen zur steuerlichen Erfassung as the official ELSTER data set (Verfahren ElsterFSE,
//! Datenarten `KapG` and `EUn`, version 202401; kb verwaltung/fragebogen-datensatz-elsterfse.md and
//! verwaltung/gruendung-einzelunternehmen.md). Pure: [`questions`] lists what the person still has
//! to answer, [`xml`] is the one writer of the format (golden files tests/cases/golden/elsterfse-*.xml,
//! checked by scripts/orakel/elsterfse-pruefen.sh: the official schema and the rules of the
//! Jahresdokumentation). Choices (Kleinunternehmer or Verzicht, Soll or Ist, USt-IdNr.,
//! Gewinnermittlungsart) are written only from an answer of the person, never preset; an unanswered
//! optional field is left out. The product is never named as Vertreter, Steuerberater or
//! Empfangsbevollmächtigter: those sections hold only persons the person enters (here: the
//! Geschäftsführer as Vertreter of a KapG), the others are not written.
//!
//! Version 202501 (ERiC 44.3.6.0) differs in order and content (internal note, read from the
//! schemas on 2026-11-27): KapG moves `BankKonto` before `Komm` of the Geschäftsleitung, allows one
//! telephone number and drops `Web` there, adds `EoriNr`, drops `SteuerschuldnerschaftLE/
//! NachweisBeantragt` and `Nachreichung/WeitereUnterl`; EUn moves `Betrieb/BetrBeginn` after the
//! Betriebsstätten, moves `Organschaft`, adds `AbwWJ` and `EoriNr`, puts `EntsprichtWohnanschrift`
//! under `AdrBetr` and changes the codes of `GruendungsArt` to `01`, `02`, `03`, `99`; its
//! Testmerker is mandatory (test cases only). This writer refuses any version but 202401.

use std::fmt::Write as _;

use chrono::NaiveDate;
use decuma_commands::Sprache;
use decuma_core::Betrag;
use rust_decimal::RoundingStrategy;
use serde::{Deserialize, Serialize};

/// The only version written; the rule data `verwaltung gruendung` names it.
pub const VERSION: &str = "202401";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
pub enum Datenart {
    /// GmbH, UG (haftungsbeschränkt).
    KapG,
    /// Einzelunternehmen.
    EUn,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[schemars(rename = "FragebogenRechtsform")]
#[serde(rename_all = "snake_case")]
pub enum Rechtsform {
    Gmbh,
    Ug,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Einlage {
    Bar,
    Sach,
}

/// What the person says the activity is; the product does not classify it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Activity {
    Gewerbe,
    FreierBeruf,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[schemars(rename = "FragebogenGewinnermittlung")]
#[serde(rename_all = "snake_case")]
pub enum Gewinnermittlung {
    /// § 4 Abs. 3 EStG, code 01.
    Einnahmenueberschussrechnung,
    /// Bücher und Abschlüsse, code 02: an Eröffnungsbilanz is due.
    Betriebsvermoegensvergleich,
}

/// The answer on the Kleinunternehmerregelung (§ 19 UStG).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Kleinunternehmer {
    Applies,
    Waived,
}

/// Soll- or Istversteuerung; Ist with the reason the person gives.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Besteuerung {
    Soll,
    /// Gesamtumsatz below the limit of § 20 Satz 1 Nr. 1 UStG.
    IstUmsatz,
    /// Exemption from bookkeeping (§ 20 Satz 1 Nr. 2 UStG).
    IstBefreiung,
    /// Freier Beruf (§ 20 Satz 1 Nr. 3 UStG); Einzelunternehmen only.
    IstFreierBeruf,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, schemars::JsonSchema)]
#[schemars(rename = "FragebogenAddress")]
#[serde(deny_unknown_fields)]
pub struct Address {
    /// Street and house number, as written ("Musterweg 5a").
    pub street: String,
    pub postcode: String,
    pub city: String,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, schemars::JsonSchema)]
#[schemars(rename = "FragebogenPerson")]
#[serde(deny_unknown_fields)]
pub struct Person {
    pub last_name: String,
    pub first_name: String,
    pub date_of_birth: Option<NaiveDate>,
    #[serde(default)]
    pub address: Option<Address>,
}

/// A Gesellschafter: a natural person or a company (`company`), with the Nennbetrag.
#[derive(Clone, Debug, Default, Deserialize, Serialize, schemars::JsonSchema)]
#[schemars(rename = "FragebogenShareholder")]
#[serde(deny_unknown_fields)]
pub struct Shareholder {
    #[serde(default)]
    pub person: Option<Person>,
    #[serde(default)]
    pub company: Option<String>,
    #[serde(default)]
    pub company_address: Option<Address>,
    pub nominal: Betrag,
}

/// Everything the data set is written from. Built by `formation.fragebogen_file` from the master
/// data and the person's answers, and by the case runner from a case.
#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Data {
    pub datenart: Datenart,
    /// The Finanzamt the person chose (Bundesfinanzamtsnummer, four digits).
    pub finanzamt: Option<String>,
    /// The 13-digit Steuernummer (EUn: the person's Einkommensteuernummer); None: Neuaufnahme.
    pub steuernummer: Option<String>,
    /// The person confirmed there is no Steuernummer yet (Neuaufnahme, ERiC Entwicklerhandbuch 7.2).
    pub no_steuernummer_confirmed: bool,
    /// KapG: the Firma. EUn: a business name besides the owner's name, if any.
    pub name: String,
    /// KapG: the address of the company. EUn: the owner's home address.
    pub address: Option<Address>,
    pub taetigkeit: String,
    /// Beginn der Tätigkeit.
    pub start: Option<NaiveDate>,
    pub rechtsform: Option<Rechtsform>,
    pub gesellschaftsvertrag: Option<NaiveDate>,
    pub stammkapital: Option<Betrag>,
    pub eingezahlt: Option<Betrag>,
    pub shareholders: Vec<Shareholder>,
    pub treuhand: Option<bool>,
    pub einlage: Option<Einlage>,
    /// Sachgründung: what is contributed.
    pub sacheinlage: Option<String>,
    /// KapG: the Geschäftsführer (gesetzliche Vertreter).
    pub geschaeftsfuehrer: Vec<Person>,
    /// EUn: the owner, with the Religionsschlüssel of the official list.
    pub owner: Option<Person>,
    pub religion: Option<String>,
    pub activity: Option<Activity>,
    pub gewinnermittlung: Option<Gewinnermittlung>,
    /// KapG: Gewinn; EUn: Einkünfte of the activity (Gewerbebetrieb or selbständige Arbeit).
    pub profit_start_year: Option<Betrag>,
    pub profit_next_year: Option<Betrag>,
    pub turnover_start_year: Option<Betrag>,
    pub turnover_next_year: Option<Betrag>,
    pub kleinunternehmer: Option<Kleinunternehmer>,
    pub besteuerung: Option<Besteuerung>,
    /// Expected Zahllast; negative: Überschuss.
    pub zahllast: Option<Betrag>,
    pub ust_idnr_request: Option<bool>,
    pub employees: Option<u32>,
    pub payroll_start: Option<NaiveDate>,
    pub lohnsteuer: Option<Betrag>,
}

/// An answer the data set still needs, named by the field of [`Data`] (or of the payload).
#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
#[schemars(rename = "FragebogenQuestion")]
pub struct Question {
    pub field: String,
    pub question: String,
}

/// The planning limits of § 141 Abs. 1 AO (rule data `grenze buchfuehrungspflicht`): the proposal of
/// the Gewinnermittlungsart follows them; the person decides.
#[derive(Clone, Copy)]
pub struct Limits {
    pub gesamtumsatz: Betrag,
    pub gewinn: Betrag,
}

/// What is missing before the data set can be written; empty when it can.
/// How the Fragebogen is handed in without a transmission of its own (kb
/// verwaltung/fragebogen-datensatz-elsterfse.md, "Abgabe"; vw-gruend-018): Mein ELSTER takes no
/// data set file, so the person types the values into the form there and sends it.
pub fn abgabe(sp: Sprache) -> &'static str {
    sp.pick(
        "Enter these values in the Fragebogen zur steuerlichen Erfassung in Mein ELSTER and send it there. Decuma does not transmit the Fragebogen.",
        "Trage diese Angaben im Fragebogen zur steuerlichen Erfassung in Mein ELSTER ein und sende ihn dort ab. Decuma übermittelt den Fragebogen nicht.",
    )
}

pub fn questions(d: &Data, limits: Limits, sp: Sprache) -> Vec<Question> {
    let mut q = Vec::new();
    let mut ask = |field: &str, en: &str, de: &str| {
        q.push(Question {
            field: field.into(),
            question: sp.pick(en, de).into(),
        })
    };
    let kapg = d.datenart == Datenart::KapG;
    if !d
        .finanzamt
        .as_deref()
        .is_some_and(|f| f.len() == 4 && f.bytes().all(|b| b.is_ascii_digit()))
    {
        ask(
            "finanzamt",
            "Which Finanzamt is responsible (the four-digit number of the Finanzamt at the place of the management)?",
            "Welches Finanzamt ist zuständig (die vierstellige Nummer des Finanzamts am Ort der Geschäftsleitung)?",
        );
    }
    match &d.steuernummer {
        Some(s) if !(s.len() == 13 && s.bytes().all(|b| b.is_ascii_digit())) => ask(
            "steuernummer",
            "Give the Steuernummer in its 13-digit ELSTER form, or the Land of the Finanzamt, in the master data.",
            "Gib in den Stammdaten die Steuernummer in der 13-stelligen ELSTER-Form an oder das Bundesland des Finanzamts.",
        ),
        None if !d.no_steuernummer_confirmed => ask(
            "no_steuernummer_confirmed",
            "Confirm that there is no Steuernummer yet: the Fragebogen then asks for a new one.",
            "Bestätige, dass es noch keine Steuernummer gibt: der Fragebogen beantragt dann eine neue.",
        ),
        _ => {}
    }
    if d.taetigkeit.trim().is_empty() {
        ask(
            "taetigkeit",
            "What is the activity, in a few words?",
            "Was ist die Tätigkeit, in wenigen Worten?",
        );
    }
    if d.start.is_none() {
        ask(
            "start",
            "When did the activity begin, preparations included?",
            "Wann hat die Tätigkeit begonnen, Vorbereitungen eingeschlossen?",
        );
    }
    if !d.address.as_ref().is_some_and(adresse_vollstaendig) {
        ask(
            "address",
            if kapg {
                "What is the address of the company (master data)?"
            } else {
                "What is your home address?"
            },
            if kapg {
                "Wie lautet die Anschrift der Gesellschaft (Stammdaten)?"
            } else {
                "Wie lautet deine Wohnanschrift?"
            },
        );
    }
    if kapg {
        if d.name.trim().is_empty() {
            ask(
                "name",
                "What is the Firma of the company?",
                "Wie lautet die Firma der Gesellschaft?",
            );
        }
        if d.rechtsform.is_none() {
            ask(
                "rechtsform",
                "GmbH or UG (haftungsbeschränkt)?",
                "GmbH oder UG (haftungsbeschränkt)?",
            );
        }
        if d.gesellschaftsvertrag.is_none() {
            ask(
                "gesellschaftsvertrag",
                "On which day was the Gesellschaftsvertrag concluded?",
                "An welchem Tag wurde der Gesellschaftsvertrag geschlossen?",
            );
        }
        if d.stammkapital.is_none() {
            ask(
                "stammkapital",
                "What is the Stammkapital?",
                "Wie hoch ist das Stammkapital?",
            );
        }
        if d.shareholders.is_empty() {
            ask(
                "shareholders",
                "Record the Gesellschafter with their Nennbeträge.",
                "Erfasse die Gesellschafter mit ihren Nennbeträgen.",
            );
        }
        for (i, s) in d.shareholders.iter().enumerate() {
            let ok = match (&s.person, &s.company) {
                (Some(p), None) => {
                    !p.last_name.trim().is_empty() && !p.first_name.trim().is_empty() && p.date_of_birth.is_some()
                }
                (None, Some(c)) => !c.trim().is_empty() && s.company_address.as_ref().is_some_and(adresse_vollstaendig),
                _ => false,
            };
            if !ok {
                ask(
                    &format!("shareholders[{i}]"),
                    "Give the Gesellschafter's last name, first name and date of birth (a company: its name and address).",
                    "Gib Nachname, Vorname und Geburtsdatum des Gesellschafters an (bei einer Gesellschaft Name und Anschrift).",
                );
            }
        }
        if d.treuhand.is_none() {
            ask(
                "treuhand",
                "Does a Gesellschafter hold the share in trust for someone else (Treuhand)?",
                "Hält ein Gesellschafter seinen Anteil treuhänderisch für jemand anderen?",
            );
        }
        match d.einlage {
            None => ask(
                "einlage",
                "Bargründung or Sachgründung?",
                "Bargründung oder Sachgründung?",
            ),
            Some(Einlage::Sach) if d.rechtsform == Some(Rechtsform::Ug) => ask(
                "einlage",
                "A UG cannot be founded with Sacheinlagen (§ 5a Abs. 2 Satz 2 GmbHG): check the kind of contribution; a Sachgründung is possible only for a GmbH with the minimum Stammkapital.",
                "Bei einer Unternehmergesellschaft sind Sacheinlagen ausgeschlossen (§ 5a Abs. 2 Satz 2 GmbHG). Bitte die Art der Einlage prüfen; eine Sachgründung ist nur bei der GmbH mit Mindeststammkapital möglich.",
            ),
            Some(Einlage::Sach) if d.sacheinlage.as_deref().is_none_or(|s| s.trim().is_empty()) => ask(
                "sacheinlage",
                "Sachgründung: which assets are contributed?",
                "Sachgründung: welche Wirtschaftsgüter werden eingebracht?",
            ),
            _ => {}
        }
        if d.geschaeftsfuehrer.is_empty() || !d.geschaeftsfuehrer.iter().all(person_vollstaendig) {
            ask(
                "geschaeftsfuehrer",
                "Give each Geschäftsführer with last name, first name, date of birth and address: they are the legal representatives in the Fragebogen.",
                "Gib jede Geschäftsführerin und jeden Geschäftsführer mit Nachname, Vorname, Geburtsdatum und Anschrift an: sie sind die gesetzlichen Vertreter im Fragebogen.",
            );
        }
        if d.profit_start_year.is_none() {
            ask(
                "profit_start_year",
                "What profit do you expect in the year of the start (an estimate)?",
                "Welchen Gewinn erwartest du im Gründungsjahr (eine Schätzung)?",
            );
        }
    } else {
        if !d.owner.as_ref().is_some_and(|p| {
            person_vollstaendig(&Person {
                address: d.address.clone(),
                ..p.clone()
            })
        }) {
            ask(
                "owner",
                "Give your last name, first name and date of birth.",
                "Gib deinen Nachnamen, Vornamen und dein Geburtsdatum an.",
            );
        }
        if d.religion.as_deref().is_none_or(str::is_empty) {
            ask(
                "religion",
                "Your religion for the Kirchensteuer (key of the official list; 11: not kirchensteuerpflichtig).",
                "Deine Religion für die Kirchensteuer (Schlüssel der amtlichen Liste; 11: nicht kirchensteuerpflichtig).",
            );
        }
        if d.activity.is_none() {
            ask(
                "activity",
                "Is the activity a Gewerbe or a freier Beruf? You decide; the product does not classify it.",
                "Ist die Tätigkeit ein Gewerbe oder ein freier Beruf? Das entscheidest du.",
            );
        }
        if d.gewinnermittlung.is_none() {
            let euer = d.turnover_start_year.is_none_or(|u| u < limits.gesamtumsatz)
                && d.profit_start_year.is_none_or(|g| g < limits.gewinn);
            let vorschlag = if euer {
                "Einnahmenüberschussrechnung"
            } else {
                "Betriebsvermögensvergleich"
            };
            let (u, g) = (Sprache::De.eur(limits.gesamtumsatz), Sprache::De.eur(limits.gewinn));
            ask(
                "gewinnermittlung",
                &format!(
                    "Gewinnermittlungsart: Einnahmenüberschussrechnung or Betriebsvermögensvergleich; by the planning figures the proposal is {vorschlag} (limits {u} Umsatz and {g} Gewinn); you confirm."
                ),
                &format!(
                    "Gewinnermittlungsart: Einnahmenüberschussrechnung oder Betriebsvermögensvergleich; Vorschlag nach den Planzahlen {vorschlag} (Grenzen {u} Umsatz und {g} Gewinn), Bestätigung durch dich."
                ),
            );
        }
        if d.profit_start_year.is_none() || d.profit_next_year.is_none() {
            ask(
                "profit_start_year",
                "What income from the activity do you expect in the year of the start and the year after (estimates)?",
                "Welche Einkünfte aus der Tätigkeit erwartest du im Gründungsjahr und im Folgejahr (Schätzungen)?",
            );
        }
        if d.turnover_start_year.is_none() || d.turnover_next_year.is_none() {
            ask(
                "turnover_start_year",
                "What Gesamtumsatz do you expect in the year of the start and the year after?",
                "Welchen Gesamtumsatz erwartest du im Gründungsjahr und im Folgejahr?",
            );
        }
        if d.besteuerung == Some(Besteuerung::IstFreierBeruf) && d.activity != Some(Activity::FreierBeruf) {
            ask(
                "besteuerung",
                "Istversteuerung for a freier Beruf needs the activity freier Beruf.",
                "Istversteuerung als freier Beruf setzt die Tätigkeit freier Beruf voraus.",
            );
        }
    }
    // KapG: both years are mandatory (Regeln 180000213, 180000214); EUn asks them above.
    if kapg && (d.turnover_start_year.is_none() || d.turnover_next_year.is_none()) {
        ask(
            "turnover_start_year",
            "What Gesamtumsatz do you expect in the year of the start and the year after?",
            "Welchen Gesamtumsatz erwartest du im Gründungsjahr und im Folgejahr?",
        );
    }
    // § 19 Abs. 1 UStG decides by the amount not rounded (vw-gruend-016): above 25,000 Euro but
    // written as 25,000 in full Euro, the amount is asked in full Euro instead of rounded.
    if d.turnover_start_year
        .is_some_and(|u| u > Betrag::from(25000) && euro(u) == "25000")
    {
        ask(
            "turnover_start_year",
            "Your expected turnover in the year of the start is above 25,000 Euro, but in full Euro it would read 25,000 Euro, and the amount decides the Kleinunternehmerregelung. Give the expected turnover in full Euro.",
            "Dein geplanter Umsatz im Gründungsjahr liegt über 25.000 Euro, in vollen Euro stünde dort aber 25.000 Euro, und der Betrag entscheidet über die Kleinunternehmerregelung. Gib den geplanten Umsatz in vollen Euro an.",
        );
    }
    if d.turnover_start_year.is_some() && d.kleinunternehmer.is_none() {
        ask(
            "kleinunternehmer",
            "Do you apply the Kleinunternehmerregelung (§ 19 UStG) or waive it? Waiving binds you for at least five calendar years.",
            "Wendest du die Kleinunternehmerregelung an (§ 19 UStG) oder verzichtest du darauf? Der Verzicht bindet dich mindestens fünf Kalenderjahre.",
        );
    }
    // Regeln 180000522 and 180000523 of the Jahresdokumentation (their own limit of 25,000 Euro in the
    // year of the start): with Verzicht or above it, Soll or Ist and the Zahllast go together.
    if d.kleinunternehmer == Some(Kleinunternehmer::Waived)
        || d.turnover_start_year.is_some_and(|u| u > Betrag::from(25000)) && d.kleinunternehmer.is_some()
    {
        if d.besteuerung.is_none() {
            ask(
                "besteuerung",
                "Soll- or Istversteuerung (Ist with its reason)?",
                "Soll- oder Istversteuerung (Ist mit Grund)?",
            );
        }
        if d.zahllast.is_none() {
            ask(
                "zahllast",
                "What Zahllast (or Überschuss) of Umsatzsteuer do you expect in the year of the start?",
                "Welche Zahllast (oder welchen Überschuss) an Umsatzsteuer erwartest du im Gründungsjahr?",
            );
        }
    }
    if d.employees.is_some_and(|n| n > 0) && (d.payroll_start.is_none() || d.lohnsteuer.is_none()) {
        ask(
            "payroll_start",
            "Employees: from which day is wage paid, and what Lohnsteuer do you expect in the year?",
            "Arbeitnehmer: ab welchem Tag wird Lohn gezahlt, und welche Lohnsteuer erwartest du im Jahr?",
        );
    }
    q
}

fn adresse_vollstaendig(a: &Address) -> bool {
    !a.street.trim().is_empty() && !a.postcode.trim().is_empty() && !a.city.trim().is_empty()
}

fn person_vollstaendig(p: &Person) -> bool {
    !p.last_name.trim().is_empty()
        && !p.first_name.trim().is_empty()
        && p.date_of_birth.is_some()
        && p.address.as_ref().is_some_and(adresse_vollstaendig)
}

/// The Eröffnungsbilanz is due only with Betriebsvermögensvergleich (kb verwaltung/gruendung-
/// einzelunternehmen.md, "Gewinnermittlung und Eröffnungsbilanz"); a KapG always draws one up.
pub fn eroeffnungsbilanz(d: &Data) -> bool {
    d.datenart == Datenart::KapG || d.gewinnermittlung == Some(Gewinnermittlung::Betriebsvermoegensvergleich)
}

/// The installation's part of the envelope: the Hersteller-ID and, for a test case, the Testmerker.
pub struct Envelope<'a> {
    pub hersteller_id: &'a str,
    pub testmerker: Option<&'a str>,
}

fn esc(s: &str) -> String {
    s.trim()
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn datum(d: NaiveDate) -> String {
    d.format("%d.%m.%Y").to_string()
}

// ponytail: whole Euro rounded half away from zero; the Planzahlen are estimates, the difference is
// below one Euro.
fn euro(b: Betrag) -> String {
    let r = b
        .round_dp_with_strategy(0, RoundingStrategy::MidpointAwayFromZero)
        .normalize();
    // Never a minus before zero (format GeldBetragOhneCent, vw-gruend-015).
    if r.is_zero() { "0".into() } else { r.to_string() }
}

fn dezimal(b: Betrag) -> String {
    let mut v = b.round_dp_with_strategy(2, RoundingStrategy::MidpointAwayFromZero);
    v.rescale(2);
    v.to_string()
}

/// Lines with indentation; a section is opened only when it gets content.
struct W(String, usize);

impl W {
    fn open(&mut self, t: &str) {
        let _ = writeln!(self.0, "{:1$}<{t}>", "", self.1 * 2);
        self.1 += 1;
    }
    fn close(&mut self, t: &str) {
        self.1 -= 1;
        let _ = writeln!(self.0, "{:1$}</{t}>", "", self.1 * 2);
    }
    fn leaf(&mut self, t: &str, v: impl AsRef<str>) {
        let _ = writeln!(self.0, "{:1$}<{t}>{2}</{t}>", "", self.1 * 2, esc(v.as_ref()));
    }
    fn opt(&mut self, t: &str, v: Option<impl AsRef<str>>) {
        if let Some(v) = v {
            self.leaf(t, v);
        }
    }
}

/// Splits "Musterweg 5a" into street, house number and suffix; a line without a trailing number
/// stays the street.
fn strasse(s: &str) -> (String, Option<String>, Option<String>) {
    let s = s.trim();
    if let Some((str_, nr)) = s.rsplit_once(' ') {
        let ziffern: String = nr.chars().take_while(char::is_ascii_digit).collect();
        if !ziffern.is_empty() {
            let zu = nr[ziffern.len()..].trim_start_matches(['-', ' ']);
            return (str_.trim().into(), Some(ziffern), (!zu.is_empty()).then(|| zu.into()));
        }
    }
    (s.into(), None, None)
}

fn adrkette(w: &mut W, a: &Address) {
    let (s, nr, zu) = strasse(&a.street);
    w.open("Adrkette");
    w.open("StrAdr");
    w.leaf("Str", s);
    w.opt("HausNr", nr);
    w.opt("HausNrZu", zu);
    w.leaf("Plz", &a.postcode);
    w.leaf("Ort", &a.city);
    w.close("StrAdr");
    w.close("Adrkette");
}

fn umsatzsteuer(w: &mut W, d: &Data) {
    let kapg = d.datenart == Datenart::KapG;
    if d.turnover_start_year.is_none()
        && d.kleinunternehmer.is_none()
        && d.besteuerung.is_none()
        && d.ust_idnr_request != Some(true)
    {
        return;
    }
    w.open("Umsatzsteuer");
    if d.turnover_start_year.is_some() || d.turnover_next_year.is_some() {
        w.open("GesUmsatz");
        w.opt("GruendJahr", d.turnover_start_year.map(euro));
        w.opt("FolgeJahr", d.turnover_next_year.map(euro));
        w.close("GesUmsatz");
    }
    if let Some(k) = d.kleinunternehmer {
        w.open("KleinunternehmerRegelung");
        match k {
            Kleinunternehmer::Applies => w.leaf("KleinUnternUSt", "true"),
            Kleinunternehmer::Waived => w.leaf("KleinUnternUStVerzicht", "true"),
        }
        w.close("KleinunternehmerRegelung");
    }
    // Kleinunternehmer: "0 € oder die geschätzte Zahllast für die in § 18 Abs. 4a UStG genannten
    // Umsätze" (Regel 180000544); without an estimate 0.
    let zahllast = match (d.kleinunternehmer, d.zahllast) {
        (Some(Kleinunternehmer::Applies), z) => Some(z.unwrap_or_default().max(Betrag::ZERO)),
        (_, z) => z,
    };
    if let Some(z) = zahllast {
        w.open("ZahllastUeberschuss");
        w.leaf("Auswahl", if z < Betrag::ZERO { "2" } else { "1" });
        w.leaf("Betrag", euro(z.abs()));
        w.close("ZahllastUeberschuss");
    }
    if let Some(b) = d.besteuerung {
        w.open("SollIstVersteuerung");
        w.leaf("AuswahlSollIstVerst", if b == Besteuerung::Soll { "1" } else { "2" });
        match b {
            Besteuerung::Soll => {}
            Besteuerung::IstUmsatz => w.leaf("IstVerstUStGrundUmsatz", "true"),
            Besteuerung::IstBefreiung => w.leaf("IstVerstUStGrundAO", "true"),
            Besteuerung::IstFreierBeruf => w.leaf("IstVerstUStGrundFreierBeruf", "true"),
        }
        w.close("SollIstVersteuerung");
    }
    if d.ust_idnr_request == Some(true) {
        w.open("UStIdNr");
        if kapg {
            w.leaf("MerkerAntragUStId", "true");
        } else {
            w.open("UStIdAntrag");
            w.leaf("MerkerAntragUStId", "true");
            w.close("UStIdAntrag");
        }
        w.close("UStIdNr");
    }
    w.close("Umsatzsteuer");
}

fn lohn(w: &mut W, d: &Data, abschnitt: &str) {
    let Some(n) = d.employees else { return };
    w.open(abschnitt);
    w.leaf("AnzahlBeschaeftigteArbeitnehmer", n.to_string());
    if n > 0 {
        w.opt("BeginnLohnzahlungen", d.payroll_start.map(datum));
        w.opt("VoraussichtlicheLohnsteuer", d.lohnsteuer.map(euro));
    }
    w.close(abschnitt);
}

fn kapg(w: &mut W, d: &Data) {
    w.open("KapG");
    w.leaf("FragebogenTyp", "GRNDKPG");
    w.open("Ordnungskriterium");
    w.opt("StNr", d.steuernummer.as_deref());
    w.leaf("OrdNrArt", if d.steuernummer.is_some() { "S" } else { "O" });
    w.close("Ordnungskriterium");
    w.open("AllgAngaben");
    w.leaf("Firmenname", &d.name);
    if let Some(a) = &d.address {
        adrkette(w, a);
    }
    w.open("ArtTaet");
    w.leaf("GewerbeArt", &d.taetigkeit);
    w.close("ArtTaet");
    for p in &d.geschaeftsfuehrer {
        w.open("Vertreter");
        w.leaf("Vorname", &p.first_name);
        w.leaf("Name", &p.last_name);
        w.opt("GebDat", p.date_of_birth.map(datum));
        if let Some(a) = &p.address {
            adrkette(w, a);
        }
        w.close("Vertreter");
    }
    if let Some(v) = d.gesellschaftsvertrag {
        w.open("NotarVertrag");
        w.leaf("DatumGVertrag", datum(v));
        w.close("NotarVertrag");
    }
    if let Some(r) = d.rechtsform {
        w.open("Rechtsform");
        w.leaf("RechtsformId", if r == Rechtsform::Gmbh { "350" } else { "370" });
        w.close("Rechtsform");
    }
    if let Some(s) = d.start {
        w.open("BeginnTaetigkeit");
        w.leaf("Betriebsbeginn", datum(s));
        w.close("BeginnTaetigkeit");
    }
    if let Some(k) = d.stammkapital {
        w.open("HoeheGrundStammkapital");
        w.leaf("Grundstammkapital", euro(k));
        w.opt("Eingezahlteskapital", d.eingezahlt.map(euro));
        w.close("HoeheGrundStammkapital");
    }
    w.close("AllgAngaben");
    w.open("Gesellschafter");
    let stamm = d.stammkapital.unwrap_or_default();
    for s in &d.shareholders {
        w.open("Anteilseigner");
        if let Some(p) = &s.person {
            w.open("NatPers");
            w.leaf("Vorname", &p.first_name);
            w.leaf("Name", &p.last_name);
            w.opt("GebDat", p.date_of_birth.map(datum));
            if let Some(a) = &p.address {
                adrkette(w, a);
            }
            w.close("NatPers");
        } else if let Some(c) = &s.company {
            w.open("NNatPers");
            w.leaf("Firmenname", c);
            if let Some(a) = &s.company_address {
                adrkette(w, a);
            }
            w.close("NNatPers");
        }
        w.open("Beteiligung");
        w.leaf("Nominal", dezimal(s.nominal));
        if !stamm.is_zero() {
            w.leaf("ProzentAnteil", dezimal(s.nominal * Betrag::from(100) / stamm));
        }
        w.close("Beteiligung");
        w.close("Anteilseigner");
    }
    if let Some(t) = d.treuhand {
        w.open("Treuhandverhaeltnisse");
        w.leaf("Treuhand", t.to_string());
        w.close("Treuhandverhaeltnisse");
    }
    w.close("Gesellschafter");
    if let Some(e) = d.einlage {
        w.open("Gruendung");
        w.leaf("AuswahlBarSach", if e == Einlage::Bar { "1" } else { "2" });
        if e == Einlage::Sach {
            w.open("SachGruendung");
            w.open("Wirtschaftsgueter");
            w.opt("WirtschaftsgueterBezeichnung", d.sacheinlage.as_deref());
            w.close("Wirtschaftsgueter");
            w.close("SachGruendung");
        }
        w.close("Gruendung");
    }
    if d.profit_start_year.is_some() || d.profit_next_year.is_some() {
        w.open("FestsetzungsAngaben");
        w.open("Gewinn");
        w.opt("GruendJahr", d.profit_start_year.map(euro));
        w.opt("FolgeJahr", d.profit_next_year.map(euro));
        w.close("Gewinn");
        w.close("FestsetzungsAngaben");
    }
    lohn(w, d, "LohnberechnungsStelle");
    umsatzsteuer(w, d);
    w.close("KapG");
}

fn eun(w: &mut W, d: &Data) {
    w.open("EUn");
    w.leaf("FragebogenTyp", "AUFNTAET");
    w.open("Ordnungskriterium");
    w.leaf("OrdNrArt", if d.steuernummer.is_some() { "S" } else { "O" });
    w.close("Ordnungskriterium");
    w.open("AllgAngaben");
    if let Some(p) = &d.owner {
        w.open("Inhaber");
        w.open("NatPers");
        w.leaf("Vorname", &p.first_name);
        w.leaf("Name", &p.last_name);
        w.opt("GebDat", p.date_of_birth.map(datum));
        w.opt("StNr", d.steuernummer.as_deref());
        w.opt("Religion", d.religion.as_deref());
        if let Some(a) = &d.address {
            adrkette(w, a);
        }
        w.close("NatPers");
        w.close("Inhaber");
    }
    w.open("ArtTaet");
    w.leaf("GewerbeArt", &d.taetigkeit);
    w.close("ArtTaet");
    w.close("AllgAngaben");
    w.open("Betrieb");
    if !d.name.trim().is_empty() || d.address.is_some() {
        w.open("Unternehmen");
        if !d.name.trim().is_empty() {
            w.leaf("AbwFirmenname", &d.name);
        }
        w.leaf("EntsprichtWohnanschrift", "true");
        w.close("Unternehmen");
    }
    if let Some(s) = d.start {
        w.open("BetrBeginn");
        w.leaf("Betriebsbeginn", datum(s));
        w.close("BetrBeginn");
        // A new business: Neugründung (GruendungsArt 1) on the day of the start.
        w.open("Gruendungsangaben");
        w.open("GruendungsForm");
        w.leaf("GruendungsArt", "1");
        w.leaf("UebertrStichtag", datum(s));
        w.close("GruendungsForm");
        w.close("Gruendungsangaben");
    }
    w.close("Betrieb");
    if d.profit_start_year.is_some() || d.profit_next_year.is_some() {
        let art = if d.activity == Some(Activity::FreierBeruf) {
            "EinkSelbst"
        } else {
            "EinkGewBetr"
        };
        w.open("FestsetzungsAngaben");
        w.open("VoraussichtlicheEinkuenfte");
        w.open(art);
        w.opt("GruendJahrA", d.profit_start_year.map(euro));
        w.opt("FolgeJahrA", d.profit_next_year.map(euro));
        w.close(art);
        w.close("VoraussichtlicheEinkuenfte");
        w.close("FestsetzungsAngaben");
    }
    if let Some(g) = d.gewinnermittlung {
        w.open("GewinnErmittlgsAngaben");
        w.leaf(
            "GewinnErmittlung",
            if g == Gewinnermittlung::Einnahmenueberschussrechnung {
                "01"
            } else {
                "02"
            },
        );
        w.close("GewinnErmittlgsAngaben");
    }
    lohn(w, d, "AngabenLohnsteuer");
    umsatzsteuer(w, d);
    w.close("EUn");
}

/// The data set: ELSTER envelope (Verfahren ElsterFSE, Vorgang send-Auth) with the Nutzdaten of the
/// Datenart in version 202401. Call only when [`questions`] is empty.
pub fn xml(d: &Data, e: &Envelope) -> String {
    let (art, ns) = match d.datenart {
        Datenart::KapG => ("KapG", "kapg"),
        Datenart::EUn => ("EUn", "eun"),
    };
    let mut w = W(String::new(), 0);
    let _ = writeln!(w.0, r#"<?xml version="1.0" encoding="UTF-8"?>"#);
    let _ = writeln!(w.0, r#"<Elster xmlns="http://www.elster.de/elsterxml/schema/v11">"#);
    w.1 = 1;
    let _ = writeln!(w.0, r#"  <TransferHeader version="11">"#);
    w.1 = 2;
    w.leaf("Verfahren", "ElsterFSE");
    w.leaf("DatenArt", art);
    w.leaf("Vorgang", "send-Auth");
    w.opt("Testmerker", e.testmerker);
    w.leaf("HerstellerID", e.hersteller_id);
    let lieferant = match (&d.owner, d.datenart) {
        (Some(p), Datenart::EUn) => format!("{} {}", p.first_name.trim(), p.last_name.trim()),
        _ => d.name.clone(),
    };
    w.leaf("DatenLieferant", lieferant);
    w.open("Datei");
    w.leaf("Verschluesselung", "CMSEncryptedData");
    w.leaf("Kompression", "GZIP");
    let _ = writeln!(w.0, "{:1$}<TransportSchluessel/>", "", w.1 * 2);
    let _ = writeln!(w.0, "{:1$}<Erstellung/>", "", w.1 * 2);
    w.close("Datei");
    w.leaf("VersionClient", "Decuma");
    w.close("TransferHeader");
    w.open("DatenTeil");
    w.open("Nutzdatenblock");
    let _ = writeln!(w.0, r#"{:1$}<NutzdatenHeader version="11">"#, "", w.1 * 2);
    w.1 += 1;
    w.leaf("NutzdatenTicket", "1");
    let _ = writeln!(
        w.0,
        r#"{:1$}<Empfaenger id="F">{2}</Empfaenger>"#,
        "",
        w.1 * 2,
        esc(d.finanzamt.as_deref().unwrap_or_default())
    );
    w.close("NutzdatenHeader");
    w.open("Nutzdaten");
    let _ = writeln!(
        w.0,
        r#"{:1$}<FsE_{art} xmlns="http://finkonsens.de/elster/elsterfse/{ns}/v{VERSION}" version="{VERSION}">"#,
        "",
        w.1 * 2
    );
    w.1 += 1;
    match d.datenart {
        Datenart::KapG => kapg(&mut w, d),
        Datenart::EUn => eun(&mut w, d),
    }
    w.close(&format!("FsE_{art}"));
    w.close("Nutzdaten");
    w.close("Nutzdatenblock");
    w.close("DatenTeil");
    w.1 = 0;
    let _ = writeln!(w.0, "</Elster>");
    w.0
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Red case of #198: a GmbH with Sachgründung but no contribution in kind recorded is asked for
    /// it, so no data set is written.
    #[test]
    fn sachgruendung_ohne_sacheinlage_fragt() {
        let d = Data {
            datenart: Datenart::KapG,
            finanzamt: Some("9198".into()),
            steuernummer: None,
            no_steuernummer_confirmed: true,
            name: "Neu Muster GmbH".into(),
            address: None,
            taetigkeit: "Beratung".into(),
            start: None,
            rechtsform: Some(Rechtsform::Gmbh),
            gesellschaftsvertrag: None,
            stammkapital: None,
            eingezahlt: None,
            shareholders: vec![],
            treuhand: None,
            einlage: Some(Einlage::Sach),
            sacheinlage: None,
            geschaeftsfuehrer: vec![],
            owner: None,
            religion: None,
            activity: None,
            gewinnermittlung: None,
            profit_start_year: None,
            profit_next_year: None,
            turnover_start_year: None,
            turnover_next_year: None,
            kleinunternehmer: None,
            besteuerung: None,
            zahllast: None,
            ust_idnr_request: None,
            employees: None,
            payroll_start: None,
            lohnsteuer: None,
        };
        let limits = Limits {
            gesamtumsatz: Betrag::from(800000),
            gewinn: Betrag::from(80000),
        };
        assert!(
            questions(&d, limits, Sprache::De)
                .iter()
                .any(|q| q.field == "sacheinlage")
        );
    }
}
