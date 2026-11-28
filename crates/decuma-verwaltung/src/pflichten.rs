//! Further duties as calendar entries and the founding checklist, pure, over `verwaltung pflichten`
//! (kb verwaltung/weitere-pflichten-kalender.md, kb verwaltung/gruendung-steuerliche-erfassung.md).
//! A derived trigger says what was found; whether a service is artistic or the OSS applies is the
//! person's matter.

use chrono::{Datelike, Days, Months, NaiveDate};
use decuma_commands::{Code, Error, Sprache};
use decuma_core::Betrag;
use serde::{Deserialize, Serialize};

use crate::zahlung::Werte;

fn tag(jahr: i32, mmdd: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(&format!("{jahr}-{mmdd}"), "%Y-%m-%d").ok()
}

/// One trigger from the books and the answers (kb verwaltung/weitere-pflichten-kalender.md, "Regel
/// jedes Auslösers aus den Büchern"): the year before, the running year by month (1 to 12), and the
/// person's answer for each of the two years.
#[derive(Clone, Debug, Default)]
pub struct Verlauf {
    pub vorjahr: Betrag,
    pub monate: Vec<(u32, Betrag)>,
    pub antwort_vorjahr: Option<Betrag>,
    pub antwort: Option<Betrag>,
}

impl Verlauf {
    pub fn laufend(&self) -> Betrag {
        self.monate.iter().map(|x| x.1).sum()
    }
    /// Books and answer together, the larger counting per year (Intrastat: the books miss movements
    /// without a sale).
    pub fn massgeblich(&self) -> Betrag {
        self.vorjahr
            .max(self.antwort_vorjahr.unwrap_or_default())
            .max(self.laufend())
            .max(self.antwort.unwrap_or_default())
    }
    /// OSS: the answer (the qualifying revenues) replaces the books of its year; the books, which
    /// hold every revenue to consumers abroad, only raise the question. (year before, running year)
    pub fn oss_jahre(&self) -> (Betrag, Betrag) {
        (
            self.antwort_vorjahr.unwrap_or(self.vorjahr),
            self.antwort.unwrap_or(self.laufend()),
        )
    }
}

/// Which rule of § 24 KSVG makes a business liable: Abs. 1 (publishers, agencies, advertising for
/// others) without a limit, Abs. 2 (own advertising, use for the own business) only above the limit
/// of Satz 2.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum KsaGrundlage {
    Abs1,
    Abs2,
}

/// The legal form of a partner marked as Künstler or Publizist: payments to a juristische Person,
/// an OHG, a KG or a Verwertungsgesellschaft do not count (§ 25 Abs. 2 Satz 2 KSVG; Künstlersozialkasse,
/// Bemessungsgrundlage); to a natural person or a GbR they do.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum KuenstlerArt {
    NatuerlichePerson,
    Gbr,
    JuristischePerson,
    Ohg,
    Kg,
    Verwertungsgesellschaft,
}

impl KuenstlerArt {
    pub fn zaehlt(self) -> bool {
        matches!(self, KuenstlerArt::NatuerlichePerson | KuenstlerArt::Gbr)
    }
}

/// A payment to a marked partner: its net amount (the invoice without the Umsatzsteuer shown, with the
/// costs it charges) and the day paid.
pub struct KsaZahlung {
    pub art: KuenstlerArt,
    pub netto: Betrag,
    pub gezahlt_am: NaiveDate,
}

/// The Entgelte of `jahr` (§ 25 Abs. 1 KSVG): by the day of payment, only to recipients that count.
pub fn ksa_entgelte(z: &[KsaZahlung], jahr: i32) -> Betrag {
    z.iter()
        .filter(|x| x.gezahlt_am.year() == jahr && x.art.zaehlt())
        .map(|x| x.netto)
        .sum()
}

/// The facts the calendar of a year asks or reads from the books.
#[derive(Default)]
pub struct Fakten {
    pub versicherte_beschaeftigte_vorjahr: bool,
    pub kuenstler_entgelte_vorjahr: Betrag,
    pub ksa_grundlage: Option<KsaGrundlage>,
    pub oss: Verlauf,
    pub versendung: Verlauf,
    pub eingang: Verlauf,
    pub kapitalgesellschaft: bool,
    pub klein: bool,
    pub betriebsstaette: bool,
    /// The start of the first Geschäftsjahr; None: not recorded.
    pub beginn_erstes_geschaeftsjahr: Option<NaiveDate>,
}

/// Whether the duties of the Geschäftsjahr ending on `stichtag` exist (Aufstellung, Feststellung,
/// Offenlegung, yearly returns; kb fristen/jahreskalender.md, "Ab welchem Jahr die Jahrespflichten
/// gelten"): the first Geschäftsjahr began on or before it. A start not recorded hides nothing: it
/// is asked for.
pub fn jahrespflichten(beginn: Option<NaiveDate>, stichtag: NaiveDate) -> bool {
    beginn.is_none_or(|b| b <= stichtag)
}

/// The start of the first Geschäftsjahr of a Kapitalgesellschaft and whether it is asked (kb
/// fristen/jahreskalender.md, "Ab welchem Jahr die Jahrespflichten gelten"; vw-kal-012): as stated,
/// not asked; else prefilled with the earliest known day of the Gründung (it lists the most
/// duties) and asked; without one none, asked, and nothing hidden.
pub fn beginn_erstes_geschaeftsjahr(
    angegeben: Option<NaiveDate>,
    gruendung: &[Option<NaiveDate>],
) -> (Option<NaiveDate>, bool) {
    match angegeben {
        Some(d) => (Some(d), false),
        None => (gruendung.iter().flatten().min().copied(), true),
    }
}

/// Whether those duties are met outside Decuma: the books in Decuma begin after the Stichtag (a
/// company taken over). They stay listed with their Frist; nothing is computed for them.
pub fn ausserhalb(buecher_ab: Option<NaiveDate>, stichtag: NaiveDate) -> bool {
    buecher_ab.is_some_and(|b| b > stichtag)
}

/// The question each trigger from the books asks: what the books cannot tell.
pub fn frage(sp: Sprache, id: &str) -> Option<&'static str> {
    Some(match id {
        "oss" => sp.pick(
            "Which of the revenues from non-business customers in other member states are distance sales or services under § 3a Abs. 5 Satz 2 UStG (telecommunications, broadcasting, electronically supplied)? Only these count, net.",
            "Welche der Erlöse an Nichtunternehmer in anderen Mitgliedstaaten sind Fernverkäufe oder Leistungen nach § 3a Abs. 5 Satz 2 UStG (Telekommunikation, Rundfunk und Fernsehen, auf elektronischem Weg erbracht)? Nur sie zählen, netto.",
        ),
        "intrastat" => sp.pick(
            "Did goods move to or from other member states without a sale, for example into your own warehouse or for processing? They count with their statistical value; give the value per direction.",
            "Gab es Warenbewegungen in andere Mitgliedstaaten oder aus ihnen ohne Verkauf, etwa in ein eigenes Lager oder zur Bearbeitung? Sie zählen mit ihrem Statistischen Wert; gib dann den Wert je Richtung an.",
        ),
        "kuenstlersozialabgabe" => sp.pick(
            "Do you commission artists or publicists for your own advertising or use in your business (§ 24 Abs. 2 KSVG, limit 1.000 Euro a year) or as a publisher, agency or for advertising for others (§ 24 Abs. 1 KSVG, no limit)? Payments to a GmbH, OHG, KG or a Verwertungsgesellschaft do not count.",
            "Beauftragst du Künstler oder Publizisten für eigene Werbung oder die Nutzung im eigenen Unternehmen (§ 24 Abs. 2 KSVG, Grenze 1.000 Euro im Jahr) oder als Verlag, Agentur oder für Werbung für Dritte (§ 24 Abs. 1 KSVG, ohne Grenze)? Zahlungen an eine GmbH, OHG, KG oder Verwertungsgesellschaft zählen nicht.",
        ),
        _ => return None,
    })
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct Eintrag {
    /// Stable key of the duty (rundfunkbeitrag, lohnnachweis, kuenstlersozialabgabe, oss, intrastat, ihk,
    /// feststellung, offenlegung).
    pub id: String,
    pub pflicht: String,
    pub von: Option<NaiveDate>,
    #[serde(rename = "date")]
    pub datum: Option<NaiveDate>,
    /// "laut Bescheid" and the like where no day can be computed.
    #[serde(rename = "notice")]
    pub hinweis: Option<String>,
    pub eintrag: bool,
    /// What the answers leave open (the calendar shows it as its question).
    #[serde(skip)]
    #[schemars(skip)]
    pub frage: Option<String>,
    /// Why it does not apply, where the answers say more than the fixed reason.
    #[serde(skip)]
    #[schemars(skip)]
    pub grund: Option<String>,
    /// A voluntary application, not a duty: missing its day costs only an effect.
    #[serde(skip)]
    #[schemars(skip)]
    pub freiwillig: bool,
    /// What missing the day costs, shown once it has passed.
    #[serde(skip)]
    #[schemars(skip)]
    pub folge: Option<String>,
}

fn e(id: &str, pflicht: String, von: Option<NaiveDate>, datum: Option<NaiveDate>, eintrag: bool) -> Eintrag {
    Eintrag {
        id: id.into(),
        pflicht,
        von,
        datum,
        hinweis: None,
        eintrag,
        frage: None,
        grund: None,
        freiwillig: false,
        folge: None,
    }
}

/// Which trigger from the books speaks. OSS (§ 3c Abs. 4, § 3a Abs. 5 UStG): above the threshold
/// in the year before or the running year; exactly on it, not.
pub fn oss(w: &Werte, v: &Verlauf) -> bool {
    let (vorjahr, laufend) = v.oss_jahre();
    vorjahr.max(laufend) > w.betrag("oss_schwelle")
}

/// The threshold of § 3c Abs. 4 UStG applies in the running year only when the year before stayed
/// at or below it.
pub fn oss_schwelle_gilt(w: &Werte, vorjahr: Betrag) -> bool {
    vorjahr <= w.betrag("oss_schwelle")
}

/// Künstlersozialabgabe: under § 24 Abs. 2 KSVG only above the limit; under Abs. 1, or while the
/// rule is not answered, any Entgelt.
pub fn kuenstlersozialabgabe(w: &Werte, grundlage: Option<KsaGrundlage>, entgelte: Betrag) -> bool {
    match grundlage {
        Some(KsaGrundlage::Abs2) => entgelte > w.betrag("kuenstlersozialabgabe_grenze"),
        _ => entgelte > Betrag::ZERO,
    }
}

/// Intrastat for one direction (§ 14 Abs. 4 and 5 AHStatG): above the threshold in the year before,
/// from January; else from the month the running sum exceeds it; from the answer alone, with no
/// month. None: no duty (exactly on the threshold none).
pub fn intrastat_ab(schwelle: Betrag, v: &Verlauf) -> Option<Option<u32>> {
    if v.vorjahr.max(v.antwort_vorjahr.unwrap_or_default()) > schwelle {
        return Some(Some(1));
    }
    let mut m = v.monate.clone();
    m.sort_by_key(|x| x.0);
    let mut summe = Betrag::ZERO;
    for (monat, wert) in m {
        summe += wert;
        if summe > schwelle {
            return Some(Some(monat));
        }
    }
    (v.massgeblich() > schwelle).then_some(None)
}

pub fn intrastat_schwellen(w: &Werte) -> (Betrag, Betrag) {
    (w.betrag("intrastat_versendung"), w.betrag("intrastat_eingang"))
}

/// The calendar of `jahr` (duties of the year before fall into it), its texts in `sp`.
pub fn kalender(w: &Werte, jahr: i32, f: &Fakten, sp: Sprache) -> Vec<Eintrag> {
    let vor = jahr - 1;
    let fenster = w.tage("rundfunkbeitrag_meldefenster");
    let mut v = vec![
        e(
            "rundfunkbeitrag",
            sp.pick(
                "Rundfunkbeitrag, check the number of employees",
                "Rundfunkbeitrag, Beschäftigtenzahl prüfen",
            )
            .into(),
            fenster.first().and_then(|t| tag(jahr, t)),
            fenster.get(1).and_then(|t| tag(jahr, t)),
            f.betriebsstaette,
        ),
        e(
            "lohnnachweis",
            format!("Lohnnachweis {vor}"),
            None,
            w.tage("lohnnachweis").first().and_then(|t| tag(jahr, t)),
            f.versicherte_beschaeftigte_vorjahr,
        ),
        e(
            "kuenstlersozialabgabe",
            format!("Künstlersozialabgabe, Meldung {vor}"),
            None,
            w.tage("kuenstlersozialabgabe_meldung")
                .first()
                .and_then(|t| tag(jahr, t)),
            kuenstlersozialabgabe(w, f.ksa_grundlage, f.kuenstler_entgelte_vorjahr),
        ),
        e("oss", "One-Stop-Shop".into(), None, None, oss(w, &f.oss)),
        {
            let (sv, se) = intrastat_schwellen(w);
            let ab = [intrastat_ab(sv, &f.versendung), intrastat_ab(se, &f.eingang)];
            // From the first day of the earliest month a direction is due, where the books tell it.
            let von = ab
                .iter()
                .flatten()
                .flatten()
                .min()
                .and_then(|m| NaiveDate::from_ymd_opt(jahr, *m, 1));
            e(
                "intrastat",
                "Intrastat".into(),
                von,
                None,
                ab.iter().any(Option::is_some),
            )
        },
        Eintrag {
            hinweis: Some(
                sp.pick("as the Bescheid says, when it arrives", "laut Bescheid, bei Zugang")
                    .into(),
            ),
            ..e("ihk", "IHK-Beitrag".into(), None, None, f.kapitalgesellschaft)
        },
    ];
    if f.kapitalgesellschaft {
        let jan = NaiveDate::from_ymd_opt(jahr, 1, 1);
        // The duties of the year before, which fall into this calendar, exist only from the first
        // Geschäftsjahr on; the Transparenzregister check follows the first Feststellung.
        let gilt = jan.is_some_and(|j| jahrespflichten(f.beginn_erstes_geschaeftsjahr, j - Days::new(1)));
        let ende = |k: &str| jan.map(|d| d + Months::new(w.ganz(k)) - Days::new(1));
        if f.klein {
            v.push(e(
                "feststellung",
                format!("Feststellung Jahresabschluss {vor}"),
                None,
                ende("feststellung_monate_klein"),
                gilt,
            ));
        }
        // The details of the wirtschaftlich Berechtigten are checked once a year with the
        // Feststellung (§ 20 Abs. 1 GwG); the yearly fee comes by Bescheid.
        v.push(Eintrag {
            hinweis: Some({
                let g = w.betrag("transparenzregister_gebuehr");
                match sp {
                    Sprache::De => format!(
                        "Mit der Feststellung prüfen, ob Name, Wohnort, Staatsangehörigkeiten und Beteiligung noch stimmen; Jahresgebühr laut Bescheid, {} Euro",
                        g.to_string().replace('.', ",")
                    ),
                    Sprache::En => format!(
                        "With the Feststellung, check that name, place of residence, nationalities and share are still right; yearly fee as the Bescheid says, {g} euro"
                    ),
                }
            }),
            ..e(
                "transparenzregister",
                sp.pick("Check the Transparenzregister", "Transparenzregister prüfen").into(),
                None,
                if f.klein { ende("feststellung_monate_klein") } else { None },
                gilt,
            )
        });
        v.push(e(
            "offenlegung",
            format!("Hinterlegung oder Offenlegung {vor}"),
            None,
            ende("offenlegung_monate"),
            gilt,
        ));
    }
    v
}

// Source: kb lohn/sozialversicherung-selbststaendiger.md.
/// A group of § 2 Satz 1 SGB VI as the self-employed person names it; Decuma never decides it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PensionGroup {
    /// Nr. 1, Lehrer und Erzieher.
    Teaching,
    /// Nr. 2, Pflegepersonen in der Kranken-, Wochen-, Säuglings- oder Kinderpflege.
    Care,
    /// Nr. 3, Hebammen und Entbindungspfleger.
    Midwife,
    /// Nr. 5, Künstler und Publizisten nach dem KSVG (insured through the Künstlersozialkasse).
    ArtistOrPublicist,
    /// Nr. 8, Gewerbetreibende in der Handwerksrolle.
    Handwerk,
    /// Nr. 9, auf Dauer und im Wesentlichen nur für einen Auftraggeber.
    OneClient,
}

/// The answers of a self-employed natürliche Person behind the social insurance entries.
#[derive(Clone, Debug, Default)]
pub struct Selbststaendig {
    /// None: not answered; empty: none of the groups.
    pub gruppen: Option<Vec<PensionGroup>>,
    /// Regularly employs an insured employee in connection with the activity (§ 2 Satz 2 SGB VI:
    /// trainees count, geringfügig Beschäftigte do not).
    pub versicherte_arbeitnehmer: bool,
    /// The day the self-employed activity was taken up.
    pub beginn: Option<NaiveDate>,
    /// The day the artistic or publicist activity was first taken up.
    pub kuenstlerisch_seit: Option<NaiveDate>,
    /// The expected Arbeitseinkommen of the calendar year from that activity.
    pub arbeitseinkommen: Option<Betrag>,
    /// Currently insured through the Künstlersozialkasse (§ 3 Abs. 3 KSVG); none: not answered.
    pub ksk_versichert: Option<bool>,
    /// Active the whole calendar year (else the limit of § 3 Abs. 1 Satz 2 KSVG is reduced, which
    /// Decuma does not compute).
    pub ganzes_jahr: bool,
    /// The person asked whether she is self-employed or employed (Scheinselbständigkeit).
    pub statusfrage: bool,
}

/// The day before the end of `monate` months after `d`: the exact last day of these periods is not
/// computed (kb, open point), the reminder lies safely before it (lohn-selbst-002).
fn vor_ablauf(d: NaiveDate, monate: u32) -> NaiveDate {
    d + Months::new(monate) - Days::new(1)
}

/// The social insurance entries of a self-employed person for the calendar of `jahr` (kb
/// lohn/sozialversicherung-selbststaendiger.md, "Folgen für die Software"): a Hinweis from the
/// person's answers, never a finding; the Meldung for Nr. 1 to 3 and 9, the exemption and the
/// Statusfeststellung on request for Nr. 9, the Künstlersozialkasse for Nr. 5. No contribution
/// amount. An entry tied to the start is listed in the years from the start to its day.
pub fn sozialversicherung(w: &Werte, jahr: i32, s: &Selbststaendig, sp: Sprache) -> Vec<Eintrag> {
    use PensionGroup::*;
    let de = sp == Sprache::De;
    let Some(gruppen) = &s.gruppen else {
        return vec![Eintrag {
            frage: Some(sp.pick(
                "Which of these do you do self-employed: teaching, care, midwife, artist or publicist, Handwerk in the Handwerksrolle, or essentially for one client only? Or none of them? State pension_groups with obligation.set_inputs.",
                "Übst du selbständig eine dieser Tätigkeiten aus: Lehre, Pflege, Hebamme, Kunst oder Publizistik, Handwerk in der Handwerksrolle, oder arbeitest du im Wesentlichen nur für einen Auftraggeber? Oder keine davon?",
            ).into()),
            ..e(
                "rentenversicherung",
                sp.pick("Pension insurance as a self-employed person", "Rentenversicherung als Selbständige").into(),
                None,
                None,
                true,
            )
        }];
    };
    let hat = |g: PensionGroup| gruppen.contains(&g);
    let tag = |d: NaiveDate| sp.tag(d);
    let frage_beginn = s.beginn.is_none().then(|| {
        sp.pick(
            "Since when are you self-employed? State self_employed_since with obligation.set_inputs.",
            "Seit wann bist du selbständig tätig?",
        )
        .to_string()
    });
    // Nr. 1, 2 and 9 only without an insured employee; Nr. 3 always (§ 2 Satz 1 SGB VI).
    let nr: Vec<&str> = [(Teaching, "1"), (Care, "2"), (Midwife, "3"), (OneClient, "9")]
        .into_iter()
        .filter(|(g, _)| hat(*g) && (*g == Midwife || !s.versicherte_arbeitnehmer))
        .map(|x| x.1)
        .collect();
    let mut v = vec![];
    if !nr.is_empty() {
        let nr = nr.join(", ");
        let monate = w.ganz("rv_meldung_monate");
        let mut h = if de {
            format!(
                "Nach deiner Angabe (§ 2 Satz 1 Nr. {nr} SGB VI) möglicherweise rentenversicherungspflichtig; ob die Pflicht besteht, entscheidet die Deutsche Rentenversicherung. Melde dich innerhalb von {monate} Monaten nach der Aufnahme mit ihrem Vordruck (§ 190a Abs. 1 SGB VI)."
            )
        } else {
            format!(
                "By your answer (§ 2 Satz 1 Nr. {nr} SGB VI) possibly subject to compulsory pension insurance; the Deutsche Rentenversicherung decides whether it applies. Register within {monate} months of taking up the activity, on its form (§ 190a Abs. 1 SGB VI)."
            )
        };
        if let Some(halb) = s
            .beginn
            .and_then(|b| NaiveDate::from_ymd_opt(b.year() + w.ganz("rv_halber_regelbeitrag_jahre") as i32, 12, 31))
        {
            h += &if de {
                format!(
                    " Bis {} ist der halbe Regelbeitrag möglich, auf Antrag der volle (§ 165 Abs. 1 Satz 2 SGB VI).",
                    tag(halb)
                )
            } else {
                format!(
                    " Until {} the half Regelbeitrag is possible, the full one on request (§ 165 Abs. 1 Satz 2 SGB VI).",
                    tag(halb)
                )
            };
        }
        v.push(Eintrag {
            hinweis: Some(h),
            frage: frage_beginn.clone(),
            ..e(
                "rentenversicherung",
                sp.pick(
                    "Register with the Rentenversicherung",
                    "Meldung an die Rentenversicherung",
                )
                .into(),
                s.beginn,
                s.beginn.map(|b| vor_ablauf(b, monate)),
                true,
            )
        });
    } else if hat(Handwerk) {
        v.push(Eintrag {
            hinweis: Some(sp.pick(
                "By your answer (§ 2 Satz 1 Nr. 8 SGB VI) possibly subject to compulsory pension insurance; the Deutsche Rentenversicherung decides whether it applies. Once you are entered in the Handwerksrolle no registration of your own is needed (§ 190a Abs. 1 SGB VI).",
                "Nach deiner Angabe (§ 2 Satz 1 Nr. 8 SGB VI) möglicherweise rentenversicherungspflichtig; ob die Pflicht besteht, entscheidet die Deutsche Rentenversicherung. Ist die Eintragung in die Handwerksrolle erfolgt, ist keine eigene Meldung nötig (§ 190a Abs. 1 SGB VI).",
            ).into()),
            ..e(
                "rentenversicherung",
                sp.pick("Pension insurance as a craftsperson", "Rentenversicherung als Handwerker").into(),
                None,
                None,
                true,
            )
        });
    } else {
        let ksk = hat(ArtistOrPublicist);
        let jahre = w.ganz("rv_antrag_jahre");
        let bis = s.beginn.map(|b| vor_ablauf(b, 12 * jahre));
        v.push(Eintrag {
            grund: Some(if ksk {
                sp.pick(
                    "By your answer insured through the Künstlersozialkasse (§ 2 Satz 1 Nr. 5 SGB VI).",
                    "Nach deiner Angabe über die Künstlersozialkasse (§ 2 Satz 1 Nr. 5 SGB VI).",
                )
                .into()
            } else {
                sp.pick(
                    "By your answer no compulsory pension insurance by law (§ 2 SGB VI).",
                    "Nach deiner Angabe keine Rentenversicherungspflicht kraft Gesetzes (§ 2 SGB VI).",
                )
                .into()
            }),
            hinweis: (!ksk).then(|| {
                if de {
                    format!("Pflichtversicherung auf Antrag innerhalb von {jahre} Jahren nach der Aufnahme möglich (§ 4 Abs. 2 SGB VI){}. Nicht abgefragt sind Seelotsen, Hausgewerbetreibende sowie Küstenschiffer und Küstenfischer (§ 2 Satz 1 Nr. 4, 6 und 7 SGB VI): für sie sagt diese Angabe nichts; sie werden in der Regel von ihrer Stelle gemeldet.", bis.map(|b| format!(", also bis {}", tag(b))).unwrap_or_default())
                } else {
                    format!("Compulsory insurance on request possible within {jahre} years of taking up the activity (§ 4 Abs. 2 SGB VI){}. Not asked are Seelotsen, Hausgewerbetreibende and Küstenschiffer und Küstenfischer (§ 2 Satz 1 Nr. 4, 6 and 7 SGB VI): this answer says nothing for them; they are usually registered by their body.", bis.map(|b| format!(", that is until {}", tag(b))).unwrap_or_default())
                }
            }),
            ..e(
                "rentenversicherung",
                sp.pick("Pension insurance as a self-employed person", "Rentenversicherung als Selbständige").into(),
                s.beginn,
                bis.filter(|_| !ksk),
                false,
            )
        });
    }
    if hat(OneClient) && !s.versicherte_arbeitnehmer {
        let (jahre, monate) = (w.ganz("rv_befreiung_jahre"), w.ganz("rv_befreiung_rueckwirkung_monate"));
        let erst = s.beginn.map(|b| {
            if de {
                format!(
                    ", bei erstmaliger Aufnahme am {} also {jahre} Jahre nach diesem Tag",
                    tag(b)
                )
            } else {
                format!(", for a first start on {} so {jahre} years after that day", tag(b))
            }
        });
        v.push(Eintrag {
            hinweis: Some(if de {
                format!("Als Selbständige mit im Wesentlichen einem Auftraggeber (§ 2 Satz 1 Nr. 9 SGB VI) kannst du dich auf Antrag für {jahre} Jahre nach der erstmaligen Aufnahme einer solchen Tätigkeit befreien lassen{} (§ 6 Abs. 1a Satz 1 Nr. 1 SGB VI); ebenso nach Aufnahme einer zweiten selbständigen Tätigkeit, nicht aber, wenn eine bestehende nur umbenannt oder ihr Geschäftszweck nicht wesentlich verändert wurde (Satz 2 und 3). Den Zeitraum legt der Befreiungsbescheid der Rentenversicherung fest. Wer nach einer früheren selbständigen Tätigkeit erst nach Vollendung des 58. Lebensjahres so versicherungspflichtig wird, kann sich ebenfalls befreien lassen (Satz 1 Nr. 2). Der Antrag ist freiwillig; ab Beginn wirkt die Befreiung nur bei Antrag innerhalb von {monate} Monaten (§ 6 Abs. 4 SGB VI).", erst.unwrap_or_default())
            } else {
                format!("Working essentially for one client (§ 2 Satz 1 Nr. 9 SGB VI), you can be exempted on request for {jahre} years after first taking up such an activity{} (§ 6 Abs. 1a Satz 1 Nr. 1 SGB VI); likewise after taking up a second self-employed activity, but not when an existing one is only renamed or its purpose not changed substantially (Satz 2 and 3). The exemption notice of the Rentenversicherung sets the period. Whoever becomes so insured for the first time after a previous self-employed activity and after turning 58 can be exempted too (Satz 1 Nr. 2). The application is voluntary; the exemption applies from the start only if requested within {monate} months (§ 6 Abs. 4 SGB VI).", erst.unwrap_or_default())
            }),
            freiwillig: true,
            folge: Some(sp.pick(
                "Applied for later, the exemption applies from the day the application is received (§ 6 Abs. 4 SGB VI).",
                "Später beantragt, wirkt die Befreiung erst vom Eingang des Antrags an (§ 6 Abs. 4 SGB VI).",
            ).into()),
            ..e(
                "rentenversicherung_befreiung",
                sp.pick("Exemption as a founder, on request", "Befreiung als Existenzgründer, auf Antrag").into(),
                s.beginn,
                s.beginn.map(|b| vor_ablauf(b, monate)),
                true,
            )
        });
    }
    // Only for Nr. 9 or when the person asks (kb, "Folgen für die Software").
    if hat(OneClient) || s.statusfrage {
        let monate = w.ganz("statusfeststellung_monate");
        v.push(Eintrag {
            hinweis: Some(if de {
                format!("Ob du selbständig bist oder beschäftigt (Scheinselbständigkeit), stellt Decuma nicht fest. Auf Antrag klärt es die Deutsche Rentenversicherung Bund im Statusfeststellungsverfahren (§ 7a SGB IV); für den späteren Beginn einer Versicherungspflicht nach § 7a Abs. 5 SGB IV stellst du den freiwilligen Antrag innerhalb von {monate} Monat nach der Aufnahme.")
            } else {
                format!("Decuma does not decide whether you are self-employed or employed (Scheinselbständigkeit). On request the Deutsche Rentenversicherung Bund settles it in the Statusfeststellungsverfahren (§ 7a SGB IV); for a later start of compulsory insurance under § 7a Abs. 5 SGB IV, make the voluntary application within {monate} month of taking up the activity.")
            }),
            freiwillig: true,
            folge: Some(sp.pick(
                "Applied for later, the application is still possible; a finding of employment then does not start only on the day of the decision (§ 7a Abs. 5 SGB IV).",
                "Später beantragt, ist der Antrag weiter möglich; eine festgestellte Beschäftigung beginnt dann nicht erst mit der Bekanntgabe der Entscheidung (§ 7a Abs. 5 SGB IV).",
            ).into()),
            ..e(
                "statusfeststellung",
                sp.pick("Statusfeststellung, on request", "Statusfeststellung, auf Antrag").into(),
                s.beginn,
                s.beginn.map(|b| vor_ablauf(b, monate)),
                true,
            )
        });
    }
    if hat(ArtistOrPublicist) {
        let grenze = sp.eur(w.betrag("ksk_grenze"));
        let jahre = w.ganz("ksk_berufsanfaenger_jahre");
        // Unknown first start: a beginner (the limit does not apply), never the other way round.
        let anfang_bis = s.kuenstlerisch_seit.map(|d| d + Months::new(12 * jahre));
        let anfaenger = anfang_bis.is_none_or(|b| NaiveDate::from_ymd_opt(jahr, 1, 1).is_some_and(|j| j < b));
        let unter = !anfaenger && s.arbeitseinkommen.is_some_and(|x| x <= w.betrag("ksk_grenze"));
        // "voraussichtlich versicherungsfrei" only after the beginner years, for the whole year and
        // without an existing insurance; else "möglich" (§ 3 Abs. 1 to 3 KSVG; lohn-selbst-005).
        let frei = unter && s.ksk_versichert == Some(false) && s.ganzes_jahr;
        let mut h = sp
            .pick(
                "By your answer possibly insured for pension, health and long-term care through the Künstlersozialkasse (§ 1 KSVG), if you work as an artist or publicist for gain, not only temporarily, with at most one employee (trainees and geringfügig Beschäftigte do not count). The Künstlersozialkasse decides whether the activity is artistic or publicist.",
                "Nach deiner Angabe möglicherweise über die Künstlersozialkasse renten-, kranken- und pflegeversichert (§ 1 KSVG), wenn du die Tätigkeit erwerbsmäßig und nicht nur vorübergehend ausübst und höchstens einen Arbeitnehmer beschäftigst (Auszubildende und geringfügig Beschäftigte zählen nicht). Ob die Tätigkeit künstlerisch oder publizistisch ist, entscheidet die Künstlersozialkasse.",
            )
            .to_string();
        h += &match (anfaenger, de) {
            (true, true) => format!(
                " In den ersten {jahre} Jahren nach der erstmaligen Aufnahme{} gilt die Grenze von {grenze} Arbeitseinkommen im Jahr nicht (Berufsanfänger, § 3 Abs. 2 KSVG).",
                anfang_bis
                    .map(|b| format!(" (bis {})", tag(b - Days::new(1))))
                    .unwrap_or_default()
            ),
            (true, false) => format!(
                " In the first {jahre} years after first taking it up{} the limit of {grenze} Arbeitseinkommen a year does not apply (beginner, § 3 Abs. 2 KSVG).",
                anfang_bis
                    .map(|b| format!(" (until {})", tag(b - Days::new(1))))
                    .unwrap_or_default()
            ),
            (false, true) => format!(
                " Bei einem voraussichtlichen Arbeitseinkommen bis {grenze} im Jahr kann die Versicherungspflicht nach dem KSVG entfallen (§ 3 Abs. 1 KSVG)."
            ),
            (false, false) => format!(
                " With an expected Arbeitseinkommen up to {grenze} a year the compulsory insurance under the KSVG can end (§ 3 Abs. 1 KSVG)."
            ),
        };
        if unter && s.ksk_versichert == Some(true) {
            h += sp.pick(
                " You are insured through the Künstlersozialkasse already: the insurance continues as long as the Arbeitseinkommen stays at or below the limit no more than twice in six calendar years (§ 3 Abs. 3 KSVG). The Künstlersozialkasse counts the years and decides.",
                " Du bist nach deiner Angabe schon über die Künstlersozialkasse versichert: Die Versicherung bleibt, solange das Arbeitseinkommen nicht mehr als zweimal in sechs Kalenderjahren die Grenze nicht übersteigt (§ 3 Abs. 3 KSVG). Die Jahre zählt und entscheidet die Künstlersozialkasse.",
            );
        } else if unter && !s.ganzes_jahr {
            h += sp.pick(
                " Working only part of the year, the limit is reduced accordingly (§ 3 Abs. 1 Satz 2 KSVG); the Künstlersozialkasse decides.",
                " Bist du nur in einem Teil des Jahres tätig, ist die Grenze entsprechend herabgesetzt (§ 3 Abs. 1 Satz 2 KSVG); das entscheidet die Künstlersozialkasse.",
            );
        }
        h += sp.pick(
            " You bear half of the contributions; the share of a month is due on the fifth of the month after (§§ 15, 16, 16a KSVG).",
            " Du trägst die Hälfte der Beiträge; der Anteil eines Monats ist am Fünften des Folgemonats fällig (§§ 15, 16, 16a KSVG).",
        );
        let frage = if s.kuenstlerisch_seit.is_none() {
            Some(sp.pick(
                "When did you first take up the artistic or publicist activity? State artistic_activity_since with obligation.set_inputs.",
                "Wann hast du die künstlerische oder publizistische Tätigkeit erstmals aufgenommen?",
            ).to_string())
        } else if !anfaenger && s.arbeitseinkommen.is_none() {
            Some(if de {
                format!(
                    "Welches Arbeitseinkommen erwartest du {jahr} aus der künstlerischen oder publizistischen Tätigkeit?"
                )
            } else {
                format!(
                    "What Arbeitseinkommen do you expect in {jahr} from the artistic or publicist activity? State expected_artistic_income with obligation.set_inputs."
                )
            })
        } else if unter && s.ksk_versichert.is_none() {
            Some(sp.pick(
                "Are you currently insured through the Künstlersozialkasse? State insured_through_ksk with obligation.set_inputs.",
                "Bist du derzeit über die Künstlersozialkasse versichert?",
            ).to_string())
        } else {
            None
        };
        v.push(Eintrag {
            grund: frei.then(|| if de {
                format!("Nach deiner Angabe voraussichtliches Arbeitseinkommen {jahr} bis {grenze} über das ganze Jahr, nach der Berufsanfängerzeit und ohne bestehende Versicherung: voraussichtlich versicherungsfrei (§ 3 Abs. 1 KSVG). Die Berufsanfängerzeit verlängert sich um Zeiten ohne Versicherungspflicht nach dem KSVG (§ 3 Abs. 2 Satz 2 KSVG); ob das bei dir so ist und ob du versicherungsfrei bist, entscheidet die Künstlersozialkasse.")
            } else {
                format!("By your answer an expected Arbeitseinkommen {jahr} up to {grenze} over the whole year, after the beginner years and without an existing insurance: probably free of compulsory insurance (§ 3 Abs. 1 KSVG). The beginner years are extended by times without compulsory insurance under the KSVG (§ 3 Abs. 2 Satz 2 KSVG); whether that applies to you and whether you are free of it, the Künstlersozialkasse decides.")
            }),
            hinweis: (!frei).then_some(h),
            frage: frage.filter(|_| !frei),
            ..e(
                "kuenstlersozialkasse",
                sp.pick("Insurance through the Künstlersozialkasse", "Versicherung über die Künstlersozialkasse").into(),
                None,
                None,
                !frei,
            )
        });
    }
    v.retain(|x| x.von.is_none_or(|d| d.year() <= jahr) && x.datum.is_none_or(|d| d.year() >= jahr));
    v
}

/// The four OSS days of a year: the calendar days, never moved (whether a weekend moves them is not
/// settled; the earlier day is safe).
pub fn oss_termine(w: &Werte, jahr: i32) -> Vec<NaiveDate> {
    w.tage("oss_termine")
        .iter()
        .filter_map(|t| tag(if t.starts_with("01-") { jahr + 1 } else { jahr }, t))
        .collect()
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct Ksa {
    pub abgabe: Betrag,
    pub meldung_bis: Option<NaiveDate>,
    /// None while the rate of the year after is not set yet.
    pub vorauszahlung_je_monat: Option<Betrag>,
}

/// The Künstlersozialabgabe of `jahr` and the monthly prepayment of the year after (§§ 25, 27
/// KSVG). A year whose rate is not in the rule data is refused; the prepayment waits for the rate
/// of the year after.
pub fn ksa(w: &Werte, jahr: i32, entgelte: Betrag) -> Result<Ksa, Error> {
    let satz = |j: i32| -> Result<Betrag, Error> {
        w.text_opt(&format!("kuenstlersozialabgabe_satz_{j}"))
            .and_then(|s| s.parse().ok())
            .ok_or_else(|| {
                Error::new(
                    Code::Validation,
                    format!("the rate of the Künstlersozialabgabe for {j} is not available yet"),
                )
                .de(format!(
                    "Der Abgabesatz der Künstlersozialabgabe für {j} liegt noch nicht vor."
                ))
                .next("It is set by 30 September of the year before; repeat then.")
                .next_de("Er wird bis zum 30. September des Vorjahres bestimmt; dann erneut berechnen")
            })
    };
    let pct = Betrag::from(100);
    let abgabe = (entgelte * satz(jahr)? / pct).round_dp(2);
    let vz = satz(jahr + 1)
        .ok()
        .map(|s| (entgelte / Betrag::from(12) * s / pct).round_dp(2));
    Ok(Ksa {
        abgabe,
        meldung_bis: w
            .tage("kuenstlersozialabgabe_meldung")
            .first()
            .and_then(|t| tag(jahr + 1, t)),
        vorauszahlung_je_monat: vz.map(|vz| {
            if vz <= w.betrag("kuenstlersozialabgabe_vorauszahlung_bis") {
                Betrag::ZERO
            } else {
                vz
            }
        }),
    })
}

/// The three days of a founding; each may be missing.
pub struct Gruendung {
    pub beurkundung: Option<NaiveDate>,
    pub eintragung: Option<NaiveDate>,
    pub beginn: Option<NaiveDate>,
    pub personal: bool,
    /// The day the Gewerbeanzeige was made ("angezeigt am").
    pub gewerbeanzeige: Option<NaiveDate>,
    /// An Einzelunternehmen with the activity the person stated; None: a GmbH or UG.
    pub einzelunternehmen: Option<crate::elsterfse::Activity>,
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
#[schemars(rename = "GruendungSchritt")]
pub struct Schritt {
    /// Stable key: elster, anzeige, transparenzregister, gewerbeanzeige, unfallversicherung,
    /// voranmeldung, betriebsnummer, eroeffnungsbilanz.
    pub id: String,
    pub aufgabe: String,
    #[serde(rename = "date")]
    pub datum: Option<NaiveDate>,
    pub spaetestens: Option<NaiveDate>,
    #[serde(rename = "kind")]
    pub art: Option<String>,
    /// The day it was done, where recorded.
    pub erledigt_am: Option<NaiveDate>,
    /// One plain line: how it was done or what to do.
    #[serde(rename = "notice")]
    pub hinweis: Option<String>,
}

/// The checklist of a founding with its dates. The month for the notification and the Fragebogen
/// runs from the earliest event (named as the method); the first Voranmeldung is the one of the
/// month the activity began in, due on the tenth after it, moved by `verschieben`. Texts in `sp`.
pub fn checkliste(w: &Werte, g: &Gruendung, verschieben: impl Fn(NaiveDate) -> NaiveDate, sp: Sprache) -> Vec<Schritt> {
    let s = |id: &str, aufgabe: &str, datum, spaetestens, art: Option<&str>| Schritt {
        id: id.into(),
        aufgabe: aufgabe.into(),
        datum,
        spaetestens,
        art: art.map(String::from),
        erledigt_am: None,
        hinweis: None,
    };
    let fruehestes = [g.beurkundung, g.eintragung, g.beginn].into_iter().flatten().min();
    let mut v = vec![
        s(
            "elster",
            // A new company gets no Organisationskonto before its Steuernummer: the account for the
            // Fragebogen is registered with an e-mail address only (kb
            // verwaltung/gruendung-steuerliche-erfassung.md, vw-gruend-001).
            // An Einzelunternehmer registers with the steuerliche Identifikationsnummer, account
            // type "Für eine Privatperson" (kb verwaltung/gruendung-einzelunternehmen.md, step 1).
            if g.einzelunternehmen.is_some() {
                sp.pick(
                    "Create your ELSTER user account with your tax identification number (for a private person)",
                    "ELSTER-Benutzerkonto mit deiner Identifikationsnummer anlegen (für eine Privatperson)",
                )
            } else {
                sp.pick(
                    "Create an ELSTER user account with an e-mail address only",
                    "ELSTER-Benutzerkonto nur mit E-Mail-Adresse anlegen",
                )
            },
            g.beurkundung,
            None,
            Some(sp.pick("before the Fragebogen", "vor dem Fragebogen")),
        ),
        s(
            "anzeige",
            sp.pick(
                "Notify the founding with the Fragebogen zur steuerlichen Erfassung, applying for the USt-IdNr. in it",
                "Anzeige der Gründung und Fragebogen zur steuerlichen Erfassung, darin USt-IdNr. beantragen",
            ),
            None,
            fruehestes.map(|d| d + Months::new(w.ganz("gruendung_anzeige_monate"))),
            None,
        ),
        s(
            "transparenzregister",
            sp.pick(
                "Notify the Transparenzregister",
                "Mitteilung an das Transparenzregister",
            ),
            g.eintragung,
            None,
            Some(sp.pick("without delay after the entry", "unverzüglich nach der Eintragung")),
        ),
        Schritt {
            erledigt_am: g.gewerbeanzeige,
            hinweis: Some(
                sp.pick(
                    "Ask your Gemeinde what it needs for the notification.",
                    "Was die Gemeinde für die Anzeige braucht, erfragst du bei deiner Gemeinde.",
                )
                .into(),
            ),
            ..s(
                "gewerbeanzeige",
                "Gewerbeanzeige",
                g.beginn,
                None,
                Some(sp.pick("together with the start", "gleichzeitig mit dem Beginn")),
            )
        },
        s(
            "unfallversicherung",
            sp.pick(
                "Notify the Berufsgenossenschaft if the Gewerbeanzeige is not made by then",
                "Anzeige an die Berufsgenossenschaft, falls die Gewerbeanzeige nicht bis dahin erstattet ist",
            ),
            None,
            g.beginn
                .map(|d| d + Days::new(w.ganz("unfallversicherung_tage").into())),
            None,
        ),
    ];
    // An Einzelunternehmen has no Transparenzregister entry here; a freier Beruf makes no
    // Gewerbeanzeige, the Fragebogen is its notification (§ 138 Abs. 1 Satz 3 AO).
    if let Some(a) = g.einzelunternehmen {
        v.retain(|x| {
            x.id != "transparenzregister" && (a == crate::elsterfse::Activity::Gewerbe || x.id != "gewerbeanzeige")
        });
    }
    // § 192 Abs. 1 Satz 2 SGB VII: a Gewerbeanzeige within the week fulfils the notification.
    let woche = g
        .beginn
        .map(|d| d + Days::new(w.ganz("unfallversicherung_tage").into()));
    if let (Some(a), Some(bis)) = (g.gewerbeanzeige, woche)
        && a <= bis
        && let Some(u) = v.iter_mut().find(|x| x.id == "unfallversicherung")
    {
        u.erledigt_am = Some(a);
        u.hinweis = Some(
            sp.pick(
                "Fulfilled by the Gewerbeanzeige in the week after the start (§ 192 Abs. 1 SGB VII).",
                "Durch die Gewerbeanzeige in der Woche nach dem Beginn erfüllt (§ 192 Abs. 1 SGB VII).",
            )
            .into(),
        );
    }
    if let Some(b) = g.beginn {
        let monat = NaiveDate::from_ymd_opt(b.year(), b.month(), 10).map(|d| d + Months::new(1));
        v.push(s(
            "voranmeldung",
            &match sp {
                Sprache::De => format!("erste Voranmeldung für {} {}", MONATE[b.month0() as usize], b.year()),
                Sprache::En => format!("first Voranmeldung for {}", b.format("%B %Y")),
            },
            None,
            monat.map(verschieben),
            None,
        ));
    }
    v
}

/// Tasks that are due only on an event: the Betriebsnummer before the first notice to social
/// security (§ 18i SGB IV).
pub fn betriebsnummer(erste_einstellung: Option<NaiveDate>, sp: Sprache) -> Option<Schritt> {
    erste_einstellung.map(|d| Schritt {
        id: "betriebsnummer".into(),
        erledigt_am: None,
        hinweis: None,
        aufgabe: sp
            .pick(
                "Apply for the Betriebsnummer at the Bundesagentur für Arbeit",
                "Betriebsnummer bei der Bundesagentur für Arbeit beantragen",
            )
            .into(),
        datum: Some(d),
        spaetestens: None,
        art: Some(
            sp.pick(
                "before the first notification to social security",
                "vor der ersten Meldung zur Sozialversicherung",
            )
            .into(),
        ),
    })
}

const MONATE: [&str; 12] = [
    "Januar",
    "Februar",
    "März",
    "April",
    "Mai",
    "Juni",
    "Juli",
    "August",
    "September",
    "Oktober",
    "November",
    "Dezember",
];

#[cfg(test)]
mod tests {
    use super::*;

    /// kb verwaltung/gruendung-steuerliche-erfassung.md, step 7 (§ 192 Abs. 1 SGB VII): a
    /// Gewerbeanzeige within the week after the start fulfils the notification to the
    /// Unfallversicherung; one a day later does not.
    #[test]
    fn gewerbeanzeige_in_der_woche_erfuellt_unfallversicherung() {
        let w = Werte::aus(
            &serde_json::json!([{ "schluessel": "unfallversicherung_tage", "wert": "7" },
            { "schluessel": "gruendung_anzeige_monate", "wert": "1" }]),
        );
        let beginn = NaiveDate::from_ymd_opt(2027, 2, 1);
        for (tag, erfuellt) in [(8, true), (9, false)] {
            let g = Gruendung {
                beurkundung: None,
                eintragung: None,
                beginn,
                personal: false,
                gewerbeanzeige: NaiveDate::from_ymd_opt(2027, 2, tag),
                einzelunternehmen: None,
            };
            let c = checkliste(&w, &g, |d| d, Sprache::De);
            let u = c.iter().find(|s| s.id == "unfallversicherung").unwrap();
            assert_eq!(u.erledigt_am.is_some(), erfuellt, "Gewerbeanzeige am {tag}.02.");
            let a = c.iter().find(|s| s.id == "gewerbeanzeige").unwrap();
            assert_eq!(a.erledigt_am, g.gewerbeanzeige);
        }
    }
}
