//! Further duties as calendar entries and the founding checklist, pure, over `verwaltung pflichten`
//! (kb verwaltung/weitere-pflichten-kalender.md, kb verwaltung/gruendung-steuerliche-erfassung.md).
//! A derived trigger says what was found; whether a service is artistic or the OSS applies is the
//! person's matter.

use chrono::{Datelike, Days, Months, NaiveDate};
use decuma_commands::{Code, Error, Sprache};
use decuma_core::Betrag;
use serde::Serialize;

use crate::zahlung::Werte;

fn tag(jahr: i32, mmdd: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(&format!("{jahr}-{mmdd}"), "%Y-%m-%d").ok()
}

/// The facts the calendar of a year asks or reads from the books.
#[derive(Default)]
pub struct Fakten {
    pub versicherte_beschaeftigte_vorjahr: bool,
    pub kuenstler_entgelte_vorjahr: Betrag,
    pub erloese_nichtunternehmer_eu: Betrag,
    pub versendungen_eu: Betrag,
    pub eingaenge_eu: Betrag,
    pub kapitalgesellschaft: bool,
    pub klein: bool,
    pub betriebsstaette: bool,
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
}

fn e(id: &str, pflicht: String, von: Option<NaiveDate>, datum: Option<NaiveDate>, eintrag: bool) -> Eintrag {
    Eintrag {
        id: id.into(),
        pflicht,
        von,
        datum,
        hinweis: None,
        eintrag,
    }
}

/// Which trigger from the books speaks: above its threshold.
pub fn oss(w: &Werte, erloese: Betrag) -> bool {
    erloese > w.betrag("oss_schwelle")
}
pub fn kuenstlersozialabgabe(w: &Werte, entgelte: Betrag) -> bool {
    entgelte > w.betrag("kuenstlersozialabgabe_grenze")
}
pub fn intrastat(w: &Werte, versendungen: Betrag, eingaenge: Betrag) -> bool {
    versendungen > w.betrag("intrastat_versendung") || eingaenge > w.betrag("intrastat_eingang")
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
            kuenstlersozialabgabe(w, f.kuenstler_entgelte_vorjahr),
        ),
        e(
            "oss",
            "One-Stop-Shop".into(),
            None,
            None,
            oss(w, f.erloese_nichtunternehmer_eu),
        ),
        e(
            "intrastat",
            "Intrastat".into(),
            None,
            None,
            intrastat(w, f.versendungen_eu, f.eingaenge_eu),
        ),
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
        let ende = |k: &str| jan.map(|d| d + Months::new(w.ganz(k)) - Days::new(1));
        if f.klein {
            v.push(e(
                "feststellung",
                format!("Feststellung Jahresabschluss {vor}"),
                None,
                ende("feststellung_monate_klein"),
                true,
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
                true,
            )
        });
        v.push(e(
            "offenlegung",
            format!("Hinterlegung oder Offenlegung {vor}"),
            None,
            ende("offenlegung_monate"),
            true,
        ));
    }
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
    pub vorauszahlung_je_monat: Betrag,
}

/// The Künstlersozialabgabe of `jahr` and the monthly prepayment of the year after (§§ 25, 27
/// KSVG). A year whose rate is not in the rule data is refused.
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
    let vz = (entgelte / Betrag::from(12) * satz(jahr + 1)? / pct).round_dp(2);
    Ok(Ksa {
        abgabe,
        meldung_bis: w
            .tage("kuenstlersozialabgabe_meldung")
            .first()
            .and_then(|t| tag(jahr + 1, t)),
        vorauszahlung_je_monat: if vz <= w.betrag("kuenstlersozialabgabe_vorauszahlung_bis") {
            Betrag::ZERO
        } else {
            vz
        },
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
            sp.pick(
                "Create an ELSTER user account with an e-mail address only",
                "ELSTER-Benutzerkonto nur mit E-Mail-Adresse anlegen",
            ),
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
            };
            let c = checkliste(&w, &g, |d| d, Sprache::De);
            let u = c.iter().find(|s| s.id == "unfallversicherung").unwrap();
            assert_eq!(u.erledigt_am.is_some(), erfuellt, "Gewerbeanzeige am {tag}.02.");
            let a = c.iter().find(|s| s.id == "gewerbeanzeige").unwrap();
            assert_eq!(a.erledigt_am, g.gewerbeanzeige);
        }
    }
}
