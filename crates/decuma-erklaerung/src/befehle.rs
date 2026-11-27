//! The Umsatzsteuererklärung as a Meldung (Meldungsart `umsatzsteuererklaerung`, domain model I-12):
//! computed from the lines of the year by the Formulardefinition of its year, reconciled with the
//! Voranmeldungen as they went out, the Zusammenfassenden Meldungen and the tax Konten; released by
//! a human of the Mandant with the second factor for exactly its hash, transmitted by hand with
//! the input sheet, locked after the Übermittlung, or recorded as filed elsewhere. A Berichtigung
//! is the next version with Kennzahl 110 and the tax so far in line 125.

use std::collections::BTreeMap;

use chrono::{Datelike, NaiveDate};
use decuma_buchhaltung::regeln;
use decuma_commands::{Code, Command, Ctx, Error, Freigabeklasse, Kind, Sprache};
use decuma_core::{Betrag, Uuid};
use decuma_mandant::fristen::{Land, Zeitraum};
use decuma_meldung::angaben::{self, Fakten};
use decuma_meldung::formular::{self, Definition, Eingabe, Ergebnis};
use decuma_meldung::{Verlauf, tx};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::ust::{self, Abstimmung, Differenz, Monat};

pub const MELDUNGSART: &str = decuma_meldung::JAHRESERKLAERUNG;
const FORMULAR: &str = "ust2a";

fn name(jahr: i32) -> String {
    format!("ust-{jahr}")
}

fn conflict(
    en: impl Into<String>,
    de: impl Into<String>,
    next: impl Into<String>,
    next_de: impl Into<String>,
) -> Error {
    Error::new(Code::Conflict, en).de(de).next(next).next_de(next_de)
}

fn validation(en: impl Into<String>, de: impl Into<String>) -> Error {
    Error::new(Code::Validation, en).de(de)
}

fn internal(e: impl std::fmt::Display) -> Error {
    Error::new(Code::Internal, e.to_string())
}

/// The fields compared to decide whether the values changed since the last transmitted version:
/// every Kennzahl except the mark of a Berichtigung and the final line.
fn vergleich(w: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    w.iter()
        .filter(|(k, _)| !["110", "820", "z125"].contains(&k.as_str()))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect()
}

fn betraege(w: &BTreeMap<String, String>) -> BTreeMap<String, Betrag> {
    w.iter()
        .filter_map(|(k, v)| Some((k.clone(), v.parse().ok()?)))
        .collect()
}

/// One line of the form as shown and as entered in the portal.
#[derive(Clone, Serialize, schemars::JsonSchema)]
pub struct Formularzeile {
    pub zeile: u32,
    pub kennzahl: Option<String>,
    pub feld: String,
    #[serde(rename = "name")]
    pub bezeichnung: String,
    pub wert: String,
    /// The Buchungen behind the value.
    pub buchungen: Vec<Uuid>,
}

struct Stand {
    jahr: i32,
    z: Zeitraum,
    zeilen: Vec<formular::Zeile>,
    def: Definition,
    ergebnis: Ergebnis,
    werte: BTreeMap<String, String>,
    abstimmung: Abstimmung,
    zm: Vec<Differenz>,
    steuerkonten: Option<Differenz>,
    vorauszahlungssoll: Betrag,
    berichtigt: bool,
    stand: Value,
    hash: Vec<u8>,
    f: Fakten,
    frist: Option<NaiveDate>,
    kalender: Vec<decuma_mandant::fristen::Kalender>,
    land: Option<Land>,
}

impl Stand {
    fn zustand(&self) -> &'static str {
        if self.f.bereits_uebermittelt() {
            "uebermittelt"
        } else if self.f.gueltige(&self.hash).is_some() {
            "freigegeben"
        } else if !self.f.gesendet.is_empty() {
            "berichtigung_noetig"
        } else {
            "entwurf"
        }
    }
    fn wert(&self, k: &str) -> Betrag {
        decuma_abschluss::zwei(self.ergebnis.wert(k).map_or(Betrag::ZERO, |w| w.gemeldet))
    }
    fn kalender(&self) -> Option<(&decuma_mandant::fristen::Kalender, Land)> {
        let land = self.land?;
        self.kalender
            .iter()
            .find(|k| k.ab <= self.z.bis && self.z.bis <= k.bis)
            .map(|k| (k, land))
    }
}

/// The Sondervorauszahlung declared for the year (the newest record).
async fn sondervorauszahlung(ctx: &mut Ctx, jahr: i32) -> Result<Betrag, Error> {
    let b: Option<Betrag> =
        sqlx::query_scalar("select betrag from sondervorauszahlung where jahr = $1 order by erfasst_am desc limit 1")
            .bind(jahr)
            .fetch_optional(ctx.db())
            .await?;
    Ok(b.unwrap_or_default())
}

/// The sonstige Leistungen of the transmitted Zusammenfassenden Meldungen of the year, per quarter
/// (the newest version of each Meldung).
async fn zm_je_quartal(ctx: &mut Ctx, z: &Zeitraum) -> Result<BTreeMap<u32, Betrag>, Error> {
    let rows: Vec<(String, i32, NaiveDate, Value)> = sqlx::query_as(
        "select u.meldung, t.version, u.bis, u.stand -> 'werte' from uebermittelt t join uebermittlung u on u.id = t.uebermittlung_id
          where u.meldungsart = $1 and u.von >= $2 and u.bis <= $3 order by u.meldung, t.version",
    )
    .bind(decuma_meldung::zm::MELDUNGSART)
    .bind(z.von)
    .bind(z.bis)
    .fetch_all(ctx.db())
    .await?;
    let mut neueste: BTreeMap<String, (NaiveDate, Value)> = BTreeMap::new();
    for (m, _, bis, w) in rows {
        neueste.insert(m, (bis, w));
    }
    let mut out = BTreeMap::new();
    for (bis, w) in neueste.values() {
        let q = (bis.month() - 1) / 3 + 1;
        let s: Betrag = w
            .as_object()
            .into_iter()
            .flatten()
            .filter(|(k, _)| k.ends_with(":S"))
            .filter_map(|(_, v)| v.as_str()?.parse::<Betrag>().ok())
            .sum();
        *out.entry(q).or_default() += s;
    }
    Ok(out)
}

/// The movement of the tax Konten of the year: every line on a Konto the year's tax lines use,
/// output tax on the Haben side minus Vorsteuer on the Soll side.
async fn steuerkonten(ctx: &mut Ctx, zeilen: &[formular::Zeile], z: &Zeitraum) -> Result<Betrag, Error> {
    let mut konten: Vec<String> = zeilen
        .iter()
        .filter(|l| matches!(l.rolle.as_deref(), Some("steuer" | "vorsteuer")))
        .map(|l| l.konto.clone())
        .collect();
    konten.sort();
    konten.dedup();
    let s: Option<Betrag> = sqlx::query_scalar(
        "select sum(case when l.seite = 'haben' then l.betrag else -l.betrag end) from buchungszeile l join buchung b on b.id = l.buchung_id
          where l.konto = any($1) and b.datum between $2 and $3",
    )
    .bind(&konten)
    .bind(z.von)
    .bind(z.bis)
    .fetch_one(ctx.db())
    .await?;
    Ok(s.unwrap_or_default())
}

async fn stand(ctx: &mut Ctx, jahr: i32) -> Result<Stand, Error> {
    let (von, bis) = match (
        NaiveDate::from_ymd_opt(jahr, 1, 1),
        NaiveDate::from_ymd_opt(jahr, 12, 31),
    ) {
        (Some(a), Some(b)) => (a, b),
        _ => return Err(validation("no such year", "Dieses Jahr gibt es nicht.")),
    };
    let z = Zeitraum { von, bis };
    let version = regeln::version(ctx, "formulardefinition", FORMULAR, bis).await.map_err(|_| {
        conflict(
            format!("the Umsatzsteuererklärung {jahr} has no Formulardefinition in this version of Decuma"),
            format!("Für die Umsatzsteuererklärung {jahr} hat diese Version von Decuma noch kein Formular."),
            "Update Decuma to a release with the form of that year, or file it by hand and record it as filed elsewhere.",
            "Decuma aktualisieren oder die Erklärung von Hand abgeben und als extern abgegeben vermerken",
        )
    })?;
    let mut def =
        Definition::aus_eintraegen(&version.kennung, version.gueltig_ab, &version.inhalt).map_err(internal)?;
    // The rounding of the Voranmeldung, one setting (Definition::rundung_von).
    if let Ok(va) = regeln::version(ctx, "formulardefinition", "ustva", bis).await {
        def.rundung_von(&Definition::aus_eintraegen(&va.kennung, va.gueltig_ab, &va.inhalt).map_err(internal)?);
    }
    let zeilen = decuma_meldung::zeilen(ctx, &z, None).await?;
    let v = Verlauf::laden(ctx).await?;
    let mut monate = vec![];
    for p in decuma_meldung::zeitraeume(&v, jahr) {
        match decuma_meldung::stand(ctx, &decuma_meldung::name(&p)).await {
            Ok(st) => monate.push(Monat {
                zeitraum: p.kennung(),
                buecher: betraege(&st.b.werte),
                gemeldet: st.gesendet.last().map(|g| betraege(&g.werte)),
                exakt: ust::exakt(&st.b.ergebnis),
            }),
            // A period a Kleinunternehmer files nothing for.
            Err(e) if e.code == Code::Validation => {}
            Err(e) => return Err(e),
        }
    }
    let gesendet = angaben::gesendet(ctx, &name(jahr)).await?;
    let svz = sondervorauszahlung(ctx, jahr).await?;
    let soll = ust::vorauszahlungssoll(
        monate.iter().filter_map(|m| m.gemeldet.as_ref()?.get("83").copied()),
        svz,
    );
    let ist = v.am::<String>("besteuerungsart", bis).as_deref() == Some("ist");
    let sprache = ctx.sprache;
    let rechnen = |berichtigt: bool, z125: Betrag| {
        formular::berechnen(
            &def,
            &Eingabe {
                von,
                bis,
                zeilen: &zeilen,
                datum_wechsel: None,
                berichtigt,
                sondervorauszahlung: None,
                sprache,
                eingaben: BTreeMap::from([("133".to_string(), ust::kz133(ist)), ("z125".to_string(), z125)]),
            },
        )
    };
    let mut ergebnis = rechnen(false, soll);
    let mut werte = formular::werte(&def, &ergebnis, None);
    // Unchanged since the last transmitted version: that version stands; otherwise the next one is
    // a Berichtigung with the tax so far in line 125.
    let letzte = gesendet.last().map(|g| {
        let w: BTreeMap<String, String> = serde_json::from_value(g.stand["werte"].clone()).unwrap_or_default();
        (g.version, w)
    });
    let (version_nr, berichtigt) = match &letzte {
        None => (1, false),
        Some((n, w)) if vergleich(w) == vergleich(&werte) => (*n, *n > 1),
        Some((n, w)) => {
            let bisher = w.get("816").and_then(|x| x.parse().ok()).unwrap_or_default();
            ergebnis = rechnen(true, bisher);
            werte = formular::werte(&def, &ergebnis, Some(w));
            (n + 1, true)
        }
    };
    let abstimmung = ust::abstimmung(&def, &ergebnis, &monate);
    let kz21: BTreeMap<String, Betrag> = monate
        .iter()
        .filter(|m| m.zeitraum.len() == 7)
        .map(|m| (m.zeitraum.clone(), m.buecher.get("21").copied().unwrap_or_default()))
        .collect();
    let zm = zm_je_quartal(ctx, &z).await?;
    let zm = if zm.is_empty() && kz21.values().all(|b| b.is_zero()) {
        vec![]
    } else {
        ust::zm_abstimmung(jahr, &kz21, &zm)
    };
    let konten = steuerkonten(ctx, &zeilen, &z).await?;
    let kz816 = ergebnis.wert("816").map_or(Betrag::ZERO, |w| w.gemeldet);
    let steuernummer: Option<String> = sqlx::query_scalar("select steuernummer from mandant")
        .fetch_one(ctx.db())
        .await?;
    let stand = json!({
        "v": 1,
        "meldungsart": MELDUNGSART,
        "formular": { "kennung": FORMULAR, "gueltig_ab": def.gueltig_ab },
        "steuernummer": steuernummer.filter(|s| !s.trim().is_empty()),
        "jahr": jahr,
        "version": version_nr,
        "berichtigung": berichtigt,
        "werte": werte,
    });
    let hash = decuma_meldung::hash(&stand);
    let f = Fakten::laden(ctx, &name(jahr), gesendet, version_nr, &hash).await?;
    let land: Option<Land> = v.am("finanzamt_land", bis);
    let kalender = decuma_mandant::fristen::kalender(ctx).await?;
    let beraten = v.am::<bool>("berater_fuer_erklaerungen", bis).unwrap_or(false);
    let frist = match regeln::version(ctx, "frist", "jahreserklaerung", bis).await {
        Ok(r) => {
            let k = land.and_then(|l| kalender.iter().find(|k| k.ab <= bis).map(|k| (k, l)));
            crate::fristen::abgabe(&r.inhalt, jahr, beraten, k).map(|x| x.0)
        }
        Err(_) => None,
    };
    Ok(Stand {
        jahr,
        z,
        zeilen,
        steuerkonten: ust::konten_probe(jahr, kz816, konten),
        def,
        ergebnis,
        werte,
        abstimmung,
        zm,
        vorauszahlungssoll: soll,
        berichtigt,
        stand,
        hash,
        f,
        frist,
        kalender,
        land,
    })
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "Erklaerung")]
pub struct Erklaerung {
    pub meldung: String,
    #[serde(rename = "year")]
    pub jahr: i32,
    /// entwurf, freigegeben, uebermittelt or berichtigung_noetig.
    #[serde(rename = "state")]
    pub zustand: String,
    pub berichtigung: bool,
    #[serde(rename = "rows")]
    pub zeilen: Vec<Formularzeile>,
    /// Line 124, line 125 and line 126 (positive: to pay, negative: refund).
    pub jahressteuer: Betrag,
    pub vorauszahlungssoll: Betrag,
    pub abschluss: Betrag,
    pub abstimmung: Abstimmung,
    /// Kennzahl 721 against the transmitted Zusammenfassenden Meldungen, per quarter.
    pub zusammenfassende_meldungen: Vec<Differenz>,
    /// Line 124 against the movement of the tax Konten.
    pub steuerkonten: Option<Differenz>,
    #[serde(rename = "checks")]
    pub pruefungen: Vec<formular::Pruefung>,
    /// Kennzahlen of the form this version does not fill, with the reason.
    pub nicht_unterstuetzt: Vec<(String, String, String)>,
    pub frist: Option<NaiveDate>,
    pub stand_hash: String,
    pub stand: Value,
    #[serde(rename = "next_step")]
    pub naechster_schritt: String,
    /// Every transmitted version, oldest first.
    #[serde(rename = "transmitted")]
    pub uebermittelt: Vec<crate::jahr_meldung::Abgegeben>,
}

fn ausgabe(s: &Stand, sp: Sprache) -> Erklaerung {
    let zeilen = s
        .def
        .felder
        .iter()
        .filter(|f| s.werte.contains_key(&f.schluessel))
        .map(|f| Formularzeile {
            zeile: f.zeile,
            kennzahl: f.kennzahl.clone(),
            feld: f.schluessel.clone(),
            bezeichnung: f.bezeichnung.clone(),
            wert: s.werte[&f.schluessel].clone(),
            buchungen: {
                let mut b: Vec<Uuid> = s
                    .ergebnis
                    .wert(&f.schluessel)
                    .map(|w| w.beitraege.iter().map(|(i, _)| s.zeilen[*i].buchung_id).collect())
                    .unwrap_or_default();
                b.sort();
                b.dedup();
                b
            },
        })
        .collect();
    let zustand = s.zustand();
    let offen = &s.abstimmung.offen;
    let naechster_schritt = match zustand {
        "uebermittelt" => tx(
            sp,
            "Nothing to do; the return is transmitted.",
            "Nichts zu tun; die Erklärung ist übermittelt.",
        ),
        "freigegeben" => tx(
            sp,
            "Enter it in Mein ELSTER with the input sheet and record the Transferticket.",
            "Mit dem Eingabeblatt in Mein ELSTER eintragen und das Transferticket festhalten",
        ),
        _ if !offen.is_empty() => tx(
            sp,
            format!(
                "Transmit the Voranmeldungen {} or record them as filed elsewhere.",
                offen.join(", ")
            ),
            format!(
                "Voranmeldungen {} übermitteln oder als extern abgegeben vermerken",
                offen.join(", ")
            ),
        ),
        _ => tx(
            sp,
            "Check the Abstimmung and release.",
            "Abstimmung prüfen und freigeben",
        ),
    };
    Erklaerung {
        meldung: name(s.jahr),
        jahr: s.jahr,
        zustand: zustand.into(),
        berichtigung: s.berichtigt,
        zeilen,
        jahressteuer: s.wert("816"),
        vorauszahlungssoll: s.wert("z125"),
        abschluss: s.wert("820"),
        abstimmung: s.abstimmung.clone(),
        zusammenfassende_meldungen: s.zm.clone(),
        steuerkonten: s.steuerkonten.clone(),
        pruefungen: s.ergebnis.pruefungen.clone(),
        nicht_unterstuetzt: s
            .def
            .nicht_unterstuetzt()
            .iter()
            .map(|k| {
                (
                    k.kennzahl.clone(),
                    k.zeilen.clone(),
                    k.grund.clone().unwrap_or_default(),
                )
            })
            .collect(),
        frist: s.frist,
        stand_hash: hex::encode(&s.hash),
        stand: s.stand.clone(),
        naechster_schritt,
        uebermittelt: crate::jahr_meldung::abgegeben(&s.f.gesendet),
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[schemars(rename = "ErklaerungJahrPayload")]
#[serde(deny_unknown_fields)]
pub struct JahrPayload {
    #[serde(rename = "year")]
    pub jahr: i32,
}

pub struct Lesen;

impl Command for Lesen {
    const NAME: &'static str = "umsatzsteuererklaerung.get";
    const DESCRIPTION: &'static str = "The Umsatzsteuererklärung of a calendar year from the Buchungen of the year: every line of the form with the Buchungen behind it, the Vorauszahlungssoll from the Voranmeldungen as transmitted plus the Sondervorauszahlung, the final payment or refund, the Abstimmung against each transmitted Voranmeldung, the Zusammenfassenden Meldungen and the tax Konten (named, never balanced), the Frist, the state and the hash to release.";
    const KIND: Kind = Kind::Query;
    type Payload = JahrPayload;
    type Output = Erklaerung;
    async fn handle(p: JahrPayload, ctx: &mut Ctx) -> Result<Erklaerung, Error> {
        let s = stand(ctx, p.jahr).await?;
        Ok(ausgabe(&s, ctx.sprache))
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[schemars(rename = "ErklaerungFreigebenPayload")]
#[serde(deny_unknown_fields)]
pub struct FreigebenPayload {
    #[serde(rename = "year")]
    pub jahr: i32,
    /// `stand_hash` of the return the person saw.
    pub hash: String,
    /// "Ich habe die Werte geprüft".
    #[serde(rename = "checked")]
    pub geprueft: bool,
    /// The person saw that Voranmeldungen differ from the books and releases the yearly values.
    #[serde(default)]
    pub abweichungen_bestaetigt: bool,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "ErklaerungFreigegeben")]
pub struct Freigegeben {
    #[serde(rename = "release_id")]
    pub freigabe_id: Uuid,
    pub meldung: String,
    pub hash: String,
}

fn schon_uebermittelt() -> Error {
    conflict(
        "this Umsatzsteuererklärung is transmitted and locked",
        "Diese Umsatzsteuererklärung ist übermittelt und gesperrt.",
        "A change in the books makes a berichtigte Erklärung (Kennzahl 110).",
        "Eine Änderung in den Büchern ergibt eine berichtigte Erklärung.",
    )
}

pub struct Freigeben;

impl Command for Freigeben {
    const NAME: &'static str = "umsatzsteuererklaerung.release";
    const DESCRIPTION: &'static str = "Gives the Freigabe for exactly the Umsatzsteuererklärung the person saw (its hash): a human of the Mandant with the second factor; never an API-Schlüssel, a Regel or the Agent. Refused while a Voranmeldung of the year is neither transmitted nor recorded as filed elsewhere, while the Zusammenfassenden Meldungen differ, and while a check of the form is open; a Voranmeldung that differs from the books needs abweichungen_bestaetigt.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::Filing);
    const HUMAN_INHABER_ONLY: bool = true;
    const ZWEITER_FAKTOR: bool = true;
    const FREIGABE_ORT: Option<&'static str> = Some("#/steuern/meldungen");
    type Payload = FreigebenPayload;
    type Output = Freigegeben;
    async fn handle(p: FreigebenPayload, ctx: &mut Ctx) -> Result<Freigegeben, Error> {
        let s = stand(ctx, p.jahr).await?;
        if s.zustand() == "uebermittelt" {
            return Err(schon_uebermittelt());
        }
        let sp = ctx.sprache;
        if !s.abstimmung.offen.is_empty() {
            let m = s.abstimmung.offen.join(", ");
            return Err(conflict(
                format!("the Voranmeldungen {m} are neither transmitted nor recorded as filed elsewhere"),
                format!("Die Voranmeldungen {m} sind weder übermittelt noch als extern abgegeben vermerkt."),
                "Transmit the Voranmeldung or record it as filed elsewhere.",
                "Voranmeldung übermitteln oder als extern abgegeben vermerken",
            ));
        }
        if let Some(d) = s.zm.first() {
            return Err(conflict(
                format!(
                    "Kennzahl 721 differs from the Zusammenfassenden Meldungen in {} by {}",
                    d.zeitraum,
                    sp.eur(d.differenz)
                ),
                format!(
                    "Kennzahl 721 weicht im Zeitraum {} um {} von den Zusammenfassenden Meldungen ab.",
                    d.zeitraum,
                    Sprache::De.eur(d.differenz)
                ),
                "Correct the Zusammenfassende Meldung or the Buchungen; nothing is balanced.",
                "Zusammenfassende Meldung oder Buchungen berichtigen; ausgeglichen wird nichts",
            ));
        }
        if let Some(x) = s.ergebnis.pruefungen.iter().find(|x| !x.ok) {
            return Err(conflict(
                x.text.clone(),
                x.text.clone(),
                "Resolve the check first.",
                "Zuerst die Prüfung klären",
            ));
        }
        if p.hash != hex::encode(&s.hash) {
            return Err(angaben::hash_geaendert());
        }
        if !p.geprueft {
            return Err(validation(
                "confirm that you checked the values (geprueft: true)",
                "Bestätige, dass du die Werte geprüft hast.",
            ));
        }
        if !s.abstimmung.differenzen.is_empty() {
            if !p.abweichungen_bestaetigt {
                let d = &s.abstimmung.differenzen[0];
                return Err(conflict(
                    format!(
                        "the Voranmeldung {} differs from the books in field {} by {}; confirm with abweichungen_bestaetigt",
                        d.zeitraum,
                        d.feld,
                        sp.eur(d.differenz)
                    ),
                    format!(
                        "Die Voranmeldung {} weicht im Feld {} um {} von den Büchern ab. Bestätige, dass du das gesehen hast.",
                        d.zeitraum,
                        d.feld,
                        Sprache::De.eur(d.differenz)
                    ),
                    "A berichtigte Voranmeldung is the recommended step; whether both are needed depends on the case.",
                    "Empfohlen ist die berichtigte Voranmeldung; ob beides nötig ist, hängt von deinem Fall ab",
                ));
            }
            for d in &s.abstimmung.differenzen {
                ctx.warn(
                    "voranmeldung_differs",
                    &format!(
                        "Voranmeldung {}, field {}: {}",
                        d.zeitraum,
                        d.feld,
                        Sprache::En.eur(d.differenz)
                    ),
                    &format!(
                        "Voranmeldung {}, Feld {}: {}",
                        d.zeitraum,
                        d.feld,
                        Sprache::De.eur(d.differenz)
                    ),
                );
            }
        }
        if s.frist.is_some_and(|f| ctx.heute() > f) {
            ctx.warn(
                "frist_expired",
                "The Frist of this return has passed.",
                "Die Frist dieser Erklärung ist abgelaufen.",
            );
        }
        let id = angaben::freigabe_speichern(
            ctx,
            angaben::NeueFreigabe {
                meldung: &name(s.jahr),
                version: s.f.version,
                hash: &s.hash,
                stand: &s.stand,
                werte: json!(s.werte),
                formular: FORMULAR,
                formular_ab: s.def.gueltig_ab,
                stammdaten: json!({ "vorauszahlungssoll": s.vorauszahlungssoll }),
            },
        )
        .await?;
        Ok(Freigegeben {
            freigabe_id: id,
            meldung: name(s.jahr),
            hash: p.hash,
        })
    }
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "ErklaerungBegonnen")]
pub struct Begonnen {
    pub uebermittlung_id: Uuid,
    /// What to enter in the portal, in the order of the form: (Zeile, Kennzahl, Wert).
    pub eingabeblatt: Vec<(u32, String, String)>,
}

pub struct Uebermitteln;

impl Command for Uebermitteln {
    const NAME: &'static str = "umsatzsteuererklaerung.transmit";
    const DESCRIPTION: &'static str = "Starts the Übermittlung of the released Umsatzsteuererklärung by hand in Mein ELSTER: returns the input sheet in the order of the form; it waits for the Transferticket.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::Filing);
    type Payload = JahrPayload;
    type Output = Begonnen;
    async fn handle(p: JahrPayload, ctx: &mut Ctx) -> Result<Begonnen, Error> {
        let s = stand(ctx, p.jahr).await?;
        if s.f.bereits_uebermittelt() {
            return Err(schon_uebermittelt());
        }
        let f = s.f.gueltige(&s.hash).ok_or_else(angaben::keine_gueltige)?;
        let blatt: Vec<(u32, String, String)> = s
            .def
            .felder
            .iter()
            .filter(|x| x.kennzahl.is_some() || x.schluessel == "z125")
            .filter_map(|x| {
                Some((
                    x.zeile,
                    x.kennzahl.clone().unwrap_or_default(),
                    s.werte.get(&x.schluessel)?.clone(),
                ))
            })
            .collect();
        let id = angaben::uebermittlung_beginnen(
            ctx,
            angaben::Beginn {
                meldung: &name(s.jahr),
                meldungsart: MELDUNGSART,
                von: s.z.von,
                bis: s.z.bis,
                version: s.f.version,
                freigabe_id: Some(f.id),
                weg: "von_hand",
                hash: &s.hash,
                stand: &s.stand,
                stammdaten: &f.stammdaten,
                protokoll: Some(json!(blatt)),
            },
        )
        .await?;
        Ok(Begonnen {
            uebermittlung_id: id,
            eingabeblatt: blatt,
        })
    }
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "ErklaerungVermerkt")]
pub struct Vermerkt {
    pub meldung: String,
    #[serde(rename = "transmitted_on")]
    pub uebermittelt_am: NaiveDate,
    /// Line 126: positive to pay, negative a refund.
    pub abschluss: Betrag,
    /// Due one month after the return reached the Finanzamt (§ 18 Abs. 4 UStG); none for a refund
    /// and for a berichtigte Erklärung (the notice of the Finanzamt counts).
    #[serde(rename = "due")]
    pub faellig: Option<NaiveDate>,
    #[serde(rename = "notice")]
    pub hinweis: String,
}

fn wirkung(s: &Stand, am: NaiveDate, sp: Sprache) -> Vermerkt {
    let abschluss = s.wert("820");
    let faellig = (abschluss > Betrag::ZERO)
        .then(|| ust::faellig(am, s.berichtigt, s.kalender()))
        .flatten();
    let hinweis = if abschluss > Betrag::ZERO && s.berichtigt {
        tx(
            sp,
            format!(
                "{} to pay; the date in the notice of the Finanzamt counts.",
                sp.eur(abschluss)
            ),
            format!(
                "{} zu zahlen; es gilt das Datum im Bescheid des Finanzamts.",
                sp.eur(abschluss)
            ),
        )
    } else if abschluss > Betrag::ZERO {
        tx(
            sp,
            format!(
                "{} to pay by {}.",
                sp.eur(abschluss),
                faellig.map_or_else(String::new, |d| sp.tag(d))
            ),
            format!(
                "{} bis {} zahlen.",
                sp.eur(abschluss),
                faellig.map_or_else(String::new, |d| sp.tag(d))
            ),
        )
    } else if abschluss < Betrag::ZERO {
        tx(
            sp,
            format!(
                "Refund of {}: it is paid once the Finanzamt consents (§ 168 AO).",
                sp.eur(-abschluss)
            ),
            format!(
                "Erstattung von {}: Sie wird ausgezahlt, sobald das Finanzamt zustimmt (§ 168 AO).",
                sp.eur(-abschluss)
            ),
        )
    } else {
        tx(sp, "Nothing to pay.", "Nichts zu zahlen.")
    };
    Vermerkt {
        meldung: name(s.jahr),
        uebermittelt_am: am,
        abschluss,
        faellig,
        hinweis,
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[schemars(rename = "ErklaerungVermerkenPayload")]
#[serde(deny_unknown_fields)]
pub struct VermerkenPayload {
    #[serde(rename = "year")]
    pub jahr: i32,
    pub transferticket: String,
}

pub struct Vermerken;

impl Command for Vermerken {
    const NAME: &'static str = "umsatzsteuererklaerung.mark_as_transmitted";
    const DESCRIPTION: &'static str = "Records the Transferticket of the Umsatzsteuererklärung typed into Mein ELSTER: the return is transmitted and locked; returns the final payment with its due date or the refund pending consent.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::Filing);
    type Payload = VermerkenPayload;
    type Output = Vermerkt;
    async fn handle(p: VermerkenPayload, ctx: &mut Ctx) -> Result<Vermerkt, Error> {
        let ticket = angaben::transferticket(&p.transferticket)?;
        let s = stand(ctx, p.jahr).await?;
        if s.f.bereits_uebermittelt() {
            return Err(schon_uebermittelt());
        }
        let f = s.f.freigabe.as_ref().ok_or_else(angaben::nicht_freigegeben)?;
        if s.f.gueltige(&s.hash).is_none() {
            return Err(angaben::verfallen());
        }
        let u = angaben::begonnene(ctx, f.id)
            .await?
            .ok_or_else(angaben::nicht_begonnen)?;
        let heute = ctx.heute();
        angaben::angenommen(ctx, u, &name(s.jahr), s.f.version, &ticket, heute).await?;
        Ok(wirkung(&s, heute, ctx.sprache))
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[schemars(rename = "ErklaerungExternPayload")]
#[serde(deny_unknown_fields)]
pub struct ExternPayload {
    #[serde(rename = "year")]
    pub jahr: i32,
    #[serde(rename = "transmitted_on")]
    pub uebermittelt_am: NaiveDate,
    pub transferticket: String,
    /// The values as filed, by field of the form (a year without rule data); default
    /// the values computed now.
    #[serde(default)]
    pub werte: Option<BTreeMap<String, String>>,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "ErklaerungExternErfasst")]
pub struct ExternErfasst {
    pub meldung: String,
    #[serde(rename = "transmitted_on")]
    pub uebermittelt_am: NaiveDate,
    pub version: i32,
}

/// The values of a return filed elsewhere stand by Kennzahl, never by line: the lines of the form
/// differ between years while the Kennzahlen stay (USt 2 A 2025: 816 in line 118 and 820 in line
/// 120, 2026: lines 124 and 126; kb jahresabschluss/umsatzsteuererklaerung-jahr.md, "Vordruck USt
/// 2 A 2025 (Vorjahr)", catalog ja-ust-015).
pub fn extern_werte_pruefen(w: &BTreeMap<String, String>) -> Result<(), Error> {
    let zeilen: Vec<&str> = w
        .keys()
        .filter(|k| k.len() != 3 || !k.bytes().all(|b| b.is_ascii_digit()))
        .map(String::as_str)
        .collect();
    if zeilen.is_empty() {
        return Ok(());
    }
    Err(validation(
        format!("werte {} are no Kennzahlen: give the values by Kennzahl (816, 820), not by line; the lines of the form differ between years", zeilen.join(", ")),
        format!("Die Werte {} sind keine Kennzahlen: Gib die Werte nach Kennzahl an (816, 820), nicht nach Zeile; die Zeilen des Vordrucks unterscheiden sich zwischen den Jahren.", zeilen.join(", ")),
    )
    .next("Take the Kennzahl printed next to the value on the filed return, for example 816 and 820.")
    .next_de("Nimm die Kennzahl, die auf der abgegebenen Erklärung neben dem Wert steht, zum Beispiel 816 und 820."))
}

pub struct ExternErfassen;

impl Command for ExternErfassen {
    const NAME: &'static str = "umsatzsteuererklaerung.record_external";
    const DESCRIPTION: &'static str = "Records an Umsatzsteuererklärung filed outside the product (extern abgegeben): day, Transferticket and, for a year without rule data, the values as filed. Locks it as transmitted; nothing is recomputed for such a year.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::Filing);
    type Payload = ExternPayload;
    type Output = ExternErfasst;
    async fn handle(p: ExternPayload, ctx: &mut Ctx) -> Result<ExternErfasst, Error> {
        let ticket = angaben::transferticket(&p.transferticket)?;
        if p.uebermittelt_am > ctx.heute() {
            return Err(validation(
                format!("uebermittelt_am {} lies in the future", p.uebermittelt_am),
                format!("Das Datum {} liegt in der Zukunft.", Sprache::De.tag(p.uebermittelt_am)),
            ));
        }
        let meldung = name(p.jahr);
        let (werte, version) = match &p.werte {
            Some(w) => {
                extern_werte_pruefen(w)?;
                let g = angaben::gesendet(ctx, &meldung).await?;
                (w.clone(), g.last().map_or(1, |g| g.version + 1))
            }
            None => {
                let s = stand(ctx, p.jahr).await?;
                if s.f.bereits_uebermittelt() {
                    return Err(schon_uebermittelt());
                }
                (s.werte.clone(), s.f.version)
            }
        };
        let (von, bis) = (
            NaiveDate::from_ymd_opt(p.jahr, 1, 1)
                .ok_or_else(|| validation("no such year", "Dieses Jahr gibt es nicht."))?,
            NaiveDate::from_ymd_opt(p.jahr, 12, 31)
                .ok_or_else(|| validation("no such year", "Dieses Jahr gibt es nicht."))?,
        );
        let stand = json!({ "v": 1, "meldungsart": MELDUNGSART, "jahr": p.jahr, "version": version, "werte": werte });
        let hash = decuma_meldung::hash(&stand);
        let id = angaben::uebermittlung_beginnen(
            ctx,
            angaben::Beginn {
                meldung: &meldung,
                meldungsart: MELDUNGSART,
                von,
                bis,
                version,
                freigabe_id: None,
                weg: "extern",
                hash: &hash,
                stand: &stand,
                stammdaten: &json!({}),
                protokoll: None,
            },
        )
        .await?;
        angaben::angenommen(ctx, id, &meldung, version, &ticket, p.uebermittelt_am).await?;
        Ok(ExternErfasst {
            meldung,
            uebermittelt_am: p.uebermittelt_am,
            version,
        })
    }
}
