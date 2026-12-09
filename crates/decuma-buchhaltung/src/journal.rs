//! The Journal of a Betrieb: Buchungen with balanced Buchungszeilen, insert-only; Storno and
//! Korrektur as Buchungen of their own; the Kontenplan with its own Konten; the account sheet.

use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, NaiveDate, Utc};
use decuma_commands::liste::{Format, Liste, Listenabfrage, Spalten};
use decuma_commands::{Code, Command, Ctx, Error, Freigabeklasse, Kind};
use decuma_core::{Betrag, Uuid};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::regeln::{self, KONTENRAHMEN, SchluesselRegel, Status, Tage, Version};
use crate::{DE, actor_json, betrieb, not_found, sha256, validation};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub enum Seite {
    /// Soll.
    #[serde(rename = "debit", alias = "soll")]
    Soll,
    /// Haben.
    #[serde(rename = "credit", alias = "haben")]
    Haben,
}

impl Seite {
    pub fn gegen(self) -> Self {
        match self {
            Seite::Soll => Seite::Haben,
            Seite::Haben => Seite::Soll,
        }
    }
    fn as_str(self) -> &'static str {
        match self {
            Seite::Soll => "soll",
            Seite::Haben => "haben",
        }
    }
    pub(crate) fn parse(s: &str) -> Self {
        if s == "soll" { Seite::Soll } else { Seite::Haben }
    }
}

/// What a line with a Steuerschlüssel is: the base amount, the tax owed, the Vorsteuer, or tax
/// that is owed but not deductible and therefore a cost.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Rolle {
    Basis,
    Steuer,
    Vorsteuer,
    NichtAbziehbar,
    /// Tax of an advance received as a Kleinunternehmer in an earlier calendar year (Kennzahl 65).
    Nachsteuer,
}

impl Rolle {
    pub fn as_str(self) -> &'static str {
        match self {
            Rolle::Basis => "basis",
            Rolle::Steuer => "steuer",
            Rolle::Vorsteuer => "vorsteuer",
            Rolle::NichtAbziehbar => "nicht_abziehbar",
            Rolle::Nachsteuer => "nachsteuer",
        }
    }
    fn parse(s: &str) -> Option<Self> {
        serde_json::from_value(Value::String(s.into())).ok()
    }
}

/// A Buchungszeile as it is stored.
#[derive(Clone, Debug)]
pub struct Line {
    pub konto: String,
    pub seite: Seite,
    pub betrag: Betrag,
    pub steuerschluessel: Option<String>,
    pub steuerschluessel_ab: Option<NaiveDate>,
    pub rolle: Option<Rolle>,
    pub meldedatum: Option<NaiveDate>,
    /// Posted at payment (Istversteuerung): the share that became due on `meldedatum`.
    pub bei_zahlung: bool,
    /// For a line posted at payment: the deciding day of the Rechnung under Soll; the
    /// Besteuerungsart valid on it decides whether the line counts.
    pub leistung_meldedatum: Option<NaiveDate>,
    /// The Kostenstelle of the line (a base line or a cost line), if any.
    pub kostenstelle_id: Option<Uuid>,
}

/// A Konto of a Kontenplan: of the Kontenrahmen or the Betrieb's own.
#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct Konto {
    #[serde(rename = "number")]
    pub nummer: String,
    #[serde(rename = "name")]
    pub bezeichnung: String,
    pub klasse: u8,
    /// aktiv, passiv, eigenkapital, ertrag, aufwand or steuer.
    #[serde(rename = "kind")]
    pub art: String,
    pub posten: Option<String>,
    /// The key of the Gliederung position (§§ 266, 275 HGB); none outside every range.
    pub position: Option<String>,
    /// The position for a balance on the other side.
    pub position_gegenseite: Option<String>,
    pub position_bezeichnung: Option<String>,
    pub norm: Option<String>,
    /// Default Steuerschlüssel.
    pub steuerschluessel: Option<String>,
    /// An own Konto of the Betrieb.
    pub eigenes: bool,
    /// The number was checked against the publisher's list of the standard chart. Internal (ADR
    /// 0039): kept, never serialised.
    #[serde(skip_serializing)]
    #[schemars(skip)]
    pub nummer_geprueft: bool,
    /// The function code asks the Kontenplan for: forderungen, verbindlichkeiten, bank, kasse,
    /// gesellschafter, privateinlage.
    #[serde(rename = "role")]
    pub rolle: Option<String>,
    /// The SKR04 Konto of the same content (another Kontenrahmen), which Steuerschlüssel and
    /// Kategorien name.
    pub skr04: Option<String>,
    /// Where the side is decided: je_posten, je_bankkonto, je_gesellschafter, saldiert_finanzamt.
    pub seitenwechsel: Option<String>,
    /// The part of the equity of an Einzelunternehmen: kapital, einlage, entnahme.
    pub eigenkapital: Option<String>,
    pub quelle_url: Option<String>,
    pub abgerufen_am: Option<NaiveDate>,
    /// Soll minus Haben, where a query computes it.
    pub saldo: Option<Betrag>,
}

/// The Kontenplan of a Betrieb with the Steuerschlüssel valid on the day of a Buchung.
#[derive(Clone)]
pub struct Plan {
    pub betrieb: Uuid,
    pub version: Version,
    pub gliederung: Vec<regeln::PositionRegel>,
    pub konten: BTreeMap<String, Konto>,
    pub schluessel_ab: NaiveDate,
    pub schluessel: Vec<SchluesselRegel>,
}

impl Plan {
    /// The Konto of a role (forderungen, verbindlichkeiten, bank, kasse, gesellschafter,
    /// privateinlage) in this Kontenplan.
    pub fn konto_der_rolle(&self, rolle: &str) -> Result<String, Error> {
        self.konten
            .values()
            .find(|k| k.rolle.as_deref() == Some(rolle))
            .map(|k| k.nummer.clone())
            .ok_or_else(|| {
                let (en, de) = rolle_text(rolle);
                validation(
                    format!("the Kontenplan ({}) has no Konto for {en}", self.version.kennung),
                    format!("Dein Kontenplan ({}) hat kein Konto für {de}.", self.version.kennung),
                )
                .next("Book this by hand on the Konto you use for it (buchung.post).")
                .next_de("Buche das von Hand auf das Konto, das du dafür nutzt.")
            })
    }

    /// The Konto of this Kontenplan for a Konto that a Steuerschlüssel or a Kategorie names (in
    /// SKR04): the same number in SKR04, else the Konto whose `skr04` names it.
    pub fn konto_der_regel(&self, skr04: &str) -> Result<String, Error> {
        if self.version.kennung == KONTENRAHMEN {
            return Ok(skr04.to_string());
        }
        self.konten
            .values()
            .find(|k| k.skr04.as_deref() == Some(skr04))
            .map(|k| k.nummer.clone())
            .ok_or_else(|| {
                validation(
                    format!(
                        "the Kontenplan ({}) has no Konto for this treatment (SKR04 {skr04})",
                        self.version.kennung
                    ),
                    format!(
                        "Dein Kontenplan ({}) hat für diese Behandlung kein Konto (SKR04 {skr04}).",
                        self.version.kennung
                    ),
                )
                .next("Book this by hand on the Konto you use for it (buchung.post).")
                .next_de("Buche das von Hand auf das Konto, das du dafür nutzt.")
            })
    }

    pub fn regel(&self, key: &str) -> Result<&SchluesselRegel, Error> {
        if self.schluessel.is_empty() {
            return Err(validation(
                format!("no Steuerschlüssel is valid on the day of this Buchung ({key})"),
                format!("Für den Tag dieser Buchung gilt kein Steuerschlüssel ({key})."),
            )
            .next("Book the lines of that day without a Steuerschlüssel, or update Decuma to a release with the rules of that year.")
            .next_de("Buche die Zeilen dieses Tags ohne Steuerschlüssel oder aktualisiere Decuma auf eine Version mit den Regeln dieses Jahres."));
        }
        self.schluessel.iter().find(|s| s.schluessel == key).ok_or_else(|| {
            let gueltig: Vec<_> = self.schluessel.iter().map(|s| s.schluessel.as_str()).collect();
            validation(
                format!("Steuerschlüssel {key} is not valid here"),
                format!("Den Steuerschlüssel {key} gibt es hier nicht."),
            )
            .next(format!("Use one of: {}", gueltig.join(", ")))
            .next_de(format!("Nimm einen von: {}", gueltig.join(", ")))
        })
    }
}

fn rolle_text(rolle: &str) -> (&'static str, &'static str) {
    match rolle {
        "forderungen" => (
            "Forderungen aus Lieferungen und Leistungen",
            "Forderungen aus Lieferungen und Leistungen",
        ),
        "verbindlichkeiten" => (
            "Verbindlichkeiten aus Lieferungen und Leistungen",
            "Verbindlichkeiten aus Lieferungen und Leistungen",
        ),
        "bank" => ("the bank balance", "das Bankguthaben"),
        "kasse" => ("the Kasse", "die Kasse"),
        "gesellschafter" => ("debts to Gesellschafter", "Verbindlichkeiten gegenüber Gesellschaftern"),
        "privateinlage" => ("private contributions", "Privateinlagen"),
        _ => ("this function", "diese Funktion"),
    }
}

/// The Konten of a Kontenrahmen version with the labels of their Gliederung positions.
pub fn konten_der_regeln(
    version: &Version,
    gliederung: &[regeln::PositionRegel],
) -> Result<BTreeMap<String, Konto>, Error> {
    let mut konten = BTreeMap::new();
    for k in regeln::konten(version)? {
        let (url, am) = regeln::quelle_konto(&k, version);
        let position_bezeichnung = gliederung
            .iter()
            .find(|g| g.schluessel == k.position)
            .map(|g| g.bezeichnung.clone());
        konten.insert(
            k.nummer.clone(),
            Konto {
                nummer: k.nummer,
                bezeichnung: k.bezeichnung,
                klasse: k.klasse,
                art: k.art,
                posten: Some(k.posten),
                position_bezeichnung,
                position: Some(k.position),
                position_gegenseite: k.position_gegenseite,
                norm: Some(k.norm),
                steuerschluessel: k.steuerschluessel,
                eigenes: false,
                nummer_geprueft: k.nummer_geprueft,
                rolle: k.rolle,
                skr04: k.skr04,
                seitenwechsel: k.seitenwechsel,
                eigenkapital: k.eigenkapital,
                quelle_url: Some(url),
                abgerufen_am: Some(am),
                saldo: None,
            },
        );
    }
    Ok(konten)
}

/// The Kontenplan of a Betrieb: the Kontenrahmen version it started from (on its first Buchung or
/// own Konto, the version valid on that day; `anlegen` records it) plus its own Konten; and the
/// Steuerschlüssel valid on `datum`.
pub async fn plan(ctx: &mut Ctx, betrieb: Uuid, datum: NaiveDate, anlegen: bool) -> Result<Plan, Error> {
    // Read once per query (a query never creates the Kontenplan): reports and checks of one query
    // read the same plan many times (#31).
    let key = format!("decuma_buchhaltung::journal::plan {betrieb} {datum}");
    if let Some(p) = ctx.memo::<Plan>(&key) {
        return Ok((*p).clone());
    }
    let p = plan_lesen(ctx, betrieb, datum, anlegen).await?;
    ctx.memo_put(key, p.clone());
    Ok(p)
}

async fn plan_lesen(ctx: &mut Ctx, betrieb: Uuid, datum: NaiveDate, anlegen: bool) -> Result<Plan, Error> {
    let row: Option<(String, NaiveDate)> =
        sqlx::query_as("select kontenrahmen, kontenrahmen_ab from kontenplan where betrieb_id = $1")
            .bind(betrieb)
            .fetch_optional(ctx.db())
            .await?;
    let version = match row {
        Some((kennung, ab)) => regeln::version_ab(ctx, "kontenrahmen", &kennung, ab).await?,
        None => {
            let v = regeln::version(ctx, "kontenrahmen", KONTENRAHMEN, datum).await?;
            if anlegen {
                sqlx::query(
                    "insert into kontenplan (mandant_id, betrieb_id, kontenrahmen, kontenrahmen_ab, angelegt_am)
                     values ($1, $2, $3, $4, $5)",
                )
                .bind(ctx.target.id())
                .bind(betrieb)
                .bind(KONTENRAHMEN)
                .bind(v.gueltig_ab)
                .bind(ctx.now)
                .execute(ctx.db())
                .await?;
            }
            v
        }
    };
    let (_, gliederung) = regeln::gliederung(ctx, version.gueltig_ab).await?;
    let mut konten = konten_der_regeln(&version, &gliederung)?;
    let bez = |p: &Option<String>| {
        p.as_ref()
            .and_then(|p| gliederung.iter().find(|g| &g.schluessel == p))
            .map(|g| g.bezeichnung.clone())
    };
    let eigene: Vec<(String, String, String)> =
        sqlx::query_as("select nummer, art, bezeichnung from konto_eigen where betrieb_id = $1")
            .bind(betrieb)
            .fetch_all(ctx.db())
            .await?;
    for (nummer, art, bezeichnung) in eigene {
        let pos = regeln::position_der_nummer(&gliederung, &version.kennung, &nummer);
        let position = pos.map(|p| p.schluessel.clone());
        let position_gegenseite = pos
            .filter(|_| nummer.len() == 5)
            .and_then(|p| p.personenkonten_gegenseite.clone());
        konten.insert(
            nummer.clone(),
            Konto {
                klasse: klasse(&nummer),
                nummer,
                bezeichnung,
                art,
                posten: None,
                position_bezeichnung: bez(&position),
                position,
                position_gegenseite,
                norm: None,
                steuerschluessel: None,
                eigenes: true,
                nummer_geprueft: false,
                rolle: None,
                skr04: None,
                seitenwechsel: None,
                eigenkapital: None,
                quelle_url: None,
                abgerufen_am: None,
                saldo: None,
            },
        );
    }
    // A day without Steuerschlüssel (a year before the rule data of the keys, #193) still books
    // lines without a key; a line with one is refused (`regel`).
    let (schluessel_ab, schluessel) = match regeln::schluessel(ctx, datum).await {
        Ok((sv, s)) => (sv.gueltig_ab, s),
        Err(e) if e.code == decuma_commands::Code::Validation => (datum, vec![]),
        Err(e) => return Err(e),
    };
    Ok(Plan {
        betrieb,
        version,
        gliederung,
        konten,
        schluessel_ab,
        schluessel,
    })
}

fn klasse(nummer: &str) -> u8 {
    nummer.chars().next().and_then(|c| c.to_digit(10)).unwrap_or(9) as u8
}

/// A base line with a Steuerschlüssel, before the tax lines are derived.
pub struct Basis {
    pub konto: String,
    pub seite: Seite,
    pub betrag: Betrag,
    pub ist_brutto: bool,
    pub steuer: Option<Betrag>,
    pub schluessel: String,
    pub vorsteuer_abziehbar: bool,
    pub kostenstelle_id: Option<Uuid>,
}

/// Net amount, tax and gross of a derived line.
pub struct Abgeleitet {
    pub zeilen: Vec<Line>,
    pub netto: Betrag,
    pub steuer: Betrag,
}

/// The lines of one base line: the base amount, and from the Steuerschlüssel the tax owed and the
/// Vorsteuer (both for reverse charge and Erwerb; owed but not deductible tax becomes a cost on
/// the base Konto). Each carries the key, its version and the day that decides its Meldezeitraum.
pub fn ableiten(plan: &Plan, b: &Basis, tage: &Tage) -> Result<Abgeleitet, Error> {
    let regel = plan.regel(&b.schluessel)?;
    if b.betrag <= Betrag::ZERO {
        return Err(validation(
            format!("the amount of a line must be positive, not {}", b.betrag),
            format!("Der Betrag einer Zeile muss positiv sein, nicht {}.", DE.eur(b.betrag)),
        )
        .next("For money back from the issuer, mark the capture as erstattung.")
        .next_de("Für Geld zurück vom Aussteller markiere die Erfassung als Erstattung."));
    }
    let meldedatum = regeln::meldedatum(regel, tage).map_err(|feld| fehlender_tag(regel, feld, tage))?;
    if regel.nur_steuer() {
        // § 14c UStG: the amount is the tax shown beyond what is owed; no base line.
        if b.steuer.is_some_and(|s| s != b.betrag) {
            return Err(validation(
                format!("{}: the amount is the tax itself; leave steuer out", regel.schluessel),
                format!(
                    "„{}“: Der Betrag ist die Steuer selbst; lass den Steuerbetrag weg.",
                    regel.bezeichnung
                ),
            ));
        }
        let k = regel.konto_steuer.clone().unwrap_or_default();
        return Ok(Abgeleitet {
            zeilen: vec![Line {
                konto: k,
                seite: b.seite,
                betrag: b.betrag,
                steuerschluessel: Some(regel.schluessel.clone()),
                steuerschluessel_ab: Some(plan.schluessel_ab),
                rolle: Some(Rolle::Steuer),
                meldedatum,
                bei_zahlung: false,
                leistung_meldedatum: None,
                kostenstelle_id: None,
            }],
            netto: Betrag::ZERO,
            steuer: b.betrag,
        });
    }
    let (netto, steuer) = match regel.satz {
        None => {
            if b.steuer.is_some_and(|s| !s.is_zero()) {
                return Err(validation(
                    format!("Steuerschlüssel {} has no tax; leave steuer out", regel.schluessel),
                    format!("„{}“ hat keine Steuer; lass den Steuerbetrag weg.", regel.bezeichnung),
                ));
            }
            (b.betrag, Betrag::ZERO)
        }
        Some(satz) if b.ist_brutto => {
            let st = b.steuer.unwrap_or_else(|| regeln::steuer_aus_brutto(b.betrag, satz));
            (b.betrag - st, st)
        }
        Some(satz) => (
            b.betrag,
            b.steuer.unwrap_or_else(|| regeln::steuer_aus_netto(b.betrag, satz)),
        ),
    };
    if let (Some(satz), Some(typed)) = (regel.satz, b.steuer) {
        steuer_pruefen(regel, satz, netto, typed)?;
    }
    let zeile = |konto: &str, seite, betrag, rolle| Line {
        konto: konto.to_string(),
        seite,
        betrag,
        steuerschluessel: Some(regel.schluessel.clone()),
        steuerschluessel_ab: Some(plan.schluessel_ab),
        rolle: Some(rolle),
        meldedatum,
        bei_zahlung: false,
        leistung_meldedatum: None,
        kostenstelle_id: matches!(rolle, Rolle::Basis | Rolle::NichtAbziehbar)
            .then_some(b.kostenstelle_id)
            .flatten(),
    };
    let mut zeilen = vec![zeile(&b.konto, b.seite, netto, Rolle::Basis)];
    if steuer > Betrag::ZERO {
        let empfaenger_schuldet = regel.steuer_schuldet.as_deref() == Some("empfaenger") && regel.richtung == "eingang";
        if let Some(k) = &regel.konto_steuer {
            let seite = if empfaenger_schuldet { b.seite.gegen() } else { b.seite };
            zeilen.push(zeile(&plan.konto_der_regel(k)?, seite, steuer, Rolle::Steuer));
        }
        if let Some(k) = &regel.konto_vorsteuer {
            if b.vorsteuer_abziehbar {
                zeilen.push(zeile(&plan.konto_der_regel(k)?, b.seite, steuer, Rolle::Vorsteuer));
            } else {
                zeilen.push(zeile(&b.konto, b.seite, steuer, Rolle::NichtAbziehbar));
            }
        }
    }
    Ok(Abgeleitet { zeilen, netto, steuer })
}

/// A derived base line with what the tax per invoice needs.
pub struct Teil {
    pub schluessel: String,
    pub ist_brutto: bool,
    /// The tax was typed from the invoice.
    pub getippt: bool,
    pub betrag: Betrag,
    pub a: Abgeleitet,
}

/// Tax per invoice and rate: the tax of an invoice is computed to the cent on its amount per rate
/// (Abschnitt 14.5 Abs. 20 Satz 2 and 3 UStAE, kb umsatzsteuer/rundung-und-berechnung-voranmeldung.md),
/// not per line. Lines of one Beleg with the same key and no typed tax get the tax of their sum;
/// the cent difference to the rounding per line goes to the last of them.
pub fn je_rechnung(plan: &Plan, teile: &mut [Teil]) -> Result<(), Error> {
    let mut gruppen: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    for (i, t) in teile.iter().enumerate() {
        if !t.getippt {
            gruppen.entry(t.schluessel.as_str()).or_default().push(i);
        }
    }
    let mut aenderungen = vec![];
    for (key, idx) in gruppen {
        let Some(satz) = plan.regel(key)?.satz else { continue };
        if idx.len() < 2 {
            continue;
        }
        let soll = if idx.iter().all(|&i| teile[i].ist_brutto) {
            regeln::steuer_aus_brutto(idx.iter().map(|&i| teile[i].betrag).sum(), satz)
        } else {
            regeln::steuer_aus_netto(idx.iter().map(|&i| teile[i].a.netto).sum(), satz)
        };
        let delta = soll - idx.iter().map(|&i| teile[i].a.steuer).sum::<Betrag>();
        if !delta.is_zero() {
            aenderungen.push((*idx.last().expect("two lines"), delta));
        }
    }
    for (i, delta) in aenderungen {
        let t = &mut teile[i];
        t.a.steuer += delta;
        if t.ist_brutto {
            t.a.netto -= delta;
        }
        for z in &mut t.a.zeilen {
            match z.rolle {
                Some(Rolle::Basis) if t.ist_brutto => z.betrag -= delta,
                Some(Rolle::Steuer | Rolle::Vorsteuer | Rolle::NichtAbziehbar) => z.betrag += delta,
                _ => {}
            }
        }
    }
    Ok(())
}

fn fehlender_tag(regel: &SchluesselRegel, feld: &str, t: &Tage) -> Error {
    let key = &regel.schluessel;
    let bez = &regel.bezeichnung;
    if feld == "rechnung_erhalten_am" {
        let tag = |d: Option<NaiveDate>| d.map_or("-".to_string(), |d| d.to_string());
        let tag_de = |d: Option<NaiveDate>| d.map_or("-".to_string(), |d| DE.tag(d));
        let (r, g) = (tag(t.rechnung), tag(t.eingang));
        let (r_de, g_de) = (tag_de(t.rechnung), tag_de(t.eingang));
        let fehler = validation(
            format!(
                "{key}: the Vorsteuer belongs to the period in which the performance is done and the invoice is in your possession (§ 15 Abs. 1 Satz 1 Nr. 1 UStG, Abschnitt 15.2 Abs. 2 Satz 6 UStAE); the invoice date ({r}) and the Eingang in Decuma ({g}) do not settle the month, or rechnung_erhalten_am lies outside them"
            ),
            format!(
                "Die Vorsteuer gehört in den Zeitraum, in dem die Leistung ausgeführt ist und du die Rechnung besitzt (§ 15 Abs. 1 Satz 1 Nr. 1 UStG, Abschnitt 15.2 Abs. 2 Satz 6 UStAE); Rechnungsdatum ({r_de}) und Eingang in Decuma ({g_de}) legen den Monat nicht fest, oder „Rechnung erhalten am“ liegt außerhalb davon."
            ),
        )
        .next("Enter rechnung_erhalten_am: the day the invoice reached you, between the invoice date and the Eingang.")
        .next_de("Trag „Rechnung erhalten am“ ein: den Tag, an dem die Rechnung bei dir einging, zwischen Rechnungsdatum und Eingang.");
        // Not stated: the Belegdatum is offered as the proposal the person confirms, never set
        // silently (kb buchfuehrung/belegfunktion-und-aufbewahrung.md, "Tag des Rechnungsbesitzes
        // beim Nacherfassen", Regel 2; Abschnitt 15.2 Abs. 2 UStAE).
        return match (t.erhalten, t.rechnung) {
            (None, Some(r)) => {
                let tag = t.leistung.map_or(r, |l| l.max(r));
                fehler
                    .next(format!(
                        "Proposal: {r}, the invoice date; the Vorsteuer then counts on {tag}. Confirm it as rechnung_erhalten_am (several Belege at once: invoice_receipt.confirm), or enter the day the invoice reached you, between {r} and {g}."
                    ))
                    .next_de(format!(
                        "Vorschlag: {}, das Belegdatum; die Vorsteuer zählt dann zum {}. Bestätige ihn als „Rechnung erhalten am“ (mehrere Belege auf einmal: Rechnungseingang bestätigen), oder trag den Tag ein, an dem die Rechnung bei dir einging, zwischen {} und {}.",
                        DE.tag(r),
                        DE.tag(tag),
                        DE.tag(r),
                        g_de
                    ))
            }
            _ => fehler,
        };
    }
    let name = feld_name(feld);
    let e = validation(
        format!("the {feld} is missing; it decides the Meldezeitraum of {key}"),
        format!("Das {name} fehlt; es bestimmt den Meldezeitraum für „{bez}“."),
    );
    // A receipt often shows only its date: the day of the supply is asked, never assumed (no
    // source read lets the Belegdatum stand for it; it decides the period, ADR 0039).
    if feld == "leistungsdatum" {
        return e
            .next("Enter the Leistungsdatum: the day of the supply or service; if the Beleg names none, the day it was carried out.")
            .next_de("Trag das Leistungsdatum ein: den Tag der Lieferung oder Leistung; nennt der Beleg keinen, den Tag, an dem sie ausgeführt wurde.");
    }
    // The day lives with the Beleg (api-run H5): buchung.post has no field for it.
    if feld == "belegdatum" {
        return e
            .next("Enter the belegdatum from the Beleg with beleg_data.correct (belegdaten.belegdatum), then post again; buchung.record takes it in belegdaten.")
            .next_de("Trag das Belegdatum vom Beleg ein (Belegdaten korrigieren), dann buche erneut.");
    }
    e.next(format!("Enter the {feld} from the Beleg."))
        .next_de(format!("Trag das {name} vom Beleg ein."))
}

/// The German name of a day field of the Beleg, for a text a person reads.
pub(crate) fn feld_name(feld: &str) -> &str {
    match feld {
        "leistungsdatum" => "Leistungsdatum",
        "belegdatum" => "Belegdatum",
        "rechnung_erhalten_am" => "Datum „Rechnung erhalten am“",
        "meldezeitraum" => "Datum für den Meldezeitraum",
        x => x,
    }
}

/// German tax shown on an invoice whose tax the recipient owes (§ 13b UStG, Erwerb): the amount
/// shown is owed by the issuer under § 14c Abs. 1 UStG and is never Vorsteuer (Abschnitt 15.2
/// Abs. 1 Satz 2 UStAE). Not paid: the base is the net amount of the invoice and the recipient
/// computes the tax himself (Abschnitt 13b.13 Abs. 1 Satz 1 and 2 UStAE; kb
/// reverse-charge-eingangsleistungen.md, "Offene Punkte", Rechnung noch nicht bezahlt; catalog
/// ustva-rc-falscher-ausweis-002): the shown amount is dropped (None, the tax is computed) and
/// the Mandant is pointed to a corrected invoice. Paid: the base stays open (catalog -001), the
/// shown amount is kept and `steuer_pruefen` refuses. An Erwerb (IGE_*) with German tax shown has
/// no rule in the kb (the rule above is for § 13b UStG): the amount is kept and refused (ADR 0039).
/// Any other key: the typed tax unchanged.
pub fn ausgewiesen_beim_empfaenger(regel: &SchluesselRegel, typed: Option<Betrag>, bezahlt: bool) -> Option<Betrag> {
    let empfaenger = regel.richtung == "eingang"
        && regel.steuer_schuldet.as_deref() == Some("empfaenger")
        && !regel.schluessel.starts_with("IGE_");
    match typed {
        // No tax shown is none typed.
        Some(t) if crate::category_offer::recipient_owes(regel) && t.is_zero() => None,
        Some(_) if empfaenger && !bezahlt => None,
        x => x,
    }
}

/// The hint when `ausgewiesen_beim_empfaenger` dropped a tax shown.
pub const TAX_SHOWN_RECIPIENT_OWES: (&str, &str, &str) = (
    "tax_shown_recipient_owes",
    "The invoice shows German VAT although you owe the tax as the recipient: the amount shown is no Vorsteuer and is not booked; the tax is computed from the net amount. Ask the issuer for a corrected invoice without German VAT.",
    "Die Rechnung weist deutsche Umsatzsteuer aus, obwohl du als Leistungsempfänger die Steuer schuldest: Der ausgewiesene Betrag ist keine Vorsteuer und wird nicht gebucht; die Steuer wird aus dem Nettobetrag berechnet. Fordere beim Aussteller eine berichtigte Rechnung ohne deutsche Umsatzsteuer an.",
);

/// A tax amount typed from the invoice, against the rate on the net amount (§ 12 Abs. 1 and 2
/// UStG). Own turnover and tax the recipient computes himself (§ 13b, Erwerb: Abschnitt 13b.13
/// Abs. 1 Satz 2 UStAE) take the computed tax only: a higher amount on an own invoice is owed on
/// top under § 14c Abs. 1 UStG, which this version does not book. Vorsteuer is deductible only as
/// the tax owed by law (§ 15 Abs. 1 Satz 1 Nr. 1 UStG): more than the computed tax is refused; a
/// lower amount stated on the invoice is taken as stated (the capture warns).
fn steuer_pruefen(regel: &SchluesselRegel, satz: Betrag, netto: Betrag, typed: Betrag) -> Result<(), Error> {
    let soll = regeln::steuer_aus_netto(netto, satz);
    let empfaenger = regel.richtung == "eingang" && regel.steuer_schuldet.as_deref() == Some("empfaenger");
    if empfaenger && !typed.is_zero() {
        // An invoice under § 13b or for an Erwerb that shows tax: whether the base is the net
        // amount or the amount paid no source settles (kb reverse-charge-eingangsleistungen.md,
        // open points); it changes the tax due, so it is gated (ADR 0039).
        let key = &regel.schluessel;
        let (bez, typed_de) = (&regel.bezeichnung, DE.eur(typed));
        return Err(validation(
            format!("{key}: this invoice shows {typed} tax although you owe the tax as the recipient; with tax shown on the invoice Decuma does not determine the base"),
            format!("„{bez}“: Diese Rechnung weist {typed_de} Steuer aus, obwohl du als Leistungsempfänger die Steuer schuldest; bei ausgewiesener Steuer bestimmt Decuma die Bemessungsgrundlage nicht."),
        )
        .next("If the invoice shows no tax, leave the tax out; it is computed. Otherwise file the Voranmeldung of this period by hand in Mein ELSTER and record it here as filed elsewhere.")
        .next_de("Weist die Rechnung keine Steuer aus, lass den Steuerbetrag weg; er wird berechnet. Sonst gib die Voranmeldung dieses Zeitraums von Hand in Mein ELSTER ab und erfasse sie hier als extern abgegeben."));
    }
    let selbst = regel.richtung == "ausgang" || empfaenger;
    if typed == soll || (!selbst && typed < soll) {
        return Ok(());
    }
    let key = &regel.schluessel;
    let p = regeln::satz_text(Some(satz));
    let bez = &regel.bezeichnung;
    let (netto_de, soll_de, typed_de) = (DE.eur(netto), DE.eur(soll), DE.eur(typed));
    let (en, de, next_en, next_de) = if regel.richtung == "ausgang" {
        (
            format!("{key}: the tax on {netto} is {soll} ({p}%, § 12 UStG), not {typed}"),
            format!("„{bez}“: Die Steuer auf {netto_de} beträgt {soll_de} ({p} %, § 12 UStG), nicht {typed_de}."),
            "Leave the tax out. If your invoice states more, you owe the difference as well (§ 14c Abs. 1 UStG): correct the invoice; that depends on your case and Decuma does not decide it, so book the difference by hand (buchung.post).",
            "Lass den Steuerbetrag weg. Weist deine Rechnung mehr aus, schuldest du den Mehrbetrag zusätzlich (§ 14c Abs. 1 UStG): berichtige die Rechnung; das hängt von deinem Fall ab und Decuma entscheidet das nicht, also buche die Differenz von Hand.",
        )
    } else if selbst {
        (
            format!("{key}: you compute this tax yourself from the net amount: {soll} ({p}% of {netto}), not {typed}"),
            format!(
                "„{bez}“: Diese Steuer berechnest du selbst vom Nettobetrag: {soll_de} ({p} % von {netto_de}), nicht {typed_de}."
            ),
            "Leave the tax out; it is computed (Abschnitt 13b.13 Abs. 1 Satz 2 UStAE).",
            "Lass den Steuerbetrag weg; er wird berechnet (Abschnitt 13b.13 Abs. 1 Satz 2 UStAE).",
        )
    } else {
        (
            format!(
                "{key}: {typed} is more than the tax owed by law on {netto} ({soll}, {p}%); only that is deductible (§ 15 Abs. 1 Satz 1 Nr. 1 UStG)"
            ),
            format!(
                "„{bez}“: {typed_de} ist mehr als die gesetzlich geschuldete Steuer auf {netto_de} ({soll_de}, {p} %); abziehbar ist nur diese (§ 15 Abs. 1 Satz 1 Nr. 1 UStG)."
            ),
            "Check the amounts. If the invoice states more, ask the issuer for a corrected invoice and book the tax owed by law.",
            "Prüfe die Beträge. Weist die Rechnung mehr aus, fordere eine berichtigte Rechnung an und buche die gesetzlich geschuldete Steuer.",
        )
    };
    Err(validation(en, de).next(next_en).next_de(next_de))
}

pub const KLEINUNTERNEHMER: &str = "KLEINUNTERNEHMER";

/// Which keys the Umsatzsteuer status of the Mandant allows, and whether Vorsteuer is deductible.
/// A Kleinunternehmer books revenue only with KLEINUNTERNEHMER (§ 19 Abs. 1 Satz 1 UStG), expenses
/// only with keys without Vorsteuer, and the reverse-charge and Erwerb keys without the Vorsteuer
/// side, whose tax he owes without deduction (§ 15 Abs. 2 Satz 1 Nr. 1 UStG; kb
/// umsatzsteuer/steuerschluessel-und-kennzahlen.md and kleinunternehmer-19-ustg.md, "Folgen für die
/// Software" 5). KLEINUNTERNEHMER is refused for anyone else. Under Istversteuerung own turnover
/// with tax arises at payment (Books 2 posts it then); tax-free and non-taxable own turnover has no
/// documented period under Ist (the kb names none), so it is refused rather than guessed.
pub fn zulassen(regel: &SchluesselRegel, st: Status, alle: &[SchluesselRegel]) -> Result<bool, Error> {
    let key = &regel.schluessel;
    let bez = &regel.bezeichnung;
    let liste = |f: &dyn Fn(&SchluesselRegel) -> bool| {
        alle.iter()
            .filter(|r| f(r))
            .map(|r| r.schluessel.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    };
    let erlaubt_ku = |r: &SchluesselRegel| {
        r.schluessel == KLEINUNTERNEHMER
            // § 19 Abs. 1 UStG frees only turnover at home; a place outside the EU is not taxable
            // for a Kleinunternehmer too (kb umsatzsteuer/leistungsort-dienstleistungen-ausland.md,
            // "Kleinunternehmer"; ustva-ort-008).
            || r.schluessel == "NSTB_AUSLAND"
            || (r.richtung == "eingang" && (r.steuer_schuldet.as_deref() == Some("empfaenger") || !r.vorsteuer()))
    };
    if st.kleinunternehmer && !erlaubt_ku(regel) {
        let (en, de) = if regel.richtung == "eingang" {
            (
                format!(
                    "as a Kleinunternehmer you have no Vorsteuerabzug (§ 15 Abs. 2 Satz 1 Nr. 1, § 19 Abs. 1 UStG); {key} does not fit"
                ),
                format!(
                    "Als Kleinunternehmer hast du keinen Vorsteuerabzug (§ 15 Abs. 2 Satz 1 Nr. 1, § 19 Abs. 1 UStG); „{bez}“ passt nicht."
                ),
            )
        } else {
            (
                format!("your turnover as a Kleinunternehmer is tax-free under § 19 Abs. 1 UStG; {key} does not fit"),
                format!(
                    "Deine Umsätze als Kleinunternehmer sind nach § 19 Abs. 1 UStG steuerfrei; „{bez}“ passt nicht."
                ),
            )
        };
        let ok = liste(&erlaubt_ku);
        return Err(validation(en, de)
            .next(format!("Use one of: {ok} (Kategorie erloes_kleinunternehmer for revenue; the gross amount of an expense is the cost). If an invoice of yours states tax, you owe it (§ 14c Abs. 1 UStG): that depends on your case and Decuma does not decide it; book it by hand (buchung.post)."))
            .next_de("Wähle eine Kategorie ohne Vorsteuer (für Einnahmen die Kategorie für Kleinunternehmer; bei Ausgaben ist der Bruttobetrag der Aufwand). Weist eine deiner Rechnungen Steuer aus, schuldest du sie (§ 14c Abs. 1 UStG): das hängt von deinem Fall ab und Decuma entscheidet das nicht; buche es von Hand."));
    }
    if !st.kleinunternehmer && key == KLEINUNTERNEHMER {
        let ok = liste(&|r| r.richtung == "ausgang" && r.schluessel != KLEINUNTERNEHMER);
        return Err(validation(
            format!("{key} is only for a Kleinunternehmer (§ 19 Abs. 1 UStG); the master data say this Mandant is none on that day"),
            format!("„{bez}“ gilt nur für Kleinunternehmer (§ 19 Abs. 1 UStG); nach den Stammdaten trifft das an dem Tag nicht zu."),
        )
        .next(format!("Use a revenue key: {ok}; or correct the Kleinunternehmer status in Steuern > Einstellungen."))
        .next_de("Wähle eine Kategorie mit Umsatzsteuer; oder korrigiere den Kleinunternehmer-Status unter Steuern > Einstellungen."));
    }
    if st.ist
        && !st.kleinunternehmer
        && regel.richtung == "ausgang"
        && regel.steuer_schuldet.as_deref() != Some("leistender")
        // A key with no entry in the Voranmeldung (NSTB_INLAND) has no period to decide.
        && regel.meldezeitraum != "keine"
        && !regel.zeitraum_auch_bei_ist
    {
        return Err(validation(
            format!("under Istversteuerung Decuma does not determine the period for {key} (tax-free or not taxable own turnover)"),
            format!("Bei Istversteuerung bestimmt Decuma den Zeitraum für „{bez}“ nicht (steuerfreier oder nicht steuerbarer eigener Umsatz)."),
        )
        .next("Enter this turnover in Mein ELSTER directly and record that Meldung here as filed elsewhere.")
        .next_de("Gib diesen Umsatz direkt in Mein ELSTER an und erfasse die Meldung hier als extern abgegeben."));
    }
    Ok(!st.kleinunternehmer)
}

/// Soll minus Haben of lines.
pub fn saldo(zeilen: &[Line]) -> Betrag {
    zeilen
        .iter()
        .map(|z| if z.seite == Seite::Soll { z.betrag } else { -z.betrag })
        .sum()
}

/// Umsatzsteuer nicht fällig per Umsatzsteuer Konto, in SKR04 (SKR03 1776/1766, 1771/1761 through
/// `skr04`): kb jahresabschluss/abschlussbuchungen.md, Abschnitt 8, Istversteuerung Nummer 1;
/// accounting/konten-je-funktion-skr03-skr04.md, Gruppe Ist-Versteuerung. 3810 (no rate) has no key
/// with own tax and a rate that would use it.
const NICHT_FAELLIG: [(&str, &str); 2] = [("3806", "3816"), ("3801", "3811")];

/// The Konten „Umsatzsteuer nicht fällig“ of this Kontenplan with the Umsatzsteuer Konto of their rate.
pub fn nicht_faellig(plan: &Plan) -> BTreeMap<String, String> {
    NICHT_FAELLIG
        .iter()
        .filter_map(|(u, n)| Some((plan.konto_der_regel(n).ok()?, plan.konto_der_regel(u).ok()?)))
        .collect()
}

/// A Rechnung under Istversteuerung that creates a Forderung: the tax of own turnover is not due
/// yet (§ 13 Abs. 1 Nr. 1 Buchst. b, § 16 Abs. 1 Satz 3 UStG). It goes to „Umsatzsteuer nicht fällig“
/// of its rate without a Meldedatum (no Voranmeldungs- and no Besteuerungszeitraum); its Soll
/// deciding day stays in `leistung_meldedatum` for the payment that makes it due (kb
/// jahresabschluss/abschlussbuchungen.md, Abschnitt 8, Istversteuerung Nummer 1 and 2).
/// `ist`: Istversteuerung on a deciding day.
pub fn nicht_faellig_buchen(plan: &Plan, zeilen: &mut [Line], ist: impl Fn(NaiveDate) -> bool) {
    let Ok(forderungen) = plan.konto_der_rolle("forderungen") else {
        return;
    };
    if !zeilen.iter().any(|z| z.konto == forderungen && z.seite == Seite::Soll) {
        return;
    }
    let paare = nicht_faellig(plan);
    for z in zeilen {
        let Some(md) = z
            .meldedatum
            .filter(|d| z.rolle == Some(Rolle::Steuer) && !z.bei_zahlung && ist(*d))
        else {
            continue;
        };
        let eigene = z
            .steuerschluessel
            .as_deref()
            .and_then(|k| plan.regel(k).ok())
            .is_some_and(|r| r.eigene_steuer());
        if let Some((nf, _)) = paare.iter().find(|(_, u)| **u == z.konto).filter(|_| eigene) {
            z.konto = nf.clone();
            z.leistung_meldedatum = Some(md);
            z.meldedatum = None;
        }
    }
}

/// A Buchung to post.
pub struct Neu {
    pub betrieb: Uuid,
    pub datum: NaiveDate,
    pub text: String,
    pub zeilen: Vec<Line>,
    pub belege: Vec<Uuid>,
    pub vorgang: Option<Uuid>,
    pub storno_von: Option<Uuid>,
    pub korrektur_von: Option<Uuid>,
    /// The capture it came from, so that a correction of the Belegdaten can book it again.
    pub erfassung: Option<Value>,
}

/// Posts a Buchung: every Konto in the Kontenplan, Soll equals Haben, at least one Beleg or
/// Eigenbeleg, a key the kind of Beleg allows; the number is the next of the Journal, gapless
/// because the Command holds the chain lock of the Mandant.
/// The Mandantenart a Konto is reserved to, by its SKR04 function: the Privatkonten and the
/// unentgeltliche Wertabgabe of an Einzelunternehmen (2101, 2131, 2181, 4640, 4630; the lists mark 2101 and
/// 2181 "nur Einzelunternehmen", Fußnote 22; the Wertabgabe of a company's asset is refused, verdict
/// 5c) and the Vollhafter blocks of a Personengesellschaft (2100, 2180 and their per-Gesellschafter
/// numbers 2 to 8; kb jahresabschluss/gliederung-bilanz-und-guv.md, verdict 11).
pub fn konto_nur_fuer(plan: &Plan, konto: &str) -> Option<&'static str> {
    let k = plan.konten.get(konto)?;
    let skr04 = if plan.version.kennung == KONTENRAHMEN {
        k.nummer.as_str()
    } else {
        k.skr04.as_deref().unwrap_or("")
    };
    if ["2101", "2131", "2181", "4640", "4630"].contains(&skr04) {
        return Some("natuerliche_person");
    }
    let (entnahme, einlage) = if plan.version.kennung == KONTENRAHMEN {
        ("210", "218")
    } else {
        ("180", "189")
    };
    let n = k.nummer.as_str();
    let block = |p: &str| n.len() == 4 && n.starts_with(p) && matches!(n.as_bytes()[3], b'0' | b'2'..=b'8');
    (block(entnahme) || block(einlage)).then_some("personengesellschaft")
}

async fn rechtsform_pruefen(ctx: &mut Ctx, plan: &Plan, zeilen: &[Line]) -> Result<(), Error> {
    let nur: Vec<(&str, &'static str)> = zeilen
        .iter()
        .filter_map(|z| Some((z.konto.as_str(), konto_nur_fuer(plan, &z.konto)?)))
        .collect();
    let Some(_) = nur.first() else { return Ok(()) };
    let art: String = sqlx::query_scalar("select mandantenart from mandant")
        .fetch_one(ctx.db())
        .await?;
    match nur.iter().find(|(_, a)| *a != art) {
        None => Ok(()),
        Some((konto, "natuerliche_person")) => Err(validation(
            format!("Konto {konto} belongs to an Einzelunternehmen: Privatkonten and the unentgeltliche Wertabgabe are not booked for this Mandant"),
            format!("Das Konto {konto} gehört zu einem Einzelunternehmen: Privatkonten und unentgeltliche Wertabgabe bucht dieses Produkt hier nicht."),
        )
        .next(if art == "personengesellschaft" {
            "Book private movements on the Konten of the Gesellschafter (gesellschafter.create)."
        } else {
            "That depends on your case. Decuma does not decide it. Book the private use or the payment by hand (buchung.post)."
        })
        .next_de(if art == "personengesellschaft" {
            "Buche private Vorgänge auf den Konten des Gesellschafters."
        } else {
            "Das hängt von deinem Fall ab. Decuma entscheidet das nicht. Buche die private Nutzung oder die Zahlung von Hand."
        })),
        Some((konto, _)) => Err(validation(
            format!("Konto {konto} is a Privatkonto of a Gesellschafter of a Personengesellschaft"),
            format!("Das Konto {konto} ist ein Privatkonto eines Gesellschafters einer Personengesellschaft."),
        )),
    }
}

/// Whether a Nachschuss is resolved, without Abandonrecht and expected to be paid is not in the books
/// (kb jahresabschluss/gliederung-bilanz-und-guv.md, "Kapitalrücklage und eingeforderte Nachschüsse in
/// beiden Kontenrahmen"): the first Buchung on the claim (SKR04 1299) asks for the
/// Gesellschafterbeschluss and is not posted without it.
async fn nachschuss_pruefen(ctx: &mut Ctx, plan: &Plan, neu: &Neu) -> Result<(), Error> {
    let Ok(konto) = plan.konto_der_regel("1299") else {
        return Ok(());
    };
    if !neu.zeilen.iter().any(|z| z.konto == konto)
        || neu
            .erfassung
            .as_ref()
            .is_some_and(|e| e.get("nachschuss_beschluss").is_some())
    {
        return Ok(());
    }
    let frueher: bool = sqlx::query_scalar(
        "select exists(select 1 from buchung b join buchungszeile l on l.buchung_id = b.id
          where b.betrieb_id = $1 and l.konto = $2 and b.storno_von is null
            and not exists (select 1 from buchung s where s.storno_von = b.id))",
    )
    .bind(neu.betrieb)
    .bind(&konto)
    .fetch_one(ctx.db())
    .await?;
    if frueher {
        return Ok(());
    }
    Err(validation(
        format!("Konto {konto} holds called-up Nachschüsse: the first Buchung on it needs the Gesellschafterbeschluss"),
        format!("Auf dem Konto {konto} stehen eingeforderte Nachschüsse: Die erste Buchung darauf braucht den Gesellschafterbeschluss."),
    )
    .next("Book it with buchung.post and nachschuss_beschluss { resolved_on, abandonrecht, payment_expected }.")
    .next_de("Gib den Tag des Gesellschafterbeschlusses an und bestätige, dass kein Abandonrecht besteht und mit der Zahlung zu rechnen ist."))
}

pub async fn buchen(ctx: &mut Ctx, plan: &Plan, mut neu: Neu) -> Result<(Uuid, i64), Error> {
    if neu.storno_von.is_none() {
        if neu.vorgang.is_some() {
            ctx.check_books_belege()?;
        }
        let mut ist = BTreeMap::new();
        for d in neu.zeilen.iter().filter_map(|z| z.meldedatum) {
            if let std::collections::btree_map::Entry::Vacant(e) = ist.entry(d) {
                e.insert(regeln::status(ctx, d).await?.ist);
            }
        }
        nicht_faellig_buchen(plan, &mut neu.zeilen, |d| ist[&d]);
    }
    if neu.zeilen.len() < 2 {
        return Err(validation(
            "a Buchung has at least two lines",
            "Eine Buchung hat mindestens zwei Zeilen.",
        ));
    }
    if neu.storno_von.is_none() {
        rechtsform_pruefen(ctx, plan, &neu.zeilen).await?;
        nachschuss_pruefen(ctx, plan, &neu).await?;
        let vorsteuer = vorsteuer_aus_rechnung(plan, &neu.zeilen);
        crate::reading::vorsteuer_ceiling(ctx, &neu.belege, neu.erfassung.as_ref(), vorsteuer).await?;
    }
    // A Kostenstelle named on a new line must exist and be active; a Storno keeps the original's.
    let ks: Vec<Uuid> = neu.zeilen.iter().filter_map(|z| z.kostenstelle_id).collect();
    if !ks.is_empty() && neu.storno_von.is_none() {
        let aktiv: Vec<Uuid> =
            sqlx::query_scalar("select id from kostenstelle where id = any($1) and archiviert_am is null")
                .bind(&ks)
                .fetch_all(ctx.db())
                .await?;
        if let Some(k) = ks.iter().find(|k| !aktiv.contains(k)) {
            return Err(validation(
                format!("Kostenstelle {k} does not exist or is archived"),
                format!("Die Kostenstelle {k} gibt es nicht oder sie ist archiviert."),
            )
            .next("Choose an active Kostenstelle (cost_center.list).")
            .next_de("Wähle eine aktive Kostenstelle."));
        }
    }
    for z in &neu.zeilen {
        if !plan.konten.contains_key(&z.konto) {
            return Err(validation(
                format!("Konto {} is not in the Kontenplan", z.konto),
                format!("Das Konto {} steht nicht im Kontenplan.", z.konto),
            )
            .next("Choose a Konto from chart_of_accounts.get, or add an own one with konto.create.")
            .next_de("Wähle ein Konto aus dem Kontenplan oder lege ein eigenes an."));
        }
        if z.betrag <= Betrag::ZERO || z.betrag.scale() > 2 {
            return Err(validation(
                format!("{} is no amount of a line: positive, at most two decimals", z.betrag),
                format!(
                    "{} ist kein Betrag einer Zeile: positiv, höchstens zwei Nachkommastellen.",
                    z.betrag
                ),
            ));
        }
    }
    let d = saldo(&neu.zeilen);
    if !d.is_zero() {
        let (kurz_en, kurz_de) = if d > Betrag::ZERO {
            ("Haben", "Haben")
        } else {
            ("Soll", "Soll")
        };
        return Err(validation(
            format!("Soll and Haben differ by {}; the {kurz_en} side is short", d.abs()),
            format!(
                "Soll und Haben weichen um {} ab; im {kurz_de} fehlt der Betrag.",
                DE.eur(d.abs())
            ),
        )
        .next(format!("Add {} on the {kurz_en} side or correct a line.", d.abs()))
        .next_de(format!(
            "Ergänze {} im {kurz_de} oder korrigiere eine Zeile.",
            DE.eur(d.abs())
        )));
    }
    // ja-wechsel-017 nr 3: a Saldenvortrag (9000 ff., no position) is the counter Konto of a
    // complete opening, never the balance of one Bankkonto alone (kb jahresabschluss/
    // jahreswechsel-eroeffnung-und-festschreibung.md, "Einstieg während des Geschäftsjahrs").
    let vortrag = |z: &Line| plan.konten.get(&z.konto).is_some_and(|k| k.art == "vortrag");
    if neu.storno_von.is_none() && neu.zeilen.iter().any(vortrag) {
        let bank: Vec<String> = sqlx::query_scalar("select konto from bankkonto where betrieb_id = $1")
            .bind(neu.betrieb)
            .fetch_all(ctx.db())
            .await?;
        let rolle = plan.konto_der_rolle("bank").ok();
        if neu
            .zeilen
            .iter()
            .filter(|z| !vortrag(z))
            .all(|z| bank.contains(&z.konto) || rolle.as_ref() == Some(&z.konto))
        {
            return Err(validation(
                "a Saldenvortrag of the Bankkonto alone leaves a balance on the Vortragskonto that no position shows",
                "Ein Vortrag nur des Bankkontos ließe auf dem Vortragskonto einen Saldo stehen, der in keinem Posten erscheint.",
            )
            .next("Take over all balances at the cut-off date against the Vortragskonto in one Buchung, or record the year from its start.")
            .next_de("Alle Salden zum Stichtag in einer Buchung gegen das Vortragskonto übernehmen oder das Jahr ab Beginn erfassen"));
        }
    }
    // The books start at the opening values (kb jahresabschluss/jahreswechsel-eroeffnung-und-
    // festschreibung.md): nothing is booked before the day of the first opening Buchung against the
    // Vortragskonto; a Saldenvortrag of a closed year does not count.
    if neu.storno_von.is_none() {
        let vk: Vec<String> = plan
            .konten
            .values()
            .filter(|k| k.art == "vortrag")
            .map(|k| k.nummer.clone())
            .collect();
        let eroeffnung: Option<NaiveDate> = sqlx::query_scalar(
            "select min(b.datum) from buchung b where b.betrieb_id = $1 and b.storno_von is null
               and (b.erfassung is null or b.erfassung -> 'saldenvortrag' is null)
               and not exists (select 1 from buchung s where s.storno_von = b.id)
               and exists (select 1 from buchungszeile l where l.buchung_id = b.id and l.konto = any($2))",
        )
        .bind(neu.betrieb)
        .bind(&vk)
        .fetch_one(ctx.db())
        .await?;
        if let Some(e) = eroeffnung.filter(|e| neu.datum < *e) {
            return Err(validation(
                format!("the books start with the opening values on {e}; a Buchung on {} lies before them", neu.datum),
                format!(
                    "Die Bücher beginnen mit den Eröffnungswerten am {}; eine Buchung am {} liegt davor.",
                    DE.tag(e),
                    DE.tag(neu.datum)
                ),
            )
            .next(format!("Book it on {e} or later; a year before belongs to the books kept outside Decuma, whose balances the opening values carry."))
            .next_de(format!("Buche zum {} oder später; ein früherer Zeitraum gehört zur Buchführung außerhalb von Decuma, deren Salden die Eröffnungswerte tragen.", DE.tag(e))));
        }
    }
    if neu.belege.is_empty() {
        return Err(ohne_beleg());
    }
    let eigen: Vec<bool> = sqlx::query_scalar("select eigenbeleg is not null from beleg where id = any($1)")
        .bind(&neu.belege)
        .fetch_all(ctx.db())
        .await?;
    if eigen.len() != neu.belege.len() {
        return Err(not_found("Beleg", "Diesen Beleg"));
    }
    if neu.storno_von.is_none() && eigen.iter().all(|e| *e) {
        for z in &neu.zeilen {
            if let Some(k) = &z.steuerschluessel {
                eigenbeleg_pruefen(plan, k)?;
            }
        }
    }
    let offen: BTreeSet<&str> = neu
        .zeilen
        .iter()
        .filter_map(|z| z.steuerschluessel.as_deref())
        .filter(|k| plan.regel(k).is_ok_and(|r| r.meldezeitraum == "offen"))
        .collect();
    if neu.storno_von.is_none() && !offen.is_empty() {
        let keys = offen.into_iter().collect::<Vec<_>>().join(", ");
        ctx.warn(
            "filing_period_open",
            &format!("For {keys} Decuma does not determine the Voranmeldungszeitraum; the line carries no deciding day, and the Meldung of its period asks you to file that period by hand."),
            &format!("Für {keys} bestimmt Decuma den Voranmeldungszeitraum nicht; die Zeile trägt keinen maßgeblichen Tag, und die Meldung ihres Zeitraums bittet dich, diesen Zeitraum von Hand abzugeben."),
        );
    }
    if neu.storno_von.is_none()
        && neu
            .zeilen
            .iter()
            .any(|z| z.steuerschluessel.as_deref() == Some(KLEINUNTERNEHMER))
    {
        crate::kleinunternehmer::sperre(ctx).await?;
        crate::kleinunternehmer::vorjahr_pruefen(ctx, neu.datum).await?;
    }
    // The year lock of Year-end 1 (crate::sperre); the warnings of a closed or prepared year.
    let berichtigung = crate::sperre::pruefen(ctx, neu.betrieb, neu.datum).await?;
    let anlagekonto = |z: &Line| {
        z.seite == Seite::Soll
            && plan
                .konten
                .get(&z.konto)
                .and_then(|k| k.position.as_deref())
                .is_some_and(|p| p.starts_with("aktiva.A."))
    };
    if neu.storno_von.is_none() && neu.zeilen.iter().any(anlagekonto) && !neu.zeilen.iter().any(vortrag) {
        ctx.warn(
            "asset_without_entry",
            "This Buchung goes to a Konto of the Anlagevermögen: create its entry in the Anlagenverzeichnis (asset.create, #/auswertungen/anlagen/neu).",
            "Diese Buchung geht auf ein Konto des Anlagevermögens: Lege den Eintrag im Anlagenverzeichnis an (#/auswertungen/anlagen/neu).",
        );
    }
    let nummer: i64 = sqlx::query_scalar("select coalesce(max(nummer), 0) + 1 from buchung where betrieb_id = $1")
        .bind(neu.betrieb)
        .fetch_one(ctx.db())
        .await?;
    let id = Uuid::new_v4();
    let mandant = ctx.target.id();
    let actor = actor_json(ctx)?;
    sqlx::query(
        "insert into buchung (mandant_id, id, betrieb_id, nummer, datum, text, storno_von, korrektur_von, vorgang_id,
           erfassung, erstellt_am, actor, berichtigung_id) values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13)",
    )
    .bind(mandant)
    .bind(id)
    .bind(neu.betrieb)
    .bind(nummer)
    .bind(neu.datum)
    .bind(&neu.text)
    .bind(neu.storno_von)
    .bind(neu.korrektur_von)
    .bind(neu.vorgang)
    .bind(&neu.erfassung)
    .bind(ctx.now)
    .bind(actor)
    .bind(berichtigung)
    .execute(ctx.db())
    .await?;
    // A correction keeps the open question on the difference to a payment (erfassung, "paid more than the invoice").
    if let Some(alt) = neu.korrektur_von {
        sqlx::query(
            "update rueckfrage set bezug = bezug || jsonb_build_object('over_payment_of', $2::text)
             where zustand = 'offen' and bezug->>'over_payment_of' = $1",
        )
        .bind(alt.to_string())
        .bind(id.to_string())
        .execute(ctx.db())
        .await?;
    }
    for (pos, z) in neu.zeilen.iter().enumerate() {
        sqlx::query(
            "insert into buchungszeile (mandant_id, buchung_id, pos, konto, seite, betrag, steuerschluessel,
               steuerschluessel_ab, rolle, meldedatum, bei_zahlung, leistung_meldedatum, kostenstelle_id)
             values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13)",
        )
        .bind(mandant)
        .bind(id)
        .bind(pos as i32 + 1)
        .bind(&z.konto)
        .bind(z.seite.as_str())
        .bind(z.betrag)
        .bind(&z.steuerschluessel)
        .bind(z.steuerschluessel_ab)
        .bind(z.rolle.map(Rolle::as_str))
        .bind(z.meldedatum)
        .bind(z.bei_zahlung)
        .bind(z.leistung_meldedatum)
        .bind(z.kostenstelle_id)
        .execute(ctx.db())
        .await?;
    }
    for b in &neu.belege {
        sqlx::query(
            "insert into buchung_beleg (mandant_id, buchung_id, beleg_id, hinzugefuegt_am) values ($1, $2, $3, $4)",
        )
        .bind(mandant)
        .bind(id)
        .bind(b)
        .bind(ctx.now)
        .execute(ctx.db())
        .await?;
    }
    let tage: Vec<NaiveDate> = neu.zeilen.iter().filter_map(|z| z.meldedatum).collect();
    for (meldung, ticket) in festgeschrieben(ctx, &tage).await? {
        let (en, de) = match ticket.as_str() {
            "" => (String::new(), String::new()),
            t => (format!(" with Transferticket {t}"), format!(" mit Transferticket {t}")),
        };
        ctx.warn(
            "period_already_filed",
            &format!("The day that decides the Meldezeitraum lies in {meldung}, already filed{en}; the Meldung now needs a Berichtigung."),
            &format!("Der maßgebliche Tag liegt in {meldung}, schon übermittelt{de}; die Meldung braucht jetzt eine Berichtigung."),
        );
    }
    ctx.emit(
        "buchung.posted",
        serde_json::json!({ "buchung_id": id, "nummer": nummer }),
    );
    Ok((id, nummer))
}

/// The festgeschriebenen Meldezeiträume (Filing 1: an accepted Übermittlung) that contain one of
/// the days, with the Transferticket of their newest transmitted version (empty: recorded without one).
pub(crate) async fn festgeschrieben(ctx: &mut Ctx, tage: &[NaiveDate]) -> Result<Vec<(String, String)>, Error> {
    if tage.is_empty() {
        return Ok(vec![]);
    }
    Ok(sqlx::query_as(
        "select distinct on (u.meldung) u.meldung, coalesce(e.transferticket, '')
         from uebermittelt t join uebermittlung u on u.id = t.uebermittlung_id
         join uebermittlung_ergebnis e on e.uebermittlung_id = u.id
         where u.meldungsart = 'umsatzsteuer_voranmeldung'
           and exists (select 1 from unnest($1::date[]) d where d between u.von and u.bis)
         order by u.meldung, u.version desc",
    )
    .bind(tage)
    .fetch_all(ctx.db())
    .await?)
}

pub(crate) fn ohne_beleg() -> Error {
    validation(
        "a Buchung without evidence: it cites no Beleg and no Eigenbeleg",
        "Eine Buchung ohne Nachweis: sie nennt keinen Beleg und keinen Eigenbeleg.",
    )
    .next("Give a Beleg or create an Eigenbeleg with a Begründung.")
    .next_de("Beleg angeben oder Eigenbeleg mit Begründung erstellen")
}

/// An Eigenbeleg is no invoice under §§ 14, 14a UStG: it allows only keys without Vorsteuer from
/// an invoice (rule data `eigenbeleg_zulaessig`, kb buchfuehrung/eigenbeleg.md).
pub(crate) fn eigenbeleg_pruefen(plan: &Plan, key: &str) -> Result<(), Error> {
    if plan.regel(key)?.eigenbeleg_zulaessig {
        return Ok(());
    }
    let erlaubt: Vec<_> = plan
        .schluessel
        .iter()
        .filter(|s| s.eigenbeleg_zulaessig && s.richtung == "eingang")
        .map(|s| s.schluessel.as_str())
        .collect();
    Err(validation(
        format!("an Eigenbeleg allows no Vorsteuer: Steuerschlüssel {key} needs an invoice"),
        format!("Ein Eigenbeleg erlaubt keinen Vorsteuerabzug: {key} braucht eine Rechnung."),
    )
    .next(format!(
        "Use a key without Vorsteuer or a reverse-charge key: {}; or give the invoice as Beleg.",
        erlaubt.join(", ")
    ))
    .next_de(format!(
        "Nimm einen Schlüssel ohne Vorsteuer oder mit Steuerschuld des Empfängers: {}; oder gib die Rechnung als Beleg an.",
        erlaubt.join(", ")
    )))
}

/// A key whose tax the recipient owes, booked on an Eigenbeleg: the Rechnung is no condition of the
/// deduction (Kennzahl 67), the base comes from the contract or an estimate (Abschnitt 13b.15
/// Abs. 2 und 3 UStAE, kb reverse-charge-eingangsleistungen.md); warned, never refused.
pub fn ohne_rechnung_warnen(regel: &SchluesselRegel) -> bool {
    regel.steuer_schuldet.as_deref() == Some("empfaenger") && regel.richtung == "eingang"
}

pub(crate) fn warnen_ohne_rechnung(ctx: &mut Ctx) {
    ctx.warn(
        "without_invoice",
        "There is no Rechnung for this Vorgang; the amount comes from the contract or an estimate. Add the Rechnung when it arrives.",
        "Zu diesem Vorgang liegt keine Rechnung vor; der Betrag stammt aus dem Vertrag oder ist geschätzt. Ergänze die Rechnung, sobald sie eingeht.",
    );
}

/// Writes an Eigenbeleg as a Beleg without pages, with the fields the GoBD name: a number assigned
/// here, date, amount, recipient, purpose, author and why no document from outside exists.
pub async fn eigenbeleg_anlegen(
    ctx: &mut Ctx,
    e: &EigenbelegEingabe,
    datum: NaiveDate,
    betrag: Betrag,
    vorgang: Option<Uuid>,
) -> Result<Uuid, Error> {
    for (feld, wert) in [
        ("begruendung", &e.begruendung),
        ("empfaenger", &e.empfaenger),
        ("zweck", &e.zweck),
    ] {
        if wert.trim().is_empty() {
            return Err(validation(
                format!("an Eigenbeleg needs {feld}"),
                format!("Ein Eigenbeleg braucht {feld}."),
            )
            .next("Say who received the payment, what it was for, and why no document from outside exists.")
            .next_de("Gib an, wer das Geld bekam, wofür und warum es keinen fremden Beleg gibt."));
        }
    }
    let n: i64 = sqlx::query_scalar("select count(*) + 1 from beleg where eigenbeleg is not null")
        .fetch_one(ctx.db())
        .await?;
    let inhalt = json!({
        "nummer": format!("EB-{n:05}"),
        "datum": datum,
        "betrag": betrag,
        "empfaenger": e.empfaenger,
        "zweck": e.zweck,
        "aussteller": crate::actor_text(&ctx.actor),
        "begruendung": e.begruendung,
    });
    neuer_beleg(ctx, &[], None, vorgang, None, &[], Some(&inhalt)).await
}

/// Inserts a Beleg with the next number of the Mandant.
pub async fn neuer_beleg(
    ctx: &mut Ctx,
    seiten: &[Vec<u8>],
    einlieferung: Option<Uuid>,
    vorgang: Option<Uuid>,
    dublette_von: Option<Uuid>,
    ersetzt: &[Uuid],
    eigenbeleg: Option<&Value>,
) -> Result<Uuid, Error> {
    let identitaet = match eigenbeleg {
        Some(e) => sha256(e.to_string().as_bytes()),
        None => sha256(&seiten.concat()),
    };
    let nummer: i64 = sqlx::query_scalar("select coalesce(max(nummer), 0) + 1 from beleg")
        .fetch_one(ctx.db())
        .await?;
    let id = Uuid::new_v4();
    sqlx::query(
        "insert into beleg (mandant_id, id, nummer, identitaet, seiten, einlieferung_id, vorgang_id, dublette_von,
           ersetzt, eigenbeleg, eingang_am) values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)",
    )
    .bind(ctx.target.id())
    .bind(id)
    .bind(nummer)
    .bind(identitaet)
    .bind(seiten)
    .bind(einlieferung)
    .bind(vorgang)
    .bind(dublette_von)
    .bind(ersetzt)
    .bind(eigenbeleg)
    .bind(ctx.now)
    .execute(ctx.db())
    .await?;
    Ok(id)
}

#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EigenbelegEingabe {
    /// Why no document from outside exists.
    #[serde(rename = "rationale")]
    pub begruendung: String,
    /// Who received the payment.
    pub empfaenger: String,
    /// What it was for.
    pub zweck: String,
}

// ---------- manual Buchung ----------

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum BetragIst {
    #[default]
    Netto,
    Brutto,
}

#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ZeileEingabe {
    pub konto: String,
    /// debit or credit.
    #[serde(rename = "side", alias = "seite")]
    pub seite: Seite,
    #[serde(rename = "amount")]
    pub betrag: Betrag,
    /// A base line: the tax lines are derived from it.
    #[serde(default)]
    pub steuerschluessel: Option<String>,
    /// Whether `amount` of a base line is netto (default) or brutto.
    #[serde(default, rename = "amount_is", alias = "betrag_ist")]
    pub betrag_ist: BetragIst,
    /// The tax as the invoice states it; computed when absent.
    #[serde(default)]
    pub steuer: Option<Betrag>,
    /// Reverse charge and Erwerb: whether the Vorsteuer is deductible (default yes).
    #[serde(default)]
    pub vorsteuer_abziehbar: Option<bool>,
    /// The Kostenstelle of the line.
    #[serde(default)]
    #[serde(rename = "cost_center_id")]
    pub kostenstelle_id: Option<Uuid>,
    /// Of several Belege of the Buchung the one this base line comes from: the Vorsteuer of its lines
    /// is then held against that E-Rechnung alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub beleg_id: Option<Uuid>,
}

#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ManuelleBuchung {
    #[serde(default)]
    pub betrieb_id: Option<Uuid>,
    #[serde(rename = "date")]
    pub datum: NaiveDate,
    pub text: String,
    #[serde(rename = "rows")]
    pub zeilen: Vec<ZeileEingabe>,
    /// The evidence: Belege of the Mandant.
    #[serde(default)]
    pub belege: Vec<Uuid>,
    /// Or an Eigenbeleg written by the product.
    #[serde(default)]
    pub eigenbeleg: Option<EigenbelegEingabe>,
    /// For the Meldezeitraum where the Belegdaten of the Beleg name none.
    #[serde(default)]
    pub leistungsdatum: Option<NaiveDate>,
    /// Vorsteuer: the day the invoice reached the Unternehmer, where invoice date and Eingang lie
    /// in different months (§ 15 Abs. 1 Satz 1 Nr. 1 UStG).
    #[serde(default)]
    pub rechnung_erhalten_am: Option<NaiveDate>,
    #[serde(default)]
    #[serde(rename = "case_id")]
    pub vorgang_id: Option<Uuid>,
    /// The answer to the question on the first Buchung on the claim of called-up Nachschüsse
    /// (SKR04 1299, SKR03 0839): the Gesellschafterbeschluss that calls them in.
    #[serde(default)]
    pub nachschuss_beschluss: Option<NachschussBeschluss>,
}

/// § 42 Abs. 2 GmbHG: the claim is shown as an asset only when the call-in is resolved, the
/// Gesellschafter have no Abandonrecht (§ 27 GmbHG) and payment can be expected.
#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NachschussBeschluss {
    /// The day of the Gesellschafterbeschluss.
    pub resolved_on: NaiveDate,
    /// The Gesellschafter may free themselves by abandoning their share (§ 27 GmbHG).
    pub abandonrecht: bool,
    pub payment_expected: bool,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "JournalGebucht")]
pub struct Gebucht {
    pub buchung_id: Uuid,
    #[serde(rename = "number")]
    pub nummer: i64,
}

/// The deciding days of a Beleg: Leistungsdatum and Belegdatum of its current Belegdaten (an
/// Eigenbeleg is no invoice, so it has no Rechnung date) and the day of its Eingang.
pub(crate) async fn belegtage(ctx: &mut Ctx, beleg: Uuid) -> Result<Tage, Error> {
    let felder: Option<Value> = sqlx::query_scalar(
        "select felder from belegdaten where beleg_id = $1 order by erfasst_am desc, nr desc limit 1",
    )
    .bind(beleg)
    .fetch_optional(ctx.db())
    .await?;
    let tag = |f: &str| {
        felder
            .as_ref()
            .and_then(|v| v[f]["wert"].as_str())
            .and_then(|s| s.parse().ok())
    };
    let (eigen, eingang): (bool, DateTime<Utc>) =
        sqlx::query_as("select eigenbeleg is not null, eingang_am from beleg where id = $1")
            .bind(beleg)
            .fetch_optional(ctx.db())
            .await?
            .ok_or_else(|| not_found("Beleg", "Diesen Beleg"))?;
    Ok(Tage {
        leistung: match tag("leistungsdatum") {
            Some(l) => Some(l),
            None => crate::rechnungsbesitz::supply_confirmed(ctx, beleg).await?,
        },
        rechnung: if eigen { None } else { tag("belegdatum") },
        erhalten: crate::rechnungsbesitz::bestaetigt(ctx, beleg).await?,
        eingang: Some(ctx.zeitzone().tag(eingang)),
    })
}

/// The Vorsteuer from an invoice (Kennzahl 66) among lines, a reduction negative.
fn vorsteuer_aus_rechnung(plan: &Plan, zeilen: &[Line]) -> Betrag {
    zeilen
        .iter()
        .filter(|z| z.rolle == Some(Rolle::Vorsteuer))
        .filter(|z| {
            let regel = z.steuerschluessel.as_deref().and_then(|k| plan.regel(k).ok());
            regel.is_some_and(|r| r.vorsteuer_aus_rechnung())
        })
        .map(|z| if z.seite == Seite::Soll { z.betrag } else { -z.betrag })
        .sum()
}

pub(crate) async fn manuell(ctx: &mut Ctx, p: ManuelleBuchung, korrektur_von: Option<Uuid>) -> Result<Gebucht, Error> {
    if !p.belege.is_empty() {
        ctx.check_books_belege()?;
    }
    if p.nachschuss_beschluss
        .as_ref()
        .is_some_and(|n| n.abandonrecht || !n.payment_expected)
    {
        return Err(validation(
            "a Nachschuss with an Abandonrecht or without an expected payment is not shown as a claim (§ 42 Abs. 2 GmbHG)",
            "Ein Nachschuss mit Abandonrecht oder ohne erwartete Zahlung wird nicht als Forderung gezeigt (§ 42 Abs. 2 GmbHG).",
        )
        .next("Do not book the call-in on the claim Konto.")
        .next_de("Die Einforderung nicht auf das Forderungskonto buchen"));
    }
    // Each Beleg named as evidence belongs to the case named, and passes the gate of its reading
    // (reading::flag_hold).
    for b in &p.belege {
        if let Some(v) = p.vorgang_id {
            beleg_im_vorgang(ctx, *b, v).await?;
        }
        let booking = crate::reading::Booking::Manual {
            datum: p.datum,
            zeilen: &p.zeilen,
        };
        if let Some(halt) = crate::reading::flag_hold(ctx, *b, booking, korrektur_von).await? {
            return Err(halt);
        }
    }
    let betrieb = betrieb(ctx, p.betrieb_id).await?;
    let plan = plan(ctx, betrieb, p.datum, true).await?;
    if let Some(halt) = crate::anlage::hold_manual(ctx, &p, &plan, korrektur_von).await? {
        return Err(halt);
    }
    if let Some(halt) = crate::reading::hold_date(ctx, p.vorgang_id, &p.belege).await? {
        return Err(halt);
    }
    let mut belege = p.belege.clone();
    let mut tage = Tage::default();
    if let Some(b) = belege.first() {
        tage = belegtage(ctx, *b).await?;
    }
    tage.leistung = p.leistungsdatum.or(tage.leistung);
    // The day given here, else the one confirmed for the Beleg (invoice_receipt.confirm).
    tage.erhalten = p.rechnung_erhalten_am.or(tage.erhalten);
    if p.eigenbeleg.is_some() {
        tage.rechnung = None;
    }
    let status = regeln::status(ctx, tage.leistung.unwrap_or(p.datum)).await?;
    let (status_einnahme, meldetag_einnahme) =
        crate::kleinunternehmer::status_umsatz(ctx, status, tage.leistung.unwrap_or(p.datum), None, korrektur_von)
            .await?;
    // Lines in order; a keyed line waits for the tax per invoice.
    let mut zeilen: Vec<Result<Line, usize>> = Vec::new();
    let mut teile: Vec<Teil> = Vec::new();
    for z in &p.zeilen {
        match &z.steuerschluessel {
            None => zeilen.push(Ok(Line {
                konto: z.konto.clone(),
                seite: z.seite,
                betrag: z.betrag,
                steuerschluessel: None,
                steuerschluessel_ab: None,
                rolle: None,
                meldedatum: None,
                bei_zahlung: false,
                leistung_meldedatum: None,
                kostenstelle_id: z.kostenstelle_id,
            })),
            Some(k) => {
                let regel = plan.regel(k)?;
                let status = if regel.richtung == "ausgang" {
                    status_einnahme
                } else {
                    status
                };
                let abziehbar = zulassen(regel, status, &plan.schluessel)?;
                let a = ableiten(
                    &plan,
                    &Basis {
                        konto: z.konto.clone(),
                        seite: z.seite,
                        betrag: z.betrag,
                        ist_brutto: z.betrag_ist == BetragIst::Brutto,
                        steuer: z.steuer,
                        schluessel: k.clone(),
                        vorsteuer_abziehbar: abziehbar && z.vorsteuer_abziehbar.unwrap_or(true),
                        kostenstelle_id: z.kostenstelle_id,
                    },
                    &Tage {
                        leistung: meldetag_einnahme
                            .filter(|_| regel.richtung == "ausgang")
                            .or(tage.leistung),
                        ..tage
                    },
                )?;
                zeilen.push(Err(teile.len()));
                teile.push(Teil {
                    schluessel: k.clone(),
                    ist_brutto: z.betrag_ist == BetragIst::Brutto,
                    getippt: z.steuer.is_some(),
                    betrag: z.betrag,
                    a,
                });
            }
        }
    }
    je_rechnung(&plan, &mut teile)?;
    // The lines that name their Beleg, per Beleg.
    let mut per_beleg: BTreeMap<Uuid, Betrag> = BTreeMap::new();
    let keyed = p.zeilen.iter().filter(|z| z.steuerschluessel.is_some());
    for (z, t) in keyed.zip(&teile) {
        if let Some(b) = z.beleg_id {
            if !p.belege.contains(&b) {
                return Err(validation(
                    "a line names a Beleg that the Buchung does not cite",
                    "Eine Zeile nennt einen Beleg, den die Buchung nicht nennt.",
                )
                .next("Add the Beleg to belege, or name one of them in the line.")
                .next_de("Nimm den Beleg in die Buchung auf oder nenne in der Zeile einen ihrer Belege."));
            }
            *per_beleg.entry(b).or_default() += vorsteuer_aus_rechnung(&plan, &t.a.zeilen);
        }
    }
    for (b, vorsteuer) in per_beleg {
        crate::reading::vorsteuer_ceiling(ctx, &[b], None, vorsteuer).await?;
    }
    let mut abgeleitet: Vec<Option<Vec<Line>>> = teile.into_iter().map(|t| Some(t.a.zeilen)).collect();
    let zeilen: Vec<Line> = zeilen
        .into_iter()
        .flat_map(|z| match z {
            Ok(z) => vec![z],
            Err(i) => abgeleitet[i].take().unwrap_or_default(),
        })
        .collect();
    if let Some(e) = &p.eigenbeleg {
        if !belege.is_empty() {
            return Err(validation(
                "give either belege or an eigenbeleg",
                "Gib entweder Belege oder einen Eigenbeleg an.",
            ));
        }
        for z in &zeilen {
            if let Some(k) = &z.steuerschluessel {
                eigenbeleg_pruefen(&plan, k)?;
            }
        }
        if zeilen
            .iter()
            .filter_map(|z| z.steuerschluessel.as_deref())
            .any(|k| plan.regel(k).is_ok_and(ohne_rechnung_warnen))
        {
            warnen_ohne_rechnung(ctx);
        }
        let betrag: Betrag = zeilen.iter().filter(|z| z.seite == Seite::Soll).map(|z| z.betrag).sum();
        belege.push(eigenbeleg_anlegen(ctx, e, p.datum, betrag, p.vorgang_id).await?);
    }
    let vorgang = match p.vorgang_id {
        Some(v) => Some(v),
        None => offener_vorgang(ctx, &p.belege).await?,
    };
    let (buchung_id, nummer) = buchen(
        ctx,
        &plan,
        Neu {
            betrieb,
            datum: p.datum,
            text: p.text.clone(),
            zeilen,
            belege,
            vorgang,
            storno_von: None,
            korrektur_von,
            erfassung: p
                .nachschuss_beschluss
                .as_ref()
                .map(|n| json!({ "nachschuss_beschluss": n })),
        },
    )
    .await?;
    if let Some(v) = vorgang {
        crate::eingang::als_gebucht(ctx, v).await?;
    }
    Ok(Gebucht { buchung_id, nummer })
}

/// A Beleg is booked into the case it belongs to: a case that holds a Beleg of its own takes no
/// Beleg of another case (or of none), so a Buchung of that case never cites a document it was not
/// proposed and checked with. A case without a Beleg (a Bankumsatz whose Beleg follows) takes the
/// Beleg that arrives. A Beleg that does not exist is left to the caller's own refusal.
pub async fn beleg_im_vorgang(ctx: &mut Ctx, beleg: Uuid, vorgang: Uuid) -> Result<(), Error> {
    let Some(eigener) = sqlx::query_scalar::<_, Option<Uuid>>("select vorgang_id from beleg where id = $1")
        .bind(beleg)
        .fetch_optional(ctx.db())
        .await?
    else {
        return Ok(());
    };
    let andere: bool = sqlx::query_scalar("select exists(select 1 from beleg where vorgang_id = $1 and id <> $2)")
        .bind(vorgang)
        .bind(beleg)
        .fetch_one(ctx.db())
        .await?;
    if eigener == Some(vorgang) || !andere {
        return Ok(());
    }
    let e = validation(
        "this Beleg belongs to another case than the one named: the case holds a Beleg of its own",
        "Dieser Beleg gehört zu einem anderen Vorgang als dem genannten: der Vorgang hat einen eigenen Beleg.",
    );
    Err(match eigener {
        Some(v) => e
            .next(format!(
                "Book the Beleg in its own case (case_id {v}), or leave case_id out."
            ))
            .next_de(format!(
                "Buche den Beleg in seinem eigenen Vorgang ({v}) oder lass den Vorgang weg."
            )),
        None => e
            .next("Leave case_id out, or book the Beleg of that case.")
            .next_de("Lass den Vorgang weg oder buche den Beleg dieses Vorgangs."),
    })
}

/// A Buchung that cites the Beleg of one open Vorgang books that Vorgang (found by the scenario
/// runs; also the Eröffnungsbilanz, api-run H2): that Vorgang, if exactly one.
pub async fn offener_vorgang(ctx: &mut Ctx, belege: &[Uuid]) -> Result<Option<Uuid>, Error> {
    if belege.is_empty() {
        return Ok(None);
    }
    let offen: Vec<Uuid> = sqlx::query_scalar(
        "select distinct v.id from beleg b join vorgang v on v.id = b.vorgang_id
          where b.id = any($1) and v.zustand not in ('gebucht', 'erledigt_ohne_buchung')",
    )
    .bind(belege)
    .fetch_all(ctx.db())
    .await?;
    Ok((offen.len() == 1).then(|| offen[0]))
}

/// The manual Buchung of the Profi-Ansicht.
pub struct Buchen;

impl Command for Buchen {
    const NAME: &'static str = "buchung.post";
    const DESCRIPTION: &'static str = "Post a manual Buchung: lines with Konto, Soll or Haben and amount; a line with a Steuerschlüssel gets its tax lines derived. Cites Belege or writes an Eigenbeleg. A payment the bank statement shows is booked from its Bankumsatz instead (bank_transaction.assign, or bank_transaction.clarify when it has no Beleg); warnings name an open Bankumsatz of the same amount and a period already filed.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    const BOOKS_BELEGE: bool = true;
    type Payload = ManuelleBuchung;
    type Output = Gebucht;
    /// The sum of the Soll lines as typed.
    fn betrag(p: &ManuelleBuchung) -> Option<Betrag> {
        Some(
            p.zeilen
                .iter()
                .filter(|z| z.seite == Seite::Soll)
                .map(|z| z.betrag)
                .sum(),
        )
    }
    async fn handle(p: ManuelleBuchung, ctx: &mut Ctx) -> Result<Gebucht, Error> {
        let g = manuell(ctx, p, None).await?;
        crate::abgleich::open_bank_transaction_warn(ctx, g.buchung_id).await?;
        Ok(g)
    }
}

// ---------- Storno and Korrektur ----------

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BuchungId {
    pub buchung_id: Uuid,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Storniert {
    pub storno_id: Uuid,
    #[serde(rename = "number")]
    pub nummer: i64,
    #[serde(rename = "case_id")]
    pub vorgang_id: Option<Uuid>,
    #[serde(rename = "case_state")]
    pub vorgang_zustand: Option<String>,
}

type ZeileRow = (
    String,
    String,
    Betrag,
    Option<String>,
    Option<NaiveDate>,
    Option<String>,
    Option<NaiveDate>,
    bool,
    Option<NaiveDate>,
    Option<Uuid>,
);

/// Writes the full reversal of a Buchung as a Buchung of its own and returns its Vorgang to the
/// state before. A Buchung is reversed at most once; a Storno is not reversed.
/// The lines of a Storno: each line on the other side. The reversal keeps the key, its version and
/// the deciding day of each line, so it cancels the original in the original's Meldezeitraum.
pub fn storno(zeilen: Vec<Line>) -> Vec<Line> {
    zeilen
        .into_iter()
        .map(|z| Line {
            seite: z.seite.gegen(),
            ..z
        })
        .collect()
}

pub async fn stornieren(ctx: &mut Ctx, id: Uuid) -> Result<Storniert, Error> {
    stornieren_am(ctx, id, None).await
}

/// A Storno whose lines decide on `am` instead of the original's days: a change of the base
/// (§ 17 Abs. 1 Satz 8 UStG) counts in the period it happens in (kb storno-und-14c.md, Fall a).
pub(crate) async fn stornieren_am(ctx: &mut Ctx, id: Uuid, am: Option<NaiveDate>) -> Result<Storniert, Error> {
    stornieren_mit(ctx, id, am, None).await
}

/// A Storno dated on `datum` instead of today: the Anpassung of an Abschlussbuchung and the
/// replaced Saldenvortrag belong to the year of what they reverse (Year-end 1).
pub async fn stornieren_zum(ctx: &mut Ctx, id: Uuid, datum: NaiveDate) -> Result<Storniert, Error> {
    stornieren_mit(ctx, id, None, Some(datum)).await
}

async fn stornieren_mit(
    ctx: &mut Ctx,
    id: Uuid,
    am: Option<NaiveDate>,
    datum: Option<NaiveDate>,
) -> Result<Storniert, Error> {
    let row: Option<(Uuid, i64, Option<Uuid>, Option<Uuid>)> =
        sqlx::query_as("select betrieb_id, nummer, storno_von, vorgang_id from buchung where id = $1")
            .bind(id)
            .fetch_optional(ctx.db())
            .await?;
    let (betrieb, nummer, storno_von, vorgang) = row.ok_or_else(|| not_found("Buchung", "Diese Buchung"))?;
    if storno_von.is_some() {
        return Err(Error::new(
            Code::Conflict,
            format!("Buchung {nummer} is a Storno; a Storno is not reversed"),
        )
        .de(format!(
            "Buchung {nummer} ist ein Storno; ein Storno wird nicht storniert."
        ))
        .next("Book the entry anew instead.")
        .next_de("Buche den Vorgang stattdessen neu."));
    }
    crate::gutschrift::storno_guard(ctx, id).await?;
    let schon: Option<i64> = sqlx::query_scalar("select nummer from buchung where storno_von = $1")
        .bind(id)
        .fetch_optional(ctx.db())
        .await?;
    if let Some(s) = schon {
        return Err(Error::new(
            Code::Conflict,
            format!("Buchung {nummer} is already reversed by Storno {s}"),
        )
        .de(format!("Buchung {nummer} ist schon durch Storno {s} storniert."))
        .next(format!("Nothing to do; read Buchung {s}, or book anew."))
        .next_de(format!("Nichts zu tun; sieh dir Buchung {s} an oder buche neu.")));
    }
    let zeilen: Vec<ZeileRow> = sqlx::query_as(
        "select konto, seite, betrag, steuerschluessel, steuerschluessel_ab, rolle, meldedatum, bei_zahlung,
                leistung_meldedatum, kostenstelle_id
         from buchungszeile where buchung_id = $1 order by pos",
    )
    .bind(id)
    .fetch_all(ctx.db())
    .await?;
    let belege: Vec<Uuid> =
        sqlx::query_scalar("select beleg_id from buchung_beleg where buchung_id = $1 order by hinzugefuegt_am")
            .bind(id)
            .fetch_all(ctx.db())
            .await?;
    let heute = ctx.heute();
    let plan = plan(ctx, betrieb, heute, true).await?;
    let zeilen = storno(
        zeilen
            .into_iter()
            .map(|(konto, seite, betrag, s, ab, rolle, md, bz, lmd, ks)| Line {
                konto,
                seite: Seite::parse(&seite),
                betrag,
                steuerschluessel: s,
                steuerschluessel_ab: ab,
                rolle: rolle.as_deref().and_then(Rolle::parse),
                meldedatum: md.map(|d| am.unwrap_or(d)),
                bei_zahlung: bz,
                leistung_meldedatum: lmd,
                kostenstelle_id: ks,
            })
            .collect(),
    );
    let (storno_id, snummer) = buchen(
        ctx,
        &plan,
        Neu {
            betrieb,
            datum: datum.unwrap_or(heute),
            text: format!("Storno von Buchung {nummer}"),
            zeilen,
            belege,
            vorgang,
            storno_von: Some(id),
            korrektur_von: None,
            erfassung: None,
        },
    )
    .await?;
    crate::eingang::reopen_own_cases(ctx, id, nummer).await?;
    crate::eingang::reopen_settled(ctx, id).await?;
    let mut vorgang_zustand = None;
    if let Some(v) = vorgang {
        vorgang_zustand = Some(
            sqlx::query_scalar(
                "update vorgang set zustand = coalesce(vorher, 'vorgeschlagen'), vorher = null, gebucht_von = null,
                   gebucht_am = null, geaendert_am = $2 where id = $1 returning zustand",
            )
            .bind(v)
            .bind(ctx.now)
            .fetch_one(ctx.db())
            .await?,
        );
    }
    Ok(Storniert {
        storno_id,
        nummer: snummer,
        vorgang_id: vorgang,
        vorgang_zustand,
    })
}

pub struct Stornieren;

impl Command for Stornieren {
    const NAME: &'static str = "buchung.storno";
    const DESCRIPTION: &'static str = "Reverse a Buchung in full by a Storno of its own; its case returns to the state before (this is also \"Rückgängig\").";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = BuchungId;
    type Output = Storniert;
    async fn handle(p: BuchungId, ctx: &mut Ctx) -> Result<Storniert, Error> {
        let s = stornieren(ctx, p.buchung_id).await?;
        crate::eingang::end_over_payment_questions(ctx, p.buchung_id).await?;
        crate::erfassung::geschenk_storno_hinweis(ctx, p.buchung_id).await?;
        Ok(s)
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
#[allow(clippy::large_enum_variant)] // a payload, parsed once per Command
pub enum Ersatz {
    Buchung(ManuelleBuchung),
    Erfassung(crate::erfassung::Erfassung),
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct KorrigierenPayload {
    pub buchung_id: Uuid,
    /// The replacement: a manual Buchung or a capture.
    pub neu: Ersatz,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "JournalKorrigiert")]
pub struct Korrigiert {
    pub storno_id: Uuid,
    pub buchung_id: Uuid,
}

pub struct Korrigieren;

impl Command for Korrigieren {
    const NAME: &'static str = "buchung.correct";
    const DESCRIPTION: &'static str = "Correct a Buchung: its Storno and the replacement in one transaction; when the replacement is refused nothing is written.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    const BOOKS_BELEGE: bool = true;
    type Payload = KorrigierenPayload;
    type Output = Korrigiert;
    async fn handle(p: KorrigierenPayload, ctx: &mut Ctx) -> Result<Korrigiert, Error> {
        let s = stornieren(ctx, p.buchung_id).await?;
        let buchung_id = match p.neu {
            Ersatz::Buchung(m) => {
                let neu = manuell(ctx, m, Some(p.buchung_id)).await?.buchung_id;
                crate::zahlung::nach_korrektur(ctx, p.buchung_id, neu).await?;
                neu
            }
            Ersatz::Erfassung(e) => crate::erfassung::erfassen(ctx, e, Some(p.buchung_id), None, None)
                .await
                .map_err(|e| e.nest("erfassung").nest("neu"))?
                .buchung_id
                .ok_or_else(|| {
                    validation(
                        "the replacement became a Rückfrage, not a Buchung",
                        "Der Ersatz wurde zur Rückfrage, nicht zur Buchung.",
                    )
                })?,
        };
        Ok(Korrigiert {
            storno_id: s.storno_id,
            buchung_id,
        })
    }
}

// ---------- reading the Journal ----------

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct Buchungszeile {
    pub pos: i32,
    pub konto: String,
    pub konto_bezeichnung: Option<String>,
    #[serde(rename = "side")]
    pub seite: Seite,
    #[serde(rename = "amount")]
    pub betrag: Betrag,
    pub steuerschluessel: Option<String>,
    pub steuerschluessel_version: Option<NaiveDate>,
    #[serde(rename = "role")]
    pub rolle: Option<Rolle>,
    /// The day that decides the Meldezeitraum.
    pub meldedatum: Option<NaiveDate>,
    // Internal: Books 2
    /// Posted at payment under Istversteuerung.
    pub bei_zahlung: bool,
    /// For a line posted at payment: the deciding day of the Rechnung under Soll.
    pub leistung_meldedatum: Option<NaiveDate>,
    #[serde(rename = "cost_center_id")]
    pub kostenstelle_id: Option<Uuid>,
    /// The Buchung is a Generalumkehr (imported, insert-only mark): this line counts as a minus
    /// on the other side in every Verkehrszahl (`verkehr`). Shown only when set.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub generalumkehr: bool,
}

/// The one rule for Verkehrszahlen of a line: (Soll, Haben). A line of a Generalumkehr counts as a
/// minus on the other side (kb datev-format-export-und-import.md, "Generalumkehr": same side as the
/// original, with a minus), so the totals go down and the balance moves as for the plain line.
/// The SuSa and every report, the account sheet, the audit export and the Umstieg read it.
pub fn verkehr(seite: Seite, betrag: Betrag, generalumkehr: bool) -> (Betrag, Betrag) {
    match (seite, generalumkehr) {
        (Seite::Soll, false) => (betrag, Betrag::ZERO),
        (Seite::Haben, false) => (Betrag::ZERO, betrag),
        (Seite::Soll, true) => (Betrag::ZERO, -betrag),
        (Seite::Haben, true) => (-betrag, Betrag::ZERO),
    }
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct BelegKurz {
    pub beleg_id: Uuid,
    #[serde(rename = "number")]
    pub nummer: i64,
    pub rechnungsnummer: Option<String>,
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct Buchung {
    pub buchung_id: Uuid,
    pub betrieb_id: Uuid,
    #[serde(rename = "number")]
    pub nummer: i64,
    #[serde(rename = "date")]
    pub datum: NaiveDate,
    pub text: String,
    /// buchung or storno.
    #[serde(rename = "kind")]
    pub art: String,
    pub storno_von: Option<Uuid>,
    pub storniert_durch: Option<Uuid>,
    pub korrektur_von: Option<Uuid>,
    pub korrigiert_durch: Option<Uuid>,
    #[serde(rename = "rows")]
    pub zeilen: Vec<Buchungszeile>,
    pub belege: Vec<BelegKurz>,
    #[serde(rename = "case_id")]
    pub vorgang_id: Option<Uuid>,
    #[serde(rename = "created_at")]
    pub erstellt_am: DateTime<Utc>,
    pub actor: Value,
    #[serde(rename = "rationale")]
    pub begruendung: Option<String>,
    pub soll: Betrag,
    pub haben: Betrag,
}

type BuchungRow = (
    Uuid,
    Uuid,
    i64,
    NaiveDate,
    String,
    Option<Uuid>,
    Option<Uuid>,
    Option<Uuid>,
    DateTime<Utc>,
    Value,
);

type ZeileVoll = (
    Uuid,
    i32,
    String,
    String,
    Betrag,
    Option<String>,
    Option<NaiveDate>,
    Option<String>,
    Option<NaiveDate>,
    bool,
    Option<NaiveDate>,
    Option<Uuid>,
    bool,
);

/// Every Buchung of the Mandant (or one) the Actor may read row by row, with lines, Belege and
/// the Begründung of the log: payroll rows only with "Sieht Lohn" (`richtlinie::lohn_verborgen`).
pub(crate) async fn buchungen(ctx: &mut Ctx, nur: Option<Uuid>) -> Result<Vec<Buchung>, Error> {
    let verborgen = decuma_mandant::richtlinie::lohn_verborgen(ctx).await?;
    let mut alle = alle_buchungen(ctx, nur.map(|id| vec![id])).await?;
    alle.retain(|b| !verborgen.contains_key(&b.buchung_id));
    Ok(alle)
}

/// Every Buchung of the Mandant (or those named), payroll included: only for what aggregates
/// them, or for ids the caller filtered already.
async fn alle_buchungen(ctx: &mut Ctx, nur: Option<Vec<Uuid>>) -> Result<Vec<Buchung>, Error> {
    let rows: Vec<BuchungRow> = sqlx::query_as(
        "select id, betrieb_id, nummer, datum, text, storno_von, korrektur_von, vorgang_id, erstellt_am, actor
         from buchung where ($1::uuid[] is null or id = any($1)) order by betrieb_id, nummer",
    )
    .bind(&nur)
    .fetch_all(ctx.db())
    .await?;
    let zeilen: Vec<ZeileVoll> = sqlx::query_as(
        "select buchung_id, pos, konto, seite, betrag, steuerschluessel, steuerschluessel_ab, rolle, meldedatum,
                bei_zahlung, leistung_meldedatum, kostenstelle_id,
                exists(select 1 from buchung_generalumkehr g where g.buchung_id = buchungszeile.buchung_id)
             from buchungszeile where ($1::uuid[] is null or buchung_id = any($1)) order by buchung_id, pos",
    )
    .bind(&nur)
    .fetch_all(ctx.db())
    .await?;
    let belege: Vec<(Uuid, Uuid, i64, Option<String>)> = sqlx::query_as(
        "select bb.buchung_id, b.id, b.nummer,
           (select d.felder->'rechnungsnummer'->>'wert' from belegdaten d where d.beleg_id = b.id
             order by d.erfasst_am desc, d.nr desc limit 1)
         from buchung_beleg bb join beleg b on b.id = bb.beleg_id
         where ($1::uuid[] is null or bb.buchung_id = any($1)) order by bb.hinzugefuegt_am, b.nummer",
    )
    .bind(&nur)
    .fetch_all(ctx.db())
    .await?;
    let log: Vec<(Option<String>, Option<String>, Option<String>)> = sqlx::query_as(
        "select result->>'buchung_id', result->>'storno_id', begruendung from command_log
         where begruendung is not null and (result ? 'buchung_id' or result ? 'storno_id')
           and ($1::text[] is null or result->>'buchung_id' = any($1) or result->>'storno_id' = any($1))",
    )
    .bind(nur.as_ref().map(|n| n.iter().map(Uuid::to_string).collect::<Vec<_>>()))
    .fetch_all(ctx.db())
    .await?;
    let mut begruendung: BTreeMap<String, String> = BTreeMap::new();
    for (b, s, g) in log {
        if let Some(g) = g {
            for id in [b, s].into_iter().flatten() {
                begruendung.entry(id).or_insert(g.clone());
            }
        }
    }
    let mut namen: BTreeMap<Uuid, BTreeMap<String, String>> = BTreeMap::new();
    let betriebe: BTreeSet<Uuid> = rows.iter().map(|r| r.1).collect();
    let heute = ctx.heute();
    for b in betriebe {
        let p = plan(ctx, b, heute, false).await?;
        namen.insert(b, p.konten.into_iter().map(|(k, v)| (k, v.bezeichnung)).collect());
    }
    // Over every Buchung, not only those read: the Storno of one Buchung is another row.
    let verweise: Vec<(Option<Uuid>, Option<Uuid>, Uuid)> = sqlx::query_as(
        "select storno_von, korrektur_von, id from buchung where storno_von is not null or korrektur_von is not null",
    )
    .fetch_all(ctx.db())
    .await?;
    let storniert: BTreeMap<Uuid, Uuid> = verweise.iter().filter_map(|(s, _, id)| s.map(|s| (s, *id))).collect();
    let korrigiert: BTreeMap<Uuid, Uuid> = verweise.iter().filter_map(|(_, k, id)| k.map(|k| (k, *id))).collect();
    // By Buchung once, not a scan of every line per Buchung (#226).
    let mut zeilen_von: std::collections::HashMap<Uuid, Vec<&ZeileVoll>> = Default::default();
    for z in &zeilen {
        zeilen_von.entry(z.0).or_default().push(z);
    }
    let mut belege_von: std::collections::HashMap<Uuid, Vec<BelegKurz>> = Default::default();
    for (b, beleg_id, nummer, rn) in belege {
        belege_von.entry(b).or_default().push(BelegKurz {
            beleg_id,
            nummer,
            rechnungsnummer: rn,
        });
    }
    let mut out = Vec::new();
    for (id, betrieb_id, nummer, datum, text, storno_von, korrektur_von, vorgang_id, erstellt_am, actor) in rows {
        let z: Vec<Buchungszeile> = zeilen_von
            .get(&id)
            .into_iter()
            .flatten()
            .map(
                |(_, pos, konto, seite, betrag, s, ab, rolle, md, bz, lmd, ks, gu)| Buchungszeile {
                    pos: *pos,
                    konto_bezeichnung: namen.get(&betrieb_id).and_then(|n| n.get(konto)).cloned(),
                    konto: konto.clone(),
                    seite: Seite::parse(seite),
                    betrag: *betrag,
                    steuerschluessel: s.clone(),
                    steuerschluessel_version: *ab,
                    rolle: rolle.as_deref().and_then(Rolle::parse),
                    meldedatum: *md,
                    bei_zahlung: *bz,
                    leistung_meldedatum: *lmd,
                    kostenstelle_id: *ks,
                    generalumkehr: *gu,
                },
            )
            .collect();
        let soll = z.iter().filter(|z| z.seite == Seite::Soll).map(|z| z.betrag).sum();
        let haben = z.iter().filter(|z| z.seite == Seite::Haben).map(|z| z.betrag).sum();
        out.push(Buchung {
            buchung_id: id,
            betrieb_id,
            nummer,
            datum,
            text,
            art: if storno_von.is_some() { "storno" } else { "buchung" }.into(),
            storno_von,
            storniert_durch: storniert.get(&id).copied(),
            korrektur_von,
            korrigiert_durch: korrigiert.get(&id).copied(),
            zeilen: z,
            belege: belege_von.remove(&id).unwrap_or_default(),
            vorgang_id,
            erstellt_am,
            actor,
            begruendung: begruendung.get(&id.to_string()).cloned(),
            soll,
            haben,
        });
    }
    Ok(out)
}

pub struct Lesen;

impl Command for Lesen {
    const NAME: &'static str = "buchung.get";
    const DESCRIPTION: &'static str =
        "Read a Buchung: its lines, who booked it and why, its Storno and Korrektur, its Belege.";
    const KIND: Kind = Kind::Query;
    type Payload = BuchungId;
    type Output = Buchung;
    async fn handle(p: BuchungId, ctx: &mut Ctx) -> Result<Buchung, Error> {
        betrieb(ctx, None).await?;
        buchungen(ctx, Some(p.buchung_id))
            .await?
            .pop()
            .ok_or_else(|| not_found("Buchung", "Diese Buchung"))
    }
}

/// A row of the Journal list: a Buchung with what the list filters and searches by.
#[derive(Serialize, schemars::JsonSchema)]
pub struct JournalZeile {
    #[serde(flatten)]
    pub buchung: Buchung,
    /// The Konten of its lines (the filter `konto` matches any of them).
    pub konto: Vec<String>,
    /// Amounts, Beleg numbers and Rechnungsnummern, for the text search.
    #[serde(rename = "search_text")]
    pub suchtext: String,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Journal {
    #[serde(flatten)]
    pub liste: Liste<JournalZeile>,
    /// Over every filtered Buchung; with a Konto filter over the lines of those Konten.
    pub soll: Betrag,
    pub haben: Betrag,
    pub saldo: Betrag,
}

const JOURNAL: Spalten = Spalten {
    text: &["text", "search_text"],
    datum: Some("date"),
    kategorien: &["konto", "betrieb_id", "kind"],
    sortierbar: &["number", "date"],
    csv: Some(&[
        "number",
        "date",
        "text",
        "pos",
        "konto",
        "konto_bezeichnung",
        "page",
        "amount",
        "steuerschluessel",
        "role",
        "meldedatum",
        "belege",
    ]),
};

/// One CSV row per Buchungszeile.
#[derive(Serialize)]
struct CsvZeile {
    nummer: i64,
    datum: NaiveDate,
    text: String,
    pos: i32,
    konto: String,
    konto_bezeichnung: Option<String>,
    seite: Seite,
    betrag: Betrag,
    steuerschluessel: Option<String>,
    rolle: Option<Rolle>,
    meldedatum: Option<NaiveDate>,
    belege: String,
    betrieb_id: Uuid,
    art: String,
    suchtext: String,
}

pub struct JournalListe;

fn journal_zeile(b: Buchung) -> JournalZeile {
    let mut such: Vec<String> = b.zeilen.iter().map(|z| z.betrag.to_string()).collect();
    such.extend(b.belege.iter().map(|x| x.nummer.to_string()));
    such.extend(b.belege.iter().filter_map(|x| x.rechnungsnummer.clone()));
    JournalZeile {
        konto: b.zeilen.iter().map(|z| z.konto.clone()).collect(),
        suchtext: such.join(" "),
        buchung: b,
    }
}

/// One page of the Journal, filtered, sorted, counted and summed in the database, with the same
/// rows, order and sums as the list in memory: payroll hidden from who may not see it, the filters
/// konto (any line), betrieb_id and kind, the time range, sorting by number or date with the order
/// of the Journal (Betrieb, number) between equal values.
async fn journal_seite(q: Listenabfrage, ctx: &mut Ctx) -> Result<Journal, Error> {
    q.auswahl::<Value>(&[], &JOURNAL)?;
    let verborgen: Vec<Uuid> = decuma_mandant::richtlinie::lohn_verborgen(ctx)
        .await?
        .into_keys()
        .collect();
    let konto = q.filter.get("konto").cloned();
    let betriebe: Option<Vec<Uuid>> = q
        .filter
        .get("betrieb_id")
        .map(|v| v.iter().filter_map(|b| b.parse().ok()).collect());
    let art = q.filter.get("kind").cloned();
    const WO: &str =
        "not (b.id = any($1)) and ($2::date is null or b.datum >= $2) and ($3::date is null or b.datum <= $3)
        and ($4::text[] is null or b.id = any(array(select k.buchung_id from buchungszeile k where k.konto = any($4))))
        and ($5::uuid[] is null or b.betrieb_id = any($5))
        and ($6::text[] is null or (case when b.storno_von is null then 'buchung' else 'storno' end) = any($6))";
    let ordnung = match q.sortierung.as_deref() {
        None => "b.betrieb_id, b.nummer",
        Some("number") => "b.nummer, b.betrieb_id",
        Some("-number") => "b.nummer desc, b.betrieb_id",
        Some("date") => "b.datum, b.betrieb_id, b.nummer",
        _ => "b.datum desc, b.betrieb_id, b.nummer",
    };
    let pro_seite = q.pro_seite.unwrap_or(50).clamp(1, 500);
    let seite = q.seite.unwrap_or(1).max(1);
    let (gesamt, alle): (i64, i64) = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "select count(*) filter (where {WO}), count(*) filter (where not (b.id = any($1))) from buchung b"
    )))
    .bind(&verborgen)
    .bind(q.von)
    .bind(q.bis)
    .bind(&konto)
    .bind(&betriebe)
    .bind(&art)
    .fetch_one(ctx.db())
    .await?;
    let (soll, haben): (Betrag, Betrag) = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "select coalesce(sum(z.betrag) filter (where z.seite = 'soll'), 0), coalesce(sum(z.betrag) filter (where z.seite = 'haben'), 0)
         from buchung b join buchungszeile z on z.buchung_id = b.id
         where {WO} and ($4::text[] is null or z.konto = any($4))"
    )))
    .bind(&verborgen)
    .bind(q.von)
    .bind(q.bis)
    .bind(&konto)
    .bind(&betriebe)
    .bind(&art)
    .fetch_one(ctx.db())
    .await?;
    let ids: Vec<Uuid> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "select b.id from buchung b where {WO} order by {ordnung} limit $7 offset $8"
    )))
    .bind(&verborgen)
    .bind(q.von)
    .bind(q.bis)
    .bind(&konto)
    .bind(&betriebe)
    .bind(&art)
    .bind(i64::from(pro_seite))
    .bind(i64::from(seite - 1) * i64::from(pro_seite))
    .fetch_all(ctx.db())
    .await?;
    let mut gelesen: BTreeMap<Uuid, Buchung> = alle_buchungen(ctx, Some(ids.clone()))
        .await?
        .into_iter()
        .map(|b| (b.buchung_id, b))
        .collect();
    Ok(Journal {
        liste: Liste {
            zeilen: ids
                .iter()
                .filter_map(|id| gelesen.remove(id))
                .map(journal_zeile)
                .collect(),
            gesamt: gesamt as usize,
            alle: alle as usize,
            seite,
            pro_seite,
            csv: None,
            datei: None,
        },
        soll,
        haben,
        saldo: soll - haben,
    })
}

impl Command for JournalListe {
    const NAME: &'static str = "journal.list";
    const DESCRIPTION: &'static str = "The Journal: Buchungen with their lines, searchable over text, amounts and Beleg numbers, filtered by Konto, Betrieb (betrieb_id) and time; with the sums of Soll and Haben; CSV one row per line.";
    const KIND: Kind = Kind::Query;
    const COLUMNS: Option<&'static decuma_commands::liste::Spalten> = Some(&JOURNAL);
    type Payload = Listenabfrage;
    type Output = Journal;
    async fn handle(q: Listenabfrage, ctx: &mut Ctx) -> Result<Journal, Error> {
        betrieb(ctx, None).await?;
        // One page in the database; the text search and the export read every row (#226).
        if q.format == Format::Json && q.text.as_deref().is_none_or(|t| t.is_empty()) {
            return journal_seite(q, ctx).await;
        }
        let zeilen: Vec<JournalZeile> = buchungen(ctx, None).await?.into_iter().map(journal_zeile).collect();
        let konto_filter = q.filter.get("konto").cloned();
        let (_, idx) = q.auswahl(&zeilen, &JOURNAL)?;
        let (mut soll, mut haben) = (Betrag::ZERO, Betrag::ZERO);
        for i in &idx {
            for z in &zeilen[*i].buchung.zeilen {
                if konto_filter.as_ref().is_none_or(|k| k.contains(&z.konto)) {
                    match z.seite {
                        Seite::Soll => soll += z.betrag,
                        Seite::Haben => haben += z.betrag,
                    }
                }
            }
        }
        let liste = if q.format == Format::Csv {
            let csv: Vec<CsvZeile> = zeilen
                .iter()
                .flat_map(|j| {
                    let b = &j.buchung;
                    b.zeilen.iter().map(move |z| CsvZeile {
                        nummer: b.nummer,
                        datum: b.datum,
                        text: b.text.clone(),
                        pos: z.pos,
                        konto: z.konto.clone(),
                        konto_bezeichnung: z.konto_bezeichnung.clone(),
                        seite: z.seite,
                        betrag: z.betrag,
                        steuerschluessel: z.steuerschluessel.clone(),
                        rolle: z.rolle,
                        meldedatum: z.meldedatum,
                        belege: b
                            .belege
                            .iter()
                            .map(|x| x.nummer.to_string())
                            .collect::<Vec<_>>()
                            .join(" "),
                        betrieb_id: b.betrieb_id,
                        art: b.art.clone(),
                        suchtext: j.suchtext.clone(),
                    })
                })
                .collect();
            let l = q.anwenden(csv, &JOURNAL)?;
            let mut j = q.anwenden(zeilen, &JOURNAL)?;
            j.csv = l.csv;
            j
        } else {
            q.anwenden(zeilen, &JOURNAL)?
        };
        Ok(Journal {
            liste,
            soll,
            haben,
            saldo: soll - haben,
        })
    }
}

// ---------- Kontenplan and account sheet ----------

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct KontenplanPayload {
    #[serde(default)]
    pub betrieb_id: Option<Uuid>,
    /// Balances up to this day (default today).
    #[serde(default)]
    pub bis: Option<NaiveDate>,
    /// Only Konten whose number starts with it or whose name contains it (any case).
    #[serde(default)]
    pub query: Option<String>,
    /// Only Konten of this role (`vorsteuer`, `bank`, ...).
    #[serde(default)]
    pub role: Option<String>,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "JournalKlasse")]
pub struct Klasse {
    pub klasse: u8,
    #[serde(rename = "name")]
    pub bezeichnung: String,
    pub saldo: Betrag,
    pub konten: Vec<Konto>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Kontenplan {
    pub kontenrahmen: Version,
    pub klassen: Vec<Klasse>,
}

/// Names of the Kontenklassen, from the wording of §§ 266, 275 HGB.
fn klassenname(k: u8) -> &'static str {
    match k {
        0 => "Anlagevermögen",
        1 => "Umlaufvermögen",
        2 => "Eigenkapital",
        3 => "Rückstellungen und Verbindlichkeiten",
        4 => "Umsatzerlöse und sonstige betriebliche Erträge",
        5 => "Materialaufwand",
        6 => "Personalaufwand, Abschreibungen und sonstige betriebliche Aufwendungen",
        7 => "Finanzergebnis und Steuern",
        _ => "Vortragskonten",
    }
}

/// The day of the latest Saldenvortrag of a closed year up to `bis` (none: no limit): the opening values of the
/// books from that day on replace what they carry, so a balance counts the lines from it (§ 252 Abs. 1 Nr. 1
/// HGB). The same rule as `decuma_auswertung::Basis::bis`.
pub async fn eroeffnung(ctx: &mut Ctx, betrieb: Uuid, bis: Option<NaiveDate>) -> Result<Option<NaiveDate>, Error> {
    Ok(sqlx::query_scalar(
        "select max(b.datum) from buchung b where b.betrieb_id = $1 and b.storno_von is null
           and b.erfassung -> 'saldenvortrag' is not null and ($2::date is null or b.datum <= $2)",
    )
    .bind(betrieb)
    .bind(bis)
    .fetch_one(ctx.db())
    .await?)
}

async fn salden(
    ctx: &mut Ctx,
    betrieb: Uuid,
    von: Option<NaiveDate>,
    bis: Option<NaiveDate>,
) -> Result<BTreeMap<String, Betrag>, Error> {
    let von = match von {
        Some(v) => Some(v),
        None => eroeffnung(ctx, betrieb, bis).await?,
    };
    let rows: Vec<(String, Betrag)> = sqlx::query_as(
        "select z.konto, sum(case when z.seite = 'soll' then z.betrag else -z.betrag end)
         from buchungszeile z join buchung b on b.id = z.buchung_id
         where b.betrieb_id = $1 and ($2::date is null or b.datum >= $2) and ($3::date is null or b.datum <= $3)
         group by z.konto",
    )
    .bind(betrieb)
    .bind(von)
    .bind(bis)
    .fetch_all(ctx.db())
    .await?;
    Ok(rows.into_iter().collect())
}

pub struct KontenplanLesen;

impl Command for KontenplanLesen {
    const NAME: &'static str = "chart_of_accounts.get";
    const DESCRIPTION: &'static str = "The Kontenplan of a Betrieb grouped by Kontenklasse, with the balance of each Konto and class up to a day; query (number prefix or part of the name) and role narrow it to the Konten asked for (a class sums the Konten shown).";
    const KIND: Kind = Kind::Query;
    type Payload = KontenplanPayload;
    type Output = Kontenplan;
    async fn handle(p: KontenplanPayload, ctx: &mut Ctx) -> Result<Kontenplan, Error> {
        let betrieb = betrieb(ctx, p.betrieb_id).await?;
        let bis = p.bis.unwrap_or(ctx.heute());
        let plan = plan(ctx, betrieb, bis, false).await?;
        let salden = salden(ctx, betrieb, None, Some(bis)).await?;
        let mut klassen: BTreeMap<u8, Klasse> = BTreeMap::new();
        let q = p
            .query
            .as_deref()
            .map(|q| q.trim().to_lowercase())
            .filter(|q| !q.is_empty());
        for (_, mut k) in plan.konten {
            if q.as_deref()
                .is_some_and(|q| !k.nummer.starts_with(q) && !k.bezeichnung.to_lowercase().contains(q))
                || p.role.as_deref().is_some_and(|r| k.rolle.as_deref() != Some(r))
            {
                continue;
            }
            k.saldo = Some(salden.get(&k.nummer).copied().unwrap_or_default());
            let e = klassen.entry(k.klasse).or_insert_with(|| Klasse {
                klasse: k.klasse,
                bezeichnung: klassenname(k.klasse).into(),
                saldo: Betrag::ZERO,
                konten: vec![],
            });
            e.saldo += k.saldo.unwrap_or_default();
            e.konten.push(k);
        }
        Ok(Kontenplan {
            kontenrahmen: plan.version,
            klassen: klassen.into_values().collect(),
        })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BlattPayload {
    pub konto: String,
    #[serde(default)]
    pub betrieb_id: Option<Uuid>,
    #[serde(default)]
    pub von: Option<NaiveDate>,
    #[serde(default)]
    pub bis: Option<NaiveDate>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct BlattZeile {
    /// Absent on the neutral line of payroll ("Lohn <month>") for whoever lacks "Sieht Lohn".
    pub buchung_id: Option<Uuid>,
    #[serde(rename = "number")]
    pub nummer: Option<i64>,
    #[serde(rename = "date")]
    pub datum: NaiveDate,
    pub text: String,
    pub gegenkonten: Vec<String>,
    pub soll: Betrag,
    pub haben: Betrag,
    /// The running balance after this line, Soll minus Haben.
    pub saldo: Betrag,
    pub beleg_ids: Vec<Uuid>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Blatt {
    pub konto: Konto,
    #[serde(rename = "opening_balance", alias = "anfangssaldo")]
    pub anfangssaldo: Betrag,
    #[serde(rename = "rows")]
    pub zeilen: Vec<BlattZeile>,
    #[serde(rename = "closing_balance", alias = "endsaldo")]
    pub endsaldo: Betrag,
}

pub struct KontoBlatt;

impl Command for KontoBlatt {
    const NAME: &'static str = "konto.ledger_sheet";
    const DESCRIPTION: &'static str =
        "The account sheet of a Konto: opening balance, every Buchungszeile with the running balance, closing balance.";
    const KIND: Kind = Kind::Query;
    type Payload = BlattPayload;
    type Output = Blatt;
    async fn handle(p: BlattPayload, ctx: &mut Ctx) -> Result<Blatt, Error> {
        let betrieb = betrieb(ctx, p.betrieb_id).await?;
        let heute = ctx.heute();
        let plan = plan(ctx, betrieb, heute, false).await?;
        let konto = plan
            .konten
            .get(&p.konto)
            .cloned()
            .ok_or_else(|| not_found("Konto", "Dieses Konto"))?;
        // The sheet counts from the latest Saldenvortrag up to its end: the opening Buchung is its first
        // line and what it carries is not counted twice.
        let ab = eroeffnung(ctx, betrieb, p.bis).await?;
        let von = match (p.von, ab) {
            (Some(v), Some(a)) => Some(v.max(a)),
            (v, a) => v.or(a),
        };
        let anfangssaldo = match von {
            Some(v) => salden(ctx, betrieb, ab, v.pred_opt())
                .await?
                .get(&p.konto)
                .copied()
                .unwrap_or_default(),
            None => Betrag::ZERO,
        };
        let alle: Vec<Buchung> = alle_buchungen(ctx, None).await?;
        // Without "Sieht Lohn" the payroll lines of a payroll month and kind are one neutral line
        // with their sum on the payment day of the month's run (no text, Gegenkonto or Beleg), so
        // the balances stay those of the books and no person's amount stands alone.
        let verborgen = decuma_mandant::richtlinie::lohn_verborgen(ctx).await?;
        let mut lohn: BTreeMap<(NaiveDate, String), (NaiveDate, Betrag, Betrag)> = BTreeMap::new();
        let mut zeilen = vec![];
        for b in alle.iter().filter(|b| {
            b.betrieb_id == betrieb && von.is_none_or(|v| b.datum >= v) && p.bis.is_none_or(|x| b.datum <= x)
        }) {
            for z in b.zeilen.iter().filter(|z| z.konto == p.konto) {
                let (soll, haben) = verkehr(z.seite, z.betrag, z.generalumkehr);
                if let Some(l) = verborgen.get(&b.buchung_id) {
                    let s = lohn
                        .entry((l.monat, l.art.clone()))
                        .or_insert((l.tag, Betrag::ZERO, Betrag::ZERO));
                    s.1 += soll;
                    s.2 += haben;
                    continue;
                }
                let gegen: BTreeSet<String> = b
                    .zeilen
                    .iter()
                    .filter(|x| x.konto != p.konto)
                    .map(|x| x.konto.clone())
                    .collect();
                zeilen.push(BlattZeile {
                    buchung_id: Some(b.buchung_id),
                    nummer: Some(b.nummer),
                    datum: b.datum,
                    text: b.text.clone(),
                    gegenkonten: gegen.into_iter().collect(),
                    soll,
                    haben,
                    saldo: Betrag::ZERO,
                    beleg_ids: b.belege.iter().map(|x| x.beleg_id).collect(),
                });
            }
        }
        for ((monat, _), (datum, soll, haben)) in lohn {
            zeilen.push(BlattZeile {
                buchung_id: None,
                nummer: None,
                datum,
                text: format!("Lohn {}", monat.format("%Y-%m")),
                gegenkonten: vec![],
                soll,
                haben,
                saldo: Betrag::ZERO,
                beleg_ids: vec![],
            });
        }
        zeilen.sort_by_key(|z| (z.datum, z.nummer));
        let mut s = anfangssaldo;
        for z in &mut zeilen {
            s += z.soll - z.haben;
            z.saldo = s;
        }
        Ok(Blatt {
            konto,
            anfangssaldo,
            endsaldo: s,
            zeilen,
        })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct KontoNeu {
    #[serde(default)]
    pub betrieb_id: Option<Uuid>,
    /// Four digits, the first is the Kontenklasse; or a Personenkonto of five digits (Debitoren
    /// 10000-69999, aktiv; Kreditoren 70000-99999, passiv).
    #[serde(rename = "number")]
    pub nummer: String,
    /// aktiv, passiv, eigenkapital, ertrag, aufwand or steuer.
    #[serde(rename = "kind")]
    pub art: String,
    #[serde(rename = "name")]
    pub bezeichnung: String,
}

/// The Kontenklassen a kind of Konto may lie in (the class structure of the standard chart, kb
/// accounting/kontenrahmen-skr04.md).
fn klassen_der_art(art: &str) -> Option<&'static [u8]> {
    Some(match art {
        "aktiv" => &[0, 1],
        "eigenkapital" => &[2],
        "passiv" => &[3],
        "steuer" => &[1, 3],
        "ertrag" => &[4, 7],
        "aufwand" => &[5, 6, 7],
        _ => return None,
    })
}

pub struct KontoAnlegen;

impl Command for KontoAnlegen {
    const NAME: &'static str = "konto.create";
    const DESCRIPTION: &'static str = "Add an own Konto to the Kontenplan of a Betrieb: four digits inside the Kontenklasse of its kind; it cannot shadow a Konto of the Kontenrahmen.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = KontoNeu;
    type Output = Konto;
    async fn handle(p: KontoNeu, ctx: &mut Ctx) -> Result<Konto, Error> {
        let betrieb = betrieb(ctx, p.betrieb_id).await?;
        let Some(klassen) = klassen_der_art(&p.art) else {
            return Err(validation(
                format!("{} is no kind of Konto", p.art),
                format!("{} ist keine Kontoart.", p.art),
            )
            .next("Use aktiv, passiv, eigenkapital, ertrag, aufwand or steuer.")
            .next_de("Nimm aktiv, passiv, eigenkapital, ertrag, aufwand oder steuer."));
        };
        if !(p.nummer.len() == 4 || p.nummer.len() == 5) || !p.nummer.chars().all(|c| c.is_ascii_digit()) {
            return Err(validation(
                format!(
                    "{} is no Kontonummer: four digits, or five for a Personenkonto",
                    p.nummer
                ),
                format!(
                    "{} ist keine Kontonummer: vier Ziffern, fünf für ein Personenkonto.",
                    p.nummer
                ),
            ));
        }
        let k = klasse(&p.nummer);
        // A Personenkonto: Debitoren are aktiv, Kreditoren passiv (kb jahresabschluss/
        // gliederung-bilanz-und-guv.md, Personenkonten).
        let person = p.nummer.len() == 5;
        let debitor = p.nummer.as_str() < "70000";
        if person && p.art != if debitor { "aktiv" } else { "passiv" } {
            return Err(validation(
                format!(
                    "{} is a Personenkonto of a {}: kind {}",
                    p.nummer,
                    if debitor { "Debitor" } else { "Kreditor" },
                    if debitor { "aktiv" } else { "passiv" }
                ),
                format!(
                    "{} ist ein Personenkonto eines {}: Art {}.",
                    p.nummer,
                    if debitor { "Debitors" } else { "Kreditors" },
                    if debitor { "aktiv" } else { "passiv" }
                ),
            ));
        }
        if !person && !klassen.contains(&k) {
            let liste: Vec<String> = klassen.iter().map(u8::to_string).collect();
            return Err(validation(
                format!(
                    "a Konto of kind {} lies in Kontenklasse {}, not {k}",
                    p.art,
                    liste.join(" or ")
                ),
                format!(
                    "Ein Konto der Art {} liegt in Kontenklasse {}, nicht {k}.",
                    p.art,
                    liste.join(" oder ")
                ),
            ));
        }
        if p.bezeichnung.trim().is_empty() {
            return Err(validation("give the Konto a label", "Gib dem Konto eine Bezeichnung."));
        }
        let heute = ctx.heute();
        let plan = plan(ctx, betrieb, heute, true).await?;
        if let Some(k) = plan.konten.get(&p.nummer) {
            let (en, de) = if k.eigenes {
                ("an own Konto", "ein eigenes Konto")
            } else {
                ("a Konto of the Kontenrahmen", "ein Konto des Kontenrahmens")
            };
            return Err(Error::new(Code::Conflict, format!("{} is {en} already", p.nummer))
                .de(format!("{} ist schon {de}.", p.nummer))
                .next("Choose a free number.")
                .next_de("Wähle eine freie Nummer."));
        }
        let Some(pos) = regeln::position_der_nummer(&plan.gliederung, &plan.version.kennung, &p.nummer) else {
            return Err(validation(
                format!("{} lies in no range of a position of the balance sheet or the profit and loss account", p.nummer),
                format!("{} liegt in keinem Bereich eines Postens von Bilanz oder GuV.", p.nummer),
            )
            .next("Choose a number in the range of the position the Konto belongs to (chart_of_accounts.get shows the positions).")
            .next_de("Wähle eine Nummer im Bereich des Postens, zu dem das Konto gehört (chart_of_accounts.get zeigt die Posten)."));
        };
        let (position, position_bezeichnung) = (Some(pos.schluessel.clone()), Some(pos.bezeichnung.clone()));
        let position_gegenseite = pos.personenkonten_gegenseite.clone().filter(|_| person);
        sqlx::query(
            "insert into konto_eigen (mandant_id, betrieb_id, nummer, art, bezeichnung, angelegt_am) values ($1, $2, $3, $4, $5, $6)",
        )
        .bind(ctx.target.id())
        .bind(betrieb)
        .bind(&p.nummer)
        .bind(&p.art)
        .bind(&p.bezeichnung)
        .bind(ctx.now)
        .execute(ctx.db())
        .await?;
        Ok(Konto {
            klasse: k,
            nummer: p.nummer,
            bezeichnung: p.bezeichnung,
            art: p.art,
            posten: None,
            position,
            position_gegenseite,
            position_bezeichnung,
            norm: None,
            steuerschluessel: None,
            eigenes: true,
            nummer_geprueft: false,
            rolle: None,
            skr04: None,
            seitenwechsel: None,
            eigenkapital: None,
            quelle_url: None,
            abgerufen_am: None,
            saldo: None,
        })
    }
}
