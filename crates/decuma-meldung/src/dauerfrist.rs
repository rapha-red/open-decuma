//! The Antrag auf Dauerfristverlängerung and the Anmeldung der Sondervorauszahlung as a Meldung of
//! its own (Verwaltung 1, #134; domain model I-12): computed from the recorded Voranmeldungen of
//! the previous year or the person's estimate (§ 47 UStDV), released by a human of the Mandant
//! with the second factor for exactly its hash, filed by hand in Mein ELSTER, locked after the
//! Übermittlung, or recorded as filed elsewhere. Only that record sets the master data
//! "Dauerfristverlängerung gilt" and stores Kennzahl 38, which Kennzahl 39 deducts once.
//! It is not an Einreichung: the row "Einreichung" of the Freigaberichtlinie never covers it.
//! kb umsatzsteuer/dauerfristverlaengerung.md.

use chrono::{Datelike, NaiveDate};
use decuma_commands::{Code, Command, Ctx, Error, Freigabeklasse, Kind, Sprache};
use decuma_core::{Betrag, Uuid};
use decuma_mandant::fristen::{self, Land, Zeitraum};
use decuma_mandant::mandant::Voranmeldungszeitraum;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::angaben::{self, Fakten};
use crate::formular::{self, Svz, SvzGrundlage};
use crate::{Verlauf, conflict, internal, tx, validation};

pub const MELDUNGSART: &str = "dauerfristverlaengerung";

/// Started months of a previous year that began on `beginn` count fully (§ 47 Abs. 2 Satz 2 UStDV).
pub fn angefangene_monate(beginn: NaiveDate) -> u32 {
    13 - beginn.month()
}

/// The months of the current year with an expected Vorauszahlung (§ 47 Abs. 3 UStDV with the
/// Anleitung USt 5 E 2026). Whether a started first month counts fully is not stated: the person
/// gives the number then.
pub fn monate_mit_vorauszahlung(beginn: NaiveDate, monate: Option<u32>) -> Result<u32, Error> {
    match (beginn.day(), monate) {
        (_, Some(m)) if (1..=12).contains(&m) => Ok(m),
        (_, Some(_)) => Err(validation("monate is 1 to 12", "Die Zahl der Monate liegt zwischen 1 und 12.")),
        (1, None) => Ok(13 - beginn.month()),
        (_, None) => Err(Error::new(
            Code::Conflict,
            "the activity began during a month: say for how many months of the year you expect a Vorauszahlung",
        )
        .de("Die Tätigkeit begann im Lauf eines Monats: Gib an, für wie viele Monate des Jahres du eine Vorauszahlung erwartest.")
        .next("Repeat with monate (1 to 12).")
        .next_de("Mit der Zahl der Monate wiederholen")),
    }
}

/// Only a monthly filer anmeldet a Sondervorauszahlung (§ 47 Abs. 1 Satz 1 UStDV); a quarterly
/// filer files the Antrag without one (Vordruck USt 1 H 2026).
pub fn mit_sondervorauszahlung(monatlich: bool) -> bool {
    monatlich
}

/// A Sondervorauszahlung lowered for one-time turnover of the previous year is set by the
/// Finanzamt in the single case (Abschnitt 18.4 Abs. 4 UStAE); the product never computes one.
pub fn herabsetzung(gewuenscht: Option<Betrag>) -> Result<(), Error> {
    match gewuenscht {
        None => Ok(()),
        Some(_) => Err(Error::new(
            Code::Conflict,
            "a lower Sondervorauszahlung for one-time turnover depends on your case; the Finanzamt sets it",
        )
        .de("Eine niedrigere Sondervorauszahlung wegen einmaliger Umsätze hängt von deinem Fall ab; sie setzt das Finanzamt fest.")
        .next("File the computed amount, or clarify the lowering with the Finanzamt and record the amount it sets with sondervorauszahlung.record.")
        .next_de("Den berechneten Betrag anmelden oder die Herabsetzung mit dem Finanzamt klären und den festgesetzten Betrag erfassen")),
    }
}

/// The first period an Antrag filed on `am` can apply to: the first whose regular due day is not
/// passed, the due day itself included (§ 48 Abs. 1 Satz 1 UStDV). `faellig`: each period with
/// its unextended due day, in order.
pub fn erster_zeitraum(faellig: &[(Zeitraum, NaiveDate)], am: NaiveDate) -> Option<(Zeitraum, NaiveDate)> {
    faellig.iter().find(|(_, bis)| *bis >= am).copied()
}

/// The day the Sondervorauszahlung is due: with an Antrag for the first period of the year the
/// 10. Februar of § 48 Abs. 2 UStDV (the unextended due day of January). For an Antrag during the
/// year it is due "gleichzeitig" with the Antrag (§ 48 Abs. 1 Satz 5); which calendar day that is
/// no source states, so none is named.
pub fn svz_faellig(erste_des_jahres: bool, bis: NaiveDate) -> Option<NaiveDate> {
    erste_des_jahres.then_some(bis)
}

/// The base of Kennzahl 38 for an activity begun in the year of the Antrag: only the person's
/// estimate (§ 47 Abs. 3 UStDV), never the months filed so far.
pub fn im_gruendungsjahr(beginn: NaiveDate, e: &Eingaben) -> Result<SvzGrundlage, Error> {
    Ok(SvzGrundlage::LaufendesJahr {
        erwartet: e.erwartete_vorauszahlungen.ok_or_else(|| {
            Error::new(
                Code::Conflict,
                "the activity began this year: the Sondervorauszahlung rests on the Vorauszahlungen you expect for it",
            )
            .de("Die Tätigkeit begann in diesem Jahr: Die Sondervorauszahlung richtet sich nach den Vorauszahlungen, die du für das Jahr erwartest. Das hängt von deinem Fall ab.")
            .next("Repeat with eingaben.erwartete_vorauszahlungen.")
            .next_de("Erwartete Vorauszahlungen des Jahres angeben")
        })?,
        monate: monate_mit_vorauszahlung(beginn, e.monate)?,
    })
}

fn name(jahr: i32) -> String {
    format!("dfv-{jahr}")
}

/// What the person enters for a Meldung that cannot come from the books.
#[derive(Clone, Default, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Eingaben {
    /// The expected Vorauszahlungen of the year, when the activity begins in it (§ 47 Abs. 3 UStDV).
    #[serde(default)]
    pub erwartete_vorauszahlungen: Option<Betrag>,
    /// Months with an expected Vorauszahlung, when the activity began during a month.
    #[serde(default)]
    #[serde(rename = "months")]
    pub monate: Option<u32>,
    /// A lower amount for one-time turnover of the previous year: refused, the Finanzamt decides.
    #[serde(default)]
    pub herabsetzung_auf: Option<Betrag>,
    /// First day of the first Voranmeldungszeitraum it applies to. Default: the first period of
    /// the year whose regular due day has not passed (§ 48 Abs. 1 Satz 1 UStDV).
    #[serde(default)]
    pub ab: Option<NaiveDate>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[schemars(rename = "DauerfristJahrPayload")]
#[serde(deny_unknown_fields)]
pub struct JahrPayload {
    #[serde(rename = "year")]
    pub jahr: i32,
    #[serde(default)]
    pub eingaben: Eingaben,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Dfv {
    pub meldung: String,
    #[serde(rename = "year")]
    pub jahr: i32,
    /// monatlich (with Kennzahl 38) or vierteljaehrlich (the Antrag alone).
    #[serde(rename = "kind")]
    pub art: String,
    /// First day of the first Voranmeldungszeitraum it applies to.
    #[serde(rename = "valid_from")]
    pub gilt_ab: NaiveDate,
    /// Last day of the Antrag and of the payment: the unextended due day of that Voranmeldung
    /// (§ 48 Abs. 1 and 2 UStDV).
    pub bis: NaiveDate,
    /// The Dauerfristverlängerung already holds: this is the yearly Anmeldung of the
    /// Sondervorauszahlung (monthly filer) or nothing to file (quarterly filer).
    pub laeuft_schon: bool,
    pub sondervorauszahlung: Option<Svz>,
    /// entwurf, freigegeben, uebermittelt or nicht_noetig.
    #[serde(rename = "state")]
    pub zustand: String,
    pub stand_hash: String,
    pub stand: Value,
    /// For an estimate: the explanation of the computation for the Finanzamt ("Sonstige Nachricht").
    pub erlaeuterung: Option<String>,
    #[serde(rename = "next_step")]
    pub naechster_schritt: String,
}

struct Stand {
    jahr: i32,
    zeitraum: Zeitraum,
    monatlich: bool,
    bis: NaiveDate,
    laeuft_schon: bool,
    /// The first period not yet due, when the chosen one is (its Bezeichnung and first day).
    naechster: Option<(String, NaiveDate)>,
    svz: Option<Svz>,
    stand: Value,
    hash: Vec<u8>,
    f: Fakten,
    eingaben: Eingaben,
}

impl Stand {
    fn meldung(&self) -> String {
        name(self.jahr)
    }
    fn zustand(&self) -> &'static str {
        if self.f.bereits_uebermittelt() {
            "uebermittelt"
        } else if self.laeuft_schon && !self.monatlich {
            "nicht_noetig"
        } else if self.f.gueltige(&self.hash).is_some() {
            "freigegeben"
        } else {
            "entwurf"
        }
    }
}

async fn stand(ctx: &mut Ctx, jahr: i32, eingaben: Eingaben) -> Result<Stand, Error> {
    herabsetzung(eingaben.herabsetzung_auf)?;
    let v = Verlauf::laden(ctx).await?;
    let jan =
        NaiveDate::from_ymd_opt(jahr, 1, 1).ok_or_else(|| validation("no such year", "Dieses Jahr gibt es nicht."))?;
    let perioden = crate::zeitraeume(&v, jahr);
    if perioden.is_empty() {
        return Err(validation(
            format!("no Voranmeldungszeitraum is set for {jahr}"),
            format!("Für {jahr} ist kein Voranmeldungszeitraum eingetragen."),
        )
        .next("Set it in Steuern > Einstellungen.")
        .next_de("Voranmeldungszeitraum unter Steuern > Einstellungen eintragen"));
    }
    let land: Option<Land> = v.am("finanzamt_land", jan);
    // The regular (unextended) due day of each period: the Antrag must be filed by it.
    let heute = ctx.heute();
    let mut faellig = vec![];
    for z in perioden.iter().chain(crate::zeitraeume(&v, jahr + 1).iter()) {
        let bis = fristen::frist_mit_land(ctx, crate::MELDUNGSART, *z, land)
            .await?
            .abgabe_bis;
        faellig.push((*z, bis));
    }
    let offen = erster_zeitraum(&faellig, heute);
    let laeuft_schon = jan
        .pred_opt()
        .and_then(|d| v.am::<bool>("dauerfristverlaengerung", d))
        .unwrap_or(false);
    let (zeitraum, bis) = match eingaben.ab {
        Some(ab) => *faellig
            .iter()
            .find(|(z, _)| z.von == ab && z.von.year() == jahr)
            .ok_or_else(|| {
                validation(
                    "ab is the first day of a Voranmeldungszeitraum of the year",
                    "„ab“ ist der erste Tag eines Voranmeldungszeitraums dieses Jahres.",
                )
            })?,
        None if laeuft_schon => faellig[0],
        None => offen.filter(|(z, _)| z.von.year() == jahr).unwrap_or(faellig[0]),
    };
    let naechster = offen
        .filter(|_| !laeuft_schon && heute > bis)
        .map(|(z, _)| (crate::bezeichnung(&z, ctx.sprache), z.von));
    let monatlich = match v.vaz(zeitraum.von) {
        Some(Voranmeldungszeitraum::Monat) => true,
        Some(Voranmeldungszeitraum::Quartal) => false,
        _ => {
            return Err(validation(
                "a Dauerfristverlängerung applies to Voranmeldungen; this year has none",
                "Eine Dauerfristverlängerung gilt für Voranmeldungen; in diesem Jahr gibt es keine.",
            ));
        }
    };
    let meldung = name(jahr);
    let gesendet = angaben::gesendet(ctx, &meldung).await?;
    // A transmitted Meldung keeps what it transmitted; nothing is computed again.
    let gesendetes_kz38 = gesendet
        .last()
        .and_then(|g| g.stand["werte"]["38"].as_str().and_then(|x| x.parse::<Betrag>().ok()));
    let svz = if let Some(kz38) = gesendetes_kz38 {
        Some(Svz {
            kz38,
            bemessungsgrundlage: None,
            monate: None,
            durchschnitt_je_monat: None,
            schaetzung: false,
        })
    } else if !gesendet.is_empty() || !mit_sondervorauszahlung(monatlich) {
        None
    } else {
        let (_, d) = match crate::definition(ctx, jan.pred_opt().unwrap_or(jan)).await {
            Ok(x) => x,
            Err(_) => crate::definition(ctx, jan).await?,
        };
        let beginn = decuma_buchhaltung::taetigkeit_beginn(ctx).await?;
        let g = match beginn {
            Some(b) if b.year() == jahr => im_gruendungsjahr(b, &eingaben)?,
            Some(b) if b.year() == jahr - 1 && b > NaiveDate::from_ymd_opt(jahr - 1, 1, 1).unwrap_or(b) => {
                SvzGrundlage::TeilDesVorjahres {
                    summe: crate::befehle::vorjahr_summe(ctx, &v, jahr - 1)
                        .await
                        .map_err(|e| vorjahr_fehlt(e, jahr - 1))?,
                    monate: angefangene_monate(b),
                }
            }
            _ => SvzGrundlage::Vorjahr(
                crate::befehle::vorjahr_summe(ctx, &v, jahr - 1)
                    .await
                    .map_err(|e| vorjahr_fehlt(e, jahr - 1))?,
            ),
        };
        Some(formular::sondervorauszahlung_aus(&d, g))
    };
    let steuernummer: Option<String> = sqlx::query_scalar("select steuernummer from mandant")
        .fetch_one(ctx.db())
        .await?;
    let werte = match &svz {
        Some(s) => json!({ "38": s.kz38.to_string() }),
        None => json!({}),
    };
    let stand = json!({
        "v": 1,
        "meldungsart": MELDUNGSART,
        "formular": if monatlich { "Dauerfristverlängerung/Sondervorauszahlung (monatlich)" } else { "Dauerfristverlängerung (vierteljährlich)" },
        "steuernummer": steuernummer.filter(|s| !s.trim().is_empty()),
        "jahr": jahr,
        "gilt_ab": zeitraum.von,
        "werte": werte,
        "eingaben": &eingaben,
    });
    let hash = crate::hash(&stand);
    let version = if gesendet.is_empty() {
        1
    } else {
        gesendet.last().map_or(1, |g| g.version)
    };
    let f = Fakten::laden(ctx, &meldung, gesendet, version, &hash).await?;
    Ok(Stand {
        jahr,
        zeitraum,
        monatlich,
        bis,
        laeuft_schon,
        naechster,
        svz,
        stand,
        hash,
        f,
        eingaben,
    })
}

fn erlaeuterung(s: &Stand, sp: Sprache) -> Option<String> {
    let svz = s.svz.as_ref().filter(|x| x.schaetzung)?;
    let m = svz.monate.unwrap_or(12);
    let erwartet = s.eingaben.erwartete_vorauszahlungen.unwrap_or_default();
    Some(tx(
        sp,
        format!(
            "Sondervorauszahlung {}: the activity began in {}. Expected Vorauszahlungen of the year {} over {m} months, on average {} a month (§ 47 Abs. 3 UStDV). Kennzahl 38: {}.",
            s.jahr,
            s.jahr,
            sp.eur(erwartet),
            sp.eur(svz.durchschnitt_je_monat.unwrap_or_default()),
            svz.kz38
        ),
        format!(
            "Sondervorauszahlung {}: Die Tätigkeit begann {}. Erwartete Vorauszahlungen des Jahres {} für {m} Monate, durchschnittlich {} je Monat (§ 47 Abs. 3 UStDV). Kennzahl 38: {}.",
            s.jahr,
            s.jahr,
            sp.eur(erwartet),
            sp.eur(svz.durchschnitt_je_monat.unwrap_or_default()),
            svz.kz38
        ),
    ))
}

fn ausgabe(s: &Stand, sp: Sprache) -> Dfv {
    let zustand = s.zustand();
    let tag = s.bis.format("%d.%m.%Y");
    let naechster_schritt = match zustand {
        "uebermittelt" => tx(
            sp,
            "Nothing to do; the Dauerfristverlängerung holds.",
            "Nichts zu tun; die Dauerfristverlängerung gilt.",
        ),
        "nicht_noetig" => tx(
            sp,
            "The Dauerfristverlängerung holds; a quarterly filer files nothing each year.",
            "Die Dauerfristverlängerung gilt; wer vierteljährlich anmeldet, gibt jährlich nichts ab.",
        ),
        "freigegeben" => tx(
            sp,
            format!("Enter it in Mein ELSTER by {tag} and record the Transferticket."),
            format!("Bis {tag} in Mein ELSTER eintragen und das Transferticket festhalten"),
        ),
        _ => tx(
            sp,
            format!("Check and release by {tag}."),
            format!("Bis {tag} prüfen und freigeben"),
        ),
    };
    Dfv {
        meldung: s.meldung(),
        jahr: s.jahr,
        art: if s.monatlich { "monatlich" } else { "vierteljaehrlich" }.into(),
        gilt_ab: s.zeitraum.von,
        bis: s.bis,
        laeuft_schon: s.laeuft_schon,
        sondervorauszahlung: s.svz.clone(),
        zustand: zustand.into(),
        stand_hash: hex::encode(&s.hash),
        stand: s.stand.clone(),
        erlaeuterung: erlaeuterung(s, sp),
        naechster_schritt,
    }
}

/// The Antrag for a period whose regular due day has passed is late for that period (§ 48 Abs. 1
/// Satz 1 UStDV): it holds from the first period not yet due.
fn zu_spaet(s: &Stand, heute: NaiveDate) -> Result<(), Error> {
    if s.laeuft_schon || heute <= s.bis {
        return Ok(());
    }
    let von = s.zeitraum.von.format("%d.%m.%Y");
    let e = Error::new(
        Code::Conflict,
        format!(
            "the Antrag for the period from {} had to be filed by {}",
            s.zeitraum.von, s.bis
        ),
    )
    .de(format!(
        "Der Antrag für den Zeitraum ab {von} war bis {} zu stellen.",
        s.bis.format("%d.%m.%Y")
    ));
    Err(match &s.naechster {
        Some((name, ab)) => e
            .next(format!(
                "It applies from {name}: repeat with eingaben.ab {ab} (jahr {}).",
                ab.year()
            ))
            .next_de(format!("gilt ab dem Zeitraum {name}")),
        None => e
            .next("No later period is set yet.")
            .next_de("Noch kein späterer Zeitraum eingetragen"),
    })
}

fn nicht_noetig() -> Error {
    conflict(
        "the Dauerfristverlängerung holds already; a quarterly filer files no Antrag again",
        "Die Dauerfristverlängerung gilt schon; wer vierteljährlich anmeldet, stellt keinen neuen Antrag.",
        "Nothing to do.",
        "Nichts zu tun",
    )
}

fn schon_uebermittelt() -> Error {
    conflict(
        "this Meldung is transmitted and locked",
        "Diese Meldung ist übermittelt und gesperrt.",
        "A different amount the Finanzamt sets is recorded with sondervorauszahlung.record.",
        "Einen vom Finanzamt festgesetzten Betrag erfassen",
    )
}

pub struct Lesen;

impl Command for Lesen {
    const NAME: &'static str = "dauerfristverlaengerung.get";
    const DESCRIPTION: &'static str = "The Antrag auf Dauerfristverlängerung of a year as a Meldung: for a monthly filer with the Anmeldung der Sondervorauszahlung (Kennzahl 38, one eleventh of the previous year's Vorauszahlungen, or from the expected ones in a founding year), for a quarterly filer without; the last day, the state and the hash to release.";
    const KIND: Kind = Kind::Query;
    type Payload = JahrPayload;
    type Output = Dfv;
    async fn handle(p: JahrPayload, ctx: &mut Ctx) -> Result<Dfv, Error> {
        let s = stand(ctx, p.jahr, p.eingaben).await?;
        Ok(ausgabe(&s, ctx.sprache))
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[schemars(rename = "DauerfristFreigebenPayload")]
#[serde(deny_unknown_fields)]
pub struct FreigebenPayload {
    #[serde(rename = "year")]
    pub jahr: i32,
    #[serde(default)]
    pub eingaben: Eingaben,
    /// `stand_hash` of the Meldung the person saw.
    pub hash: String,
    /// "Ich habe die Werte geprüft".
    #[serde(rename = "checked")]
    pub geprueft: bool,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct DfvFreigegeben {
    #[serde(rename = "release_id")]
    pub freigabe_id: Uuid,
    pub meldung: String,
    pub hash: String,
}

pub struct Freigeben;

impl Command for Freigeben {
    const NAME: &'static str = "dauerfristverlaengerung.release";
    const DESCRIPTION: &'static str = "Gives the Freigabe for exactly the Antrag auf Dauerfristverlängerung (with Kennzahl 38) the person saw (its hash): a human of the Mandant with the second factor; never an API-Schlüssel, a Regel or the Agent.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::Filing);
    const HUMAN_INHABER_ONLY: bool = true;
    const ZWEITER_FAKTOR: bool = true;
    const FREIGABE_ORT: Option<&'static str> = Some("#/steuern/verwaltung/antraege/dfv");
    type Payload = FreigebenPayload;
    type Output = DfvFreigegeben;
    async fn handle(p: FreigebenPayload, ctx: &mut Ctx) -> Result<DfvFreigegeben, Error> {
        let s = stand(ctx, p.jahr, p.eingaben).await?;
        match s.zustand() {
            "uebermittelt" => return Err(schon_uebermittelt()),
            "nicht_noetig" => return Err(nicht_noetig()),
            _ => {}
        }
        zu_spaet(&s, ctx.heute())?;
        if p.hash != hex::encode(&s.hash) {
            return Err(angaben::hash_geaendert());
        }
        if !p.geprueft {
            return Err(validation(
                "confirm that you checked the values (geprueft: true)",
                "Bestätige, dass du die Werte geprüft hast.",
            ));
        }
        let id = angaben::freigabe_speichern(
            ctx,
            angaben::NeueFreigabe {
                meldung: &s.meldung(),
                version: s.f.version,
                hash: &s.hash,
                stand: &s.stand,
                werte: serde_json::to_value(&s.svz).map_err(internal)?,
                formular: "ust1h",
                formular_ab: s.zeitraum.von,
                stammdaten: json!({ "monatlich": s.monatlich }),
            },
        )
        .await?;
        Ok(DfvFreigegeben {
            freigabe_id: id,
            meldung: s.meldung(),
            hash: p.hash,
        })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NurJahr {
    #[serde(rename = "year")]
    pub jahr: i32,
}

/// The state with the inputs of the newest Freigabe: what the person released.
async fn freigegebener_stand(ctx: &mut Ctx, jahr: i32) -> Result<Stand, Error> {
    let e: Option<Value> = sqlx::query_scalar(
        "select stand -> 'eingaben' from meldung_freigabe where meldung = $1 order by erstellt_am desc, id desc limit 1",
    )
    .bind(name(jahr))
    .fetch_optional(ctx.db())
    .await?;
    let eingaben = e.and_then(|e| serde_json::from_value(e).ok()).unwrap_or_default();
    stand(ctx, jahr, eingaben).await
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct DfvBegonnen {
    pub uebermittlung_id: Uuid,
    /// What to enter in the form, in its order.
    pub eingabeblatt: Vec<(String, String)>,
}

pub struct Uebermitteln;

impl Command for Uebermitteln {
    const NAME: &'static str = "dauerfristverlaengerung.transmit";
    const DESCRIPTION: &'static str = "Starts the Übermittlung of the released Antrag auf Dauerfristverlängerung by hand in Mein ELSTER: returns what to enter; it waits for the Transferticket.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::Filing);
    type Payload = NurJahr;
    type Output = DfvBegonnen;
    async fn handle(p: NurJahr, ctx: &mut Ctx) -> Result<DfvBegonnen, Error> {
        let s = freigegebener_stand(ctx, p.jahr).await?;
        if s.f.bereits_uebermittelt() {
            return Err(schon_uebermittelt());
        }
        zu_spaet(&s, ctx.heute())?;
        let f = s.f.gueltige(&s.hash).ok_or_else(angaben::keine_gueltige)?;
        let mut blatt = vec![
            (
                "Formular".to_string(),
                s.stand["formular"].as_str().unwrap_or_default().to_string(),
            ),
            ("Kalenderjahr".into(), s.jahr.to_string()),
            (
                "Steuernummer".into(),
                s.stand["steuernummer"].as_str().unwrap_or_default().into(),
            ),
        ];
        if let Some(svz) = &s.svz {
            blatt.push(("Kennzahl 38".into(), svz.kz38.to_string()));
        }
        let id = angaben::uebermittlung_beginnen(
            ctx,
            angaben::Beginn {
                meldung: &s.meldung(),
                meldungsart: MELDUNGSART,
                von: s.zeitraum.von,
                bis: s.zeitraum.bis,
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
        Ok(DfvBegonnen {
            uebermittlung_id: id,
            eingabeblatt: blatt,
        })
    }
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct DfvVermerkt {
    pub meldung: String,
    #[serde(rename = "transmitted_on")]
    pub uebermittelt_am: NaiveDate,
    /// The master data "Dauerfristverlängerung gilt" from this day.
    #[serde(rename = "valid_from")]
    pub gilt_ab: NaiveDate,
    /// Kennzahl 38 stored for the deduction in Kennzahl 39 of December.
    pub sondervorauszahlung: Option<Betrag>,
    /// The day the Sondervorauszahlung is due: 10. Februar for an Antrag from the first period of
    /// the year (§ 48 Abs. 2 UStDV); none during the year, where it is due with the Antrag.
    #[serde(rename = "payment_until")]
    pub zahlung_bis: Option<NaiveDate>,
    /// It is paid together with the Antrag (§ 48 Abs. 1 Satz 5 UStDV).
    pub zahlung_mit_dem_antrag: bool,
}

/// After the accepted Übermittlung: the master data from the first period, Kennzahl 38 stored.
async fn wirkung(ctx: &mut Ctx, s: &Stand, am: NaiveDate, kz38: Option<Betrag>) -> Result<DfvVermerkt, Error> {
    if !s.laeuft_schon {
        sqlx::query(
            "insert into stammdaten_verlauf (mandant_id, feld, gueltig_ab, wert, erfasst_am) values ($1, 'dauerfristverlaengerung', $2, 'true'::jsonb, $3)",
        )
        .bind(ctx.target.id())
        .bind(s.zeitraum.von)
        .bind(ctx.now)
        .execute(ctx.db())
        .await?;
    }
    if let Some(b) = kz38 {
        let actor = serde_json::to_value(&ctx.actor).map_err(internal)?;
        sqlx::query(
            "insert into sondervorauszahlung (mandant_id, id, jahr, betrag, angemeldet_am, abzug_in, actor, erfasst_am)
             values ($1, $2, $3, $4, $5, $6, $7, $8)",
        )
        .bind(ctx.target.id())
        .bind(Uuid::new_v4())
        .bind(s.jahr)
        .bind(b)
        .bind(am)
        .bind(format!("ustva-{}-12", s.jahr))
        .bind(actor)
        .bind(ctx.now)
        .execute(ctx.db())
        .await?;
    }
    Ok(DfvVermerkt {
        meldung: s.meldung(),
        uebermittelt_am: am,
        gilt_ab: s.zeitraum.von,
        sondervorauszahlung: kz38,
        zahlung_bis: kz38.and_then(|_| svz_faellig(s.zeitraum.von.ordinal() == 1, s.bis)),
        zahlung_mit_dem_antrag: kz38.is_some(),
    })
}

#[derive(Deserialize, schemars::JsonSchema)]
#[schemars(rename = "DauerfristVermerkenPayload")]
#[serde(deny_unknown_fields)]
pub struct VermerkenPayload {
    #[serde(rename = "year")]
    pub jahr: i32,
    pub transferticket: String,
}

pub struct Vermerken;

impl Command for Vermerken {
    const NAME: &'static str = "dauerfristverlaengerung.mark_as_transmitted";
    const DESCRIPTION: &'static str = "Records the Transferticket of the Antrag auf Dauerfristverlängerung typed into Mein ELSTER: the Meldung is transmitted and locked, the Dauerfristverlängerung holds from its first period, and Kennzahl 38 is stored for Kennzahl 39 of December.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::Filing);
    type Payload = VermerkenPayload;
    type Output = DfvVermerkt;
    async fn handle(p: VermerkenPayload, ctx: &mut Ctx) -> Result<DfvVermerkt, Error> {
        let ticket = angaben::transferticket(&p.transferticket)?;
        let s = freigegebener_stand(ctx, p.jahr).await?;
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
        angaben::angenommen(ctx, u, &s.meldung(), s.f.version, &ticket, heute).await?;
        let kz38 = s.svz.as_ref().map(|x| x.kz38);
        wirkung(ctx, &s, heute, kz38).await
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[schemars(rename = "DauerfristExternPayload")]
#[serde(deny_unknown_fields)]
pub struct ExternPayload {
    #[serde(rename = "year")]
    pub jahr: i32,
    #[serde(rename = "transmitted_on")]
    pub uebermittelt_am: NaiveDate,
    pub transferticket: String,
    /// Kennzahl 38 as filed (full euros); a monthly filer only.
    #[serde(default)]
    pub kz38: Option<Betrag>,
    /// First day of the first Voranmeldungszeitraum it applies to; default the first of the year.
    #[serde(default)]
    pub ab: Option<NaiveDate>,
}

pub struct ExternErfassen;

impl Command for ExternErfassen {
    const NAME: &'static str = "dauerfristverlaengerung.record_external";
    const DESCRIPTION: &'static str = "Records an Antrag auf Dauerfristverlängerung filed outside the product (extern abgegeben): day, Transferticket and, for a monthly filer, Kennzahl 38 as filed. Sets the Dauerfristverlängerung from the first period of the year and stores Kennzahl 38.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::Filing);
    type Payload = ExternPayload;
    type Output = DfvVermerkt;
    async fn handle(p: ExternPayload, ctx: &mut Ctx) -> Result<DfvVermerkt, Error> {
        let ticket = angaben::transferticket(&p.transferticket)?;
        if p.uebermittelt_am > ctx.heute() {
            return Err(validation(
                format!("uebermittelt_am {} lies in the future", p.uebermittelt_am),
                format!(
                    "Das Datum {} liegt in der Zukunft.",
                    p.uebermittelt_am.format("%d.%m.%Y")
                ),
            ));
        }
        let meldung = name(p.jahr);
        if !angaben::gesendet(ctx, &meldung).await?.is_empty() {
            return Err(schon_uebermittelt());
        }
        let v = Verlauf::laden(ctx).await?;
        let z = *crate::zeitraeume(&v, p.jahr)
            .iter()
            .find(|z| p.ab.is_none_or(|ab| z.von == ab))
            .ok_or_else(|| {
                validation(
                    "no Voranmeldungszeitraum of the year begins on ab",
                    "Kein Voranmeldungszeitraum des Jahres beginnt an diesem Tag.",
                )
            })?;
        let monatlich = v.vaz(z.von) == Some(Voranmeldungszeitraum::Monat);
        let kz38 = match (monatlich, p.kz38) {
            (true, Some(b)) if b >= Betrag::ZERO && b.fract().is_zero() => Some(b),
            (true, _) => {
                return Err(validation(
                    "a monthly filer files Kennzahl 38 in full euros (0 or more)",
                    "Wer monatlich anmeldet, gibt Kennzahl 38 in vollen Euro an (0 oder mehr).",
                ));
            }
            (false, None) => None,
            (false, Some(_)) => {
                return Err(validation(
                    "a quarterly filer has no Sondervorauszahlung (§ 47 Abs. 1 Satz 1 UStDV)",
                    "Wer vierteljährlich anmeldet, hat keine Sondervorauszahlung (§ 47 Abs. 1 Satz 1 UStDV).",
                ));
            }
        };
        let jan = NaiveDate::from_ymd_opt(p.jahr, 1, 1)
            .ok_or_else(|| validation("no such year", "Dieses Jahr gibt es nicht."))?;
        let laeuft_schon = jan
            .pred_opt()
            .and_then(|d| v.am::<bool>("dauerfristverlaengerung", d))
            .unwrap_or(false);
        let land: Option<Land> = v.am("finanzamt_land", z.von);
        let bis = fristen::frist_mit_land(ctx, crate::MELDUNGSART, z, land)
            .await?
            .abgabe_bis;
        let stand = json!({ "v": 1, "meldungsart": MELDUNGSART, "jahr": p.jahr, "gilt_ab": z.von,
            "werte": kz38.map_or(json!({}), |b| json!({ "38": b.to_string() })) });
        let hash = crate::hash(&stand);
        let id = angaben::uebermittlung_beginnen(
            ctx,
            angaben::Beginn {
                meldung: &meldung,
                meldungsart: MELDUNGSART,
                von: z.von,
                bis: z.bis,
                version: 1,
                freigabe_id: None,
                weg: "extern",
                hash: &hash,
                stand: &stand,
                stammdaten: &json!({ "monatlich": monatlich }),
                protokoll: None,
            },
        )
        .await?;
        angaben::angenommen(ctx, id, &meldung, 1, &ticket, p.uebermittelt_am).await?;
        let s = Stand {
            jahr: p.jahr,
            zeitraum: z,
            monatlich,
            bis,
            laeuft_schon,
            naechster: None,
            svz: None,
            stand,
            hash,
            f: Fakten {
                gesendet: vec![],
                freigabe: None,
                version: 1,
            },
            eingaben: Eingaben::default(),
        };
        wirkung(ctx, &s, p.uebermittelt_am, kz38).await
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[schemars(rename = "DauerfristBeendenPayload")]
#[serde(deny_unknown_fields)]
pub struct BeendenPayload {
    /// First day of the first Voranmeldungszeitraum without the Dauerfristverlängerung.
    pub ab: NaiveDate,
    /// ruecknahme (by the Mandant, sent as "Sonstige Nachricht"), widerruf or ablehnung (by the
    /// Finanzamt, with its document).
    #[serde(rename = "reason")]
    pub grund: String,
    #[serde(default)]
    pub beleg_id: Option<Uuid>,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "DauerfristBeendet")]
pub struct Beendet {
    pub ab: NaiveDate,
    /// The Voranmeldung that now deducts the Sondervorauszahlung of the year (Abschnitt 18.4
    /// Abs. 5 Satz 5 UStAE).
    pub abzug_in: Option<String>,
}

pub struct Beenden;

impl Command for Beenden {
    const NAME: &'static str = "dauerfristverlaengerung.end";
    const DESCRIPTION: &'static str = "Ends the Dauerfristverlängerung from a period: Rücknahme by the Mandant, Widerruf or Ablehnung by the Finanzamt. The Sondervorauszahlung of the year is then deducted in the last Voranmeldung the extension still applied to.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::Filing);
    type Payload = BeendenPayload;
    type Output = Beendet;
    async fn handle(p: BeendenPayload, ctx: &mut Ctx) -> Result<Beendet, Error> {
        if !["ruecknahme", "widerruf", "ablehnung"].contains(&p.grund.as_str()) {
            return Err(validation(
                "grund is ruecknahme, widerruf or ablehnung",
                "Der Grund ist Rücknahme, Widerruf oder Ablehnung.",
            ));
        }
        let v = Verlauf::laden(ctx).await?;
        let z = crate::zeitraeume(&v, p.ab.year());
        let erste = z.iter().position(|z| z.von == p.ab).ok_or_else(|| {
            validation(
                "ab is the first day of a Voranmeldungszeitraum",
                "„ab“ ist der erste Tag eines Voranmeldungszeitraums.",
            )
        })?;
        sqlx::query(
            "insert into stammdaten_verlauf (mandant_id, feld, gueltig_ab, wert, erfasst_am) values ($1, 'dauerfristverlaengerung', $2, 'false'::jsonb, $3)",
        )
        .bind(ctx.target.id())
        .bind(p.ab)
        .bind(ctx.now)
        .execute(ctx.db())
        .await?;
        // The last period with the extension deducts the Sondervorauszahlung of the year.
        let mut abzug_in = None;
        if erste > 0 {
            let letzte = crate::name(&z[erste - 1]);
            let n = sqlx::query(
                "insert into sondervorauszahlung (mandant_id, id, jahr, betrag, angemeldet_am, abzug_in, actor, erfasst_am)
                 select mandant_id, $1, jahr, betrag, angemeldet_am, $2, actor, $3 from sondervorauszahlung
                  where jahr = $4 order by erfasst_am desc limit 1",
            )
            .bind(Uuid::new_v4())
            .bind(&letzte)
            .bind(ctx.now)
            .bind(p.ab.year())
            .execute(ctx.db())
            .await?
            .rows_affected();
            if n == 1 {
                abzug_in = Some(letzte);
            }
        }
        Ok(Beendet { ab: p.ab, abzug_in })
    }
}

/// The Antrag computes Kennzahl 38 from every Voranmeldung of the year before; its own words and
/// way when one is missing (the amount is never typed here).
fn vorjahr_fehlt(e: Error, vorjahr: i32) -> Error {
    if e.code != decuma_commands::Code::Validation {
        return e;
    }
    Error::new(
        decuma_commands::Code::Validation,
        format!("not every Voranmeldung of {vorjahr} is recorded; the Sondervorauszahlung is one eleventh of all of them"),
    )
    .de(format!(
        "Für die Sondervorauszahlung fehlen Voranmeldungen {vorjahr}: Sie ist ein Elftel aus allen Voranmeldungen des Vorjahres."
    ))
    .next(format!(
        "Record the missing Voranmeldungen of {vorjahr} (those filed elsewhere as filed elsewhere, under Steuern, Alle Meldungen); then the Antrag is prepared here."
    ))
    .next_de(format!(
        "Fehlende Voranmeldungen {vorjahr} unter Steuern, Alle Meldungen erfassen (anderswo abgegebene als „extern abgegeben“); danach bereitet Decuma den Antrag hier vor"
    ))
}
