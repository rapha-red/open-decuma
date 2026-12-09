//! Filing 1 (issue #114, ADR 0025): the Meldung engine for the Umsatzsteuer-Voranmeldung. A Meldung
//! is computed from the Journal by the Formulardefinition on every read; the Freigabe binds a
//! human Inhaber to the hash of exactly that Meldungsstand; an Übermittlung goes through a way of
//! the port `Uebermittlungsweg`; the first accepted one festschreibt the period. Contract:
//! `https://decuma.de/en/docs/developers/app-contract`, section "Filing 1".

use std::collections::BTreeMap;

use chrono::{Datelike, NaiveDate};
use decuma_buchhaltung::regeln;
use decuma_commands::{Code, Ctx, Entry, Error, Sprache, entry};
use decuma_core::{Betrag, Uuid};
use decuma_mandant::fristen::{self, Frist, Zeitraum};
use decuma_mandant::mandant::Voranmeldungszeitraum;
use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

pub mod angaben;
pub mod befehle;
pub mod dauerfrist;
pub mod elster;
pub mod elster_est;
pub mod eric;
pub mod formular;
pub mod pruefvermerk;
pub mod umstieg;
pub mod zeitraum;
pub mod zm;

use formular::{Definition, Ergebnis, Line};

pub const MELDUNGSART: &str = "umsatzsteuer_voranmeldung";
/// The Meldungsart of the Umsatzsteuererklärung for the calendar year (none is built yet; a
/// transmission recorded under it holds back the correction of its year).
pub const JAHRESERKLAERUNG: &str = "umsatzsteuererklaerung";

/// What the Storno of a Buchung wrong from the start asks for. The Storno counts in the original
/// period (journal::storno), never in the current one (kb umsatzsteuer/berichtigte-voranmeldung-und-153-ao.md,
/// "Fehlerhafte Buchung in einem übermittelten Zeitraum", Folgen für die Software Nr. 2, 4 and 7;
/// § 18 Abs. 1 Satz 1, Abs. 3 Satz 1 UStG, § 153 Abs. 1 AO).
#[derive(Debug, PartialEq, Eq)]
pub enum Berichtigung {
    /// The period is not transmitted: nothing else to do.
    Keine,
    /// A berichtigte Voranmeldung of the original period with its full values.
    Voranmeldung,
    /// The yearly return of the year is transmitted: no berichtigte Voranmeldung on its own; the
    /// person decides (Rückfrage).
    Jahreserklaerung,
}

pub fn berichtigung(voranmeldung_uebermittelt: bool, jahreserklaerung_uebermittelt: bool) -> Berichtigung {
    match (voranmeldung_uebermittelt, jahreserklaerung_uebermittelt) {
        (_, true) => Berichtigung::Jahreserklaerung,
        (true, false) => Berichtigung::Voranmeldung,
        (false, false) => Berichtigung::Keine,
    }
}
const FORMULAR: &str = "ustva";

pub fn commands() -> Vec<Entry> {
    vec![
        entry::<befehle::Lesen>(),
        entry::<befehle::Liste>(),
        entry::<befehle::Eingabeblatt>(),
        entry::<befehle::FormularLesen>(),
        entry::<befehle::Einstellungen>(),
        entry::<befehle::Freigeben>(),
        entry::<befehle::Uebermitteln>(),
        entry::<befehle::Vermerken>(),
        entry::<befehle::ExternErfassen>(),
        entry::<befehle::Organkreis>(),
        entry::<befehle::Sondervorauszahlung>(),
        entry::<dauerfrist::Lesen>(),
        entry::<dauerfrist::Freigeben>(),
        entry::<dauerfrist::Uebermitteln>(),
        entry::<dauerfrist::Vermerken>(),
        entry::<dauerfrist::ExternErfassen>(),
        entry::<dauerfrist::Beenden>(),
        entry::<zeitraum::Pruefen>(),
        entry::<pruefvermerk::Festhalten>(),
        entry::<pruefvermerk::Liste>(),
        entry::<pruefvermerk::Kanzlei>(),
        entry::<pruefvermerk::Uebersicht>(),
        entry::<befehle::DateiLesen>(),
        entry::<eric::Status>(),
        entry::<eric::CertificateSet>(),
        entry::<eric::CertificateRemove>(),
        entry::<eric::Attempts>(),
        entry::<eric::ResolveAttempt>(),
        entry::<zm::Lesen>(),
        entry::<zm::Freigeben>(),
        entry::<zm::Eingabeblatt>(),
        entry::<zm::Uebermitteln>(),
        entry::<zm::Vermerken>(),
        entry::<zm::ExternErfassen>(),
        entry::<zm::DateiLesen>(),
        entry::<umstieg::Anlegen>(),
        entry::<umstieg::DateiHinzufuegen>(),
        entry::<umstieg::DateiEntfernen>(),
        entry::<umstieg::KontakteHinzufuegen>(),
        entry::<umstieg::BelegHinzufuegen>(),
        entry::<umstieg::SaldenSetzen>(),
        entry::<umstieg::Zuordnen>(),
        entry::<umstieg::KontoFestlegen>(),
        entry::<umstieg::ZeileBeantworten>(),
        entry::<umstieg::DifferenzAkzeptieren>(),
        entry::<umstieg::MeldungBeantworten>(),
        entry::<umstieg::ChecklisteSetzen>(),
        entry::<umstieg::AnalyseLesen>(),
        entry::<umstieg::Liste>(),
        entry::<umstieg::Anwenden>(),
        entry::<umstieg::Zuruecknehmen>(),
        entry::<umstieg::DatevNummernSetzen>(),
        entry::<umstieg::DatevExportieren>(),
    ]
}

pub(crate) use decuma_commands::internal;

pub(crate) use decuma_commands::conflict;

pub(crate) use decuma_commands::validation;

/// The text in the caller's language.
pub fn tx(sp: Sprache, en: impl Into<String>, de: impl Into<String>) -> String {
    match sp {
        Sprache::De => de.into(),
        Sprache::En => en.into(),
    }
}

/// An amount as text: "3.492,00 €" in German, "EUR 3,492.00" in English.
pub fn eur(b: Betrag, sp: Sprache) -> String {
    sp.eur(b)
}

pub(crate) const MONATE: [&str; 12] = [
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

/// The master data with a valid-from date.
pub struct Verlauf(std::sync::Arc<Vec<(String, NaiveDate, Value)>>);

impl Verlauf {
    pub async fn laden(ctx: &mut Ctx) -> Result<Self, Error> {
        Ok(Self(decuma_mandant::fristen::stammdaten_verlauf(ctx).await?))
    }
    pub fn am<T: serde::de::DeserializeOwned>(&self, feld: &str, d: NaiveDate) -> Option<T> {
        self.0
            .iter()
            .find(|(f, ab, _)| f == feld && *ab <= d)
            .and_then(|(_, _, w)| serde_json::from_value(w.clone()).ok())
    }
    pub(crate) fn erstes(&self, feld: &str) -> Option<NaiveDate> {
        self.0.iter().filter(|(f, _, _)| f == feld).map(|(_, ab, _)| *ab).min()
    }
    pub fn vaz(&self, d: NaiveDate) -> Option<Voranmeldungszeitraum> {
        self.am("voranmeldungszeitraum", d)
    }
}

/// The Meldezeiträume of a year by the master data, as the Fristen part computes them.
pub fn zeitraeume(v: &Verlauf, jahr: i32) -> Vec<Zeitraum> {
    fristen::zeitraeume(jahr, |d| v.vaz(d))
}

pub fn name(z: &Zeitraum) -> String {
    format!("ustva-{}", z.kennung())
}

pub(crate) fn bezeichnung(z: &Zeitraum, sp: Sprache) -> String {
    let k = z.kennung();
    match k.split_once("-Q") {
        Some((j, q)) => tx(
            sp,
            format!("Voranmeldung Q{q} {j}"),
            format!("Voranmeldung {q}. Quartal {j}"),
        ),
        None => tx(
            sp,
            format!("Voranmeldung {}", z.von.format("%B %Y")),
            format!("Voranmeldung {} {}", MONATE[z.von.month0() as usize], z.von.year()),
        ),
    }
}

/// The name of a Meldung by its id, for texts that only carry the id (notifications):
/// `ustva-2026-02` is "Voranmeldung Februar 2026", `zm-2026-Q3` "Zusammenfassende Meldung 3.
/// Quartal 2026"; an id of another form stays as it is.
pub fn meldung_name(meldung: &str) -> String {
    let Some((art, rest)) = meldung.split_once('-') else {
        return meldung.into();
    };
    let art = match art {
        "ustva" => "Voranmeldung",
        "zm" => "Zusammenfassende Meldung",
        "lsta" => "Lohnsteuer-Anmeldung",
        "est" => return format!("Einkommensteuererklärung {rest}"),
        _ => return meldung.into(),
    };
    let zeit = match rest.split_once('-') {
        Some((j, q)) if q.starts_with(['Q', 'q']) => format!("{}. Quartal {j}", &q[1..]),
        Some((j, m)) => match m.parse::<usize>() {
            Ok(m @ 1..=12) => format!("{} {j}", MONATE[m - 1]),
            _ => return meldung.into(),
        },
        None => rest.into(),
    };
    format!("{art} {zeit}")
}

#[test]
fn meldung_name_reads_every_form() {
    assert_eq!(meldung_name("ustva-2026-02"), "Voranmeldung Februar 2026");
    assert_eq!(meldung_name("ustva-2026-Q4"), "Voranmeldung 4. Quartal 2026");
    assert_eq!(meldung_name("zm-2026-Q3"), "Zusammenfassende Meldung 3. Quartal 2026");
    assert_eq!(meldung_name("lsta-2026"), "Lohnsteuer-Anmeldung 2026");
    assert_eq!(meldung_name("est-2025"), "Einkommensteuererklärung 2025");
    assert_eq!(meldung_name("x"), "x");
}

/// The period a Meldung names, checked against the master data.
pub(crate) fn zeitraum(v: &Verlauf, meldung: &str) -> Result<Zeitraum, Error> {
    let falsch = || {
        validation(
            format!("{meldung} is not a Meldung of this Mandant: names are ustva-<year>-<mm> or ustva-<year>-Q<n>, by the Voranmeldungszeitraum of the master data"),
            "Für diesen Zeitraum gibt es keine Voranmeldung: er passt nicht zum Voranmeldungszeitraum in den Stammdaten.",
        )
        .next("List the Meldungen (filing.list); the Voranmeldungszeitraum is set in Steuern > Einstellungen.")
        .next_de("Öffne die Voranmeldung unter Steuern > Meldungen; den Voranmeldungszeitraum stellst du unter Steuern > Einstellungen ein.")
    };
    let jahr: i32 = meldung
        .strip_prefix("ustva-")
        .and_then(|r| r.get(..4))
        .and_then(|j| j.parse().ok())
        .ok_or_else(falsch)?;
    zeitraeume(v, jahr)
        .into_iter()
        .find(|z| name(z) == meldung)
        .ok_or_else(falsch)
}

/// The Formulardefinition valid for a period.
pub(crate) async fn definition(ctx: &mut Ctx, tag: NaiveDate) -> Result<(regeln::Version, Definition), Error> {
    let v = regeln::version(ctx, "formulardefinition", FORMULAR, tag).await.map_err(|_| {
        validation(
            format!("no Formulardefinition of the Umsatzsteuer-Voranmeldung is loaded for {tag}"),
            format!("Für den {} ist keine Formulardefinition der Umsatzsteuer-Voranmeldung geladen.", Sprache::De.tag(tag)),
        )
        .next("The form of that year is not published or not yet in the Regelwerk; file in Mein ELSTER directly.")
        .next_de("Das Formular dieses Jahres ist nicht veröffentlicht oder noch nicht im Regelwerk; gib die Meldung direkt in Mein ELSTER ab.")
    })?;
    let d = Definition::aus_eintraegen(&v.kennung, v.gueltig_ab, &v.inhalt).map_err(internal)?;
    // A form year is built only from its release day (kb umsatzsteuer/ustva-2027-vordruck.md, "Regel
    // für das Programm" Nr. 2 and 3); the Buchungen are not touched.
    if let Some(ab) = d.freigabe_ab().filter(|ab| ctx.heute() < *ab) {
        let jahr = v.gueltig_ab.year();
        return Err(validation(
            format!("the Voranmeldung {jahr} is built from {ab}"),
            format!("Die Voranmeldung {jahr} wird ab dem {} erstellt.", Sprache::De.tag(ab)),
        )
        .next(format!("Until then file it in Mein ELSTER (form Umsatzsteuer-Voranmeldung {jahr}); the Buchungen of the period and their sums stay in the Journal."))
        .next_de(format!("Bis dahin gib sie in Mein ELSTER ab (Formular Umsatzsteuer-Voranmeldung {jahr}); die Buchungen des Zeitraums und ihre Summen siehst du weiter im Journal.")));
    }
    Ok((v, d))
}

/// The Buchungszeilen with a Steuerschlüssel whose deciding day lies in the period, and those
/// without a deciding day booked in it.
pub async fn zeilen(ctx: &mut Ctx, z: &Zeitraum, ist_fest: Option<bool>) -> Result<Vec<Line>, Error> {
    // Read once per query: the state of a transmitted Voranmeldung computes its values twice (#31).
    let key = format!("decuma_meldung::zeilen {} {} {ist_fest:?}", z.von, z.bis);
    if let Some(l) = ctx.memo::<Vec<Line>>(&key) {
        return Ok((*l).clone());
    }
    let l = zeilen_lesen(ctx, z, ist_fest).await?;
    ctx.memo_put(key, l.clone());
    Ok(l)
}

async fn zeilen_lesen(ctx: &mut Ctx, z: &Zeitraum, ist_fest: Option<bool>) -> Result<Vec<Line>, Error> {
    let v = Verlauf::laden(ctx).await?;
    #[derive(sqlx::FromRow)]
    struct Row {
        id: Uuid,
        nummer: i64,
        datum: NaiveDate,
        text: String,
        pos: i32,
        konto: String,
        seite: String,
        betrag: Betrag,
        steuerschluessel: Option<String>,
        rolle: Option<String>,
        meldedatum: Option<NaiveDate>,
        betrieb_id: Uuid,
        belege: Vec<Uuid>,
        bei_zahlung: bool,
        ab: Option<NaiveDate>,
        supply: Option<NaiveDate>,
        of_posten: bool,
        requested: bool,
    }
    // `supply`: the day of the supply a line keeps; of an advance booked before it was kept, the day of its
    // counter line; of the base a Schlussrechnung deducts under Istversteuerung, the day of its tax line.
    // `of_posten`: a payment of a Posten with an invoice of its own; `requested`: of an Anzahlungsrechnung.
    let rows: Vec<Row> = sqlx::query_as(
        "select * from (
           select b.id, b.nummer, b.datum, b.text, l.pos, l.konto, l.seite, l.betrag, l.steuerschluessel, l.rolle,
             l.meldedatum, b.betrieb_id,
             coalesce((select array_agg(bb.beleg_id order by bb.hinzugefuegt_am) from buchung_beleg bb where bb.buchung_id = b.id), '{}') as belege,
             l.bei_zahlung, l.steuerschluessel_ab as ab,
             coalesce(l.leistung_meldedatum,
               case when p.of_posten and not l.bei_zahlung and l.meldedatum is not null then
                 (select g.meldedatum from buchungszeile g where g.buchung_id = l.buchung_id and g.pos = l.pos + 1
                    and g.steuerschluessel = l.steuerschluessel and g.rolle = l.rolle and g.konto = l.konto
                    and g.betrag = l.betrag and g.seite <> l.seite and g.meldedatum > l.meldedatum)
                 when p.deducted and l.meldedatum is null and l.rolle = 'basis' then
                 (select max(g.leistung_meldedatum) from buchungszeile g where g.buchung_id = l.buchung_id
                    and g.steuerschluessel = l.steuerschluessel and g.rolle = 'steuer') end) as supply,
             coalesce(p.of_posten, false) as of_posten, coalesce(p.requested, false) as requested
           from buchungszeile l join buchung b on b.id = l.buchung_id
           left join lateral (select bool_or(z.posten_id <> z.buchung_id and z.weg not in ('verrechnung', 'erlass')) as of_posten,
               bool_or(z.art = 'anzahlung') as requested, bool_or(z.weg = 'verrechnung') as deducted
             from zahlung z where z.buchung_id = coalesce(b.storno_von, b.id)) p on true
           where l.steuerschluessel is not null
             and (l.meldedatum between $1 and $2 or l.leistung_meldedatum between $1 and $2
               or (l.meldedatum is null and (l.rolle = 'basis' or b.datum between $1 and $2)))) x
         where x.meldedatum between $1 and $2 or (x.meldedatum is null and x.datum between $1 and $2)
           or x.supply between $1 and $2
         order by x.betrieb_id, x.nummer, x.pos",
    )
    .bind(z.von)
    .bind(z.bis)
    .fetch_all(ctx.db())
    .await?;
    // Write-offs for uncollectability (and their Storno): their lines count for Kennzahl 50 and 37.
    let uneinbringlich: Vec<Uuid> = sqlx::query_scalar(
        "select b.id from buchung b join forderungsausfall a on a.buchung_id = coalesce(b.storno_von, b.id)",
    )
    .fetch_all(ctx.db())
    .await?;
    let ist_am = |d: NaiveDate| v.am::<String>("besteuerungsart", d).as_deref() == Some("ist");
    let within = |d: NaiveDate| d >= z.von && d <= z.bis;
    let mut regeln_ab: BTreeMap<NaiveDate, Vec<regeln::SchluesselRegel>> = BTreeMap::new();
    let mut out = Vec::with_capacity(rows.len());
    for r in rows {
        let ab = r.ab.unwrap_or(z.von);
        if let std::collections::btree_map::Entry::Vacant(e) = regeln_ab.entry(ab) {
            e.insert(regeln::schluessel(ctx, ab).await?.1);
        }
        let regel = r
            .steuerschluessel
            .as_ref()
            .and_then(|k| regeln_ab[&ab].iter().find(|s| &s.schluessel == k));
        let mut zeile = Line {
            buchung_id: r.id,
            nummer: r.nummer,
            datum: r.datum,
            text: r.text,
            pos: r.pos,
            konto: r.konto,
            seite: r.seite,
            betrag: r.betrag,
            steuerschluessel: r.steuerschluessel.clone(),
            rolle: r.rolle,
            meldedatum: r.meldedatum,
            betrieb_id: r.betrieb_id,
            beleg_ids: r.belege,
            bei_zahlung: r.bei_zahlung,
            satz: None,
            ist_bei_zahlung: false,
            ist: false,
            uneinbringlich: uneinbringlich.contains(&r.id),
        };
        einordnen(&mut zeile, regel, r.supply, z, ist_fest, ist_am);
        // Own tax of an invoice booked under Istversteuerung whose supply counts under Sollversteuerung now (the
        // change was recorded after it): due on the day of the supply (Abschnitt 13.6 Abs. 3 UStAE).
        if zeile.ist_bei_zahlung && !zeile.ist && zeile.meldedatum.is_none() {
            zeile.meldedatum = r.supply;
        }
        let Some(counter) = advance(&mut zeile, r.supply, r.of_posten, r.requested) else {
            if zeile.meldedatum.map_or(within(zeile.datum), within) {
                out.push(zeile);
            }
            continue;
        };
        for (mut l, einordnung) in [(zeile, false), (counter, true)] {
            if l.meldedatum.is_some_and(within) {
                if einordnung {
                    einordnen(&mut l, regel, None, z, ist_fest, ist_am);
                }
                out.push(l);
            }
        }
    }
    Ok(out)
}

/// An advance stays in the period of its receipt, whatever the Besteuerungsart on the day of the supply is now: it
/// arises with the receipt under both (§ 13 Abs. 1 Nr. 1 Buchst. a Satz 4 and Buchst. b UStG, Abschnitt 13.6 Abs. 1
/// Satz 2 UStAE; kb soll-und-istversteuerung.md, Regel 12); only the rest follows that day. One booked under
/// Istversteuerung carries no line that takes it off the invoice on the day of the supply: it is returned, and
/// counts when that day is under Sollversteuerung.
fn advance(zeile: &mut Line, supply: Option<NaiveDate>, of_posten: bool, requested: bool) -> Option<Line> {
    let vorab = zeile
        .meldedatum
        .zip(supply)
        .is_some_and(|(received, supply)| received < supply);
    if !(requested || vorab && (of_posten || zeile.bei_zahlung)) {
        return None;
    }
    zeile.ist = zeile.bei_zahlung;
    (vorab && of_posten && zeile.bei_zahlung && zeile.ist_bei_zahlung).then(|| Line {
        seite: if zeile.seite == "soll" { "haben" } else { "soll" }.into(),
        meldedatum: supply,
        bei_zahlung: false,
        ..zeile.clone()
    })
}

/// The rate of a line's key and whether it counts under Istversteuerung: own output tax counts by
/// the lines posted at payment when Ist applies on the line's Soll deciding day (for a line posted
/// at payment `leistung_meldedatum`, the day of the Rechnung it settles); a transmitted period
/// keeps the Besteuerungsart it was sent with (`ist_fest`) for the days inside it.
pub fn einordnen(
    zeile: &mut Line,
    regel: Option<&regeln::SchluesselRegel>,
    leistung_meldedatum: Option<NaiveDate>,
    z: &Zeitraum,
    ist_fest: Option<bool>,
    ist_am: impl Fn(NaiveDate) -> bool,
) {
    zeile.satz = regel.and_then(|s| s.satz);
    zeile.ist_bei_zahlung = regel.is_some_and(|s| s.eigene_steuer());
    zeile.ist = leistung_meldedatum
        .or(zeile.meldedatum)
        .is_some_and(|d| match ist_fest {
            Some(f) if d >= z.von && d <= z.bis => f,
            _ => ist_am(d),
        });
}

/// One Meldung per Unternehmer: a natürliche Person files over the Betriebe of one Person; a
/// Mandant whose Betriebe belong to two Personen has one Steuernummer only and is refused.
async fn ein_unternehmer(ctx: &mut Ctx) -> Result<(), Error> {
    let personen: i64 = sqlx::query_scalar("select count(distinct person_id) from betrieb where person_id is not null")
        .fetch_one(ctx.db())
        .await?;
    if personen > 1 {
        return Err(Error::new(
            Code::NotAllowed,
            "the Betriebe of this Mandant belong to two Personen, each its own Unternehmer with its own Voranmeldung; one Steuernummer per Person is not built yet",
        )
        .de("Die Betriebe gehören zwei Personen; jede ist ein eigener Unternehmer mit eigener Voranmeldung. Eine Steuernummer je Person gibt es noch nicht.")
        .next("Keep each Person's Betriebe in a Mandant of their own.")
        .next_de("Führe die Betriebe jeder Person in einem eigenen Mandanten."));
    }
    Ok(())
}

/// A computed Meldungsstand of one version.
#[derive(Clone)]
pub struct Berechnet {
    pub version: regeln::Version,
    pub def: Definition,
    pub zeilen: Vec<Line>,
    pub ergebnis: Ergebnis,
    pub werte: BTreeMap<String, String>,
    pub stand: Value,
    pub hash: Vec<u8>,
}

/// SHA-256 over the RFC 8785 canonical JSON (https://decuma.de/en/docs/developers/architecture#meldungsstand-format-version-1).
pub fn hash(stand: &Value) -> Vec<u8> {
    Sha256::digest(serde_jcs::to_vec(stand).expect("canonical JSON")).to_vec()
}

/// The Meldungsstand a Freigabe binds (https://decuma.de/en/docs/developers/architecture#meldungsstand-format-version-1).
pub fn stand_json(
    def: &Definition,
    steuernummer: &Option<String>,
    z: &Zeitraum,
    nummer: i32,
    werte: &BTreeMap<String, String>,
) -> Value {
    json!({
        "v": 1,
        "meldungsart": MELDUNGSART,
        "formular": { "kennung": def.kennung, "gueltig_ab": def.gueltig_ab },
        "steuernummer": steuernummer,
        "zeitraum": z.kennung(),
        "version": nummer,
        "werte": werte,
    })
}

pub(crate) async fn berechnen(
    ctx: &mut Ctx,
    z: &Zeitraum,
    nummer: i32,
    steuernummer: &Option<String>,
    ist_fest: Option<bool>,
    abzug: Option<Betrag>,
    vorher: Option<&BTreeMap<String, String>>,
) -> Result<Berechnet, Error> {
    let (version, def) = definition(ctx, z.von).await?;
    let zeilen = zeilen(ctx, z, ist_fest).await?;
    // Kennzahl 70: the first change from the Kleinunternehmer status by the limit or the Verzicht
    // of the year up to this period (Anleitung USt 1 E 2026 zu Zeile 12; none when the previous
    // year decided); a later period of the year by the setting kz70_folgemeldungen.
    let wechsel: Option<NaiveDate> = sqlx::query_scalar(
        "select min(gueltig_ab) from stammdaten_stand where feld = 'kleinunternehmer_wechsel'
           and wert in ('\"grenze\"'::jsonb, '\"verzicht\"'::jsonb) and gueltig_ab between $1 and $2",
    )
    .bind(NaiveDate::from_ymd_opt(z.von.year(), 1, 1).ok_or_else(|| internal("year"))?)
    .bind(z.bis)
    .fetch_one(ctx.db())
    .await?;
    let datum_wechsel = formular::kz70(&def, z.von, z.bis, wechsel);
    let ergebnis = formular::berechnen(
        &def,
        &formular::Eingabe {
            von: z.von,
            bis: z.bis,
            zeilen: &zeilen,
            datum_wechsel,
            berichtigt: nummer > 1,
            sondervorauszahlung: abzug,
            sprache: ctx.sprache,
            eingaben: Default::default(),
        },
    );
    let mut ergebnis = ergebnis;
    ergebnis
        .pruefungen
        .extend(weitere_pruefungen(ctx, z, ist_fest, &def, &zeilen, datum_wechsel).await?);
    let werte = formular::werte(&def, &ergebnis, vorher.filter(|_| nummer > 1));
    let mut stand = stand_json(&def, steuernummer, z, nummer, &werte);
    if let Some(d) = elster::declarant(ctx, steuernummer.as_deref(), z.bis, false).await? {
        stand["declarant"] = d;
    }
    let hash = hash(&stand);
    Ok(Berechnet {
        version,
        def,
        zeilen,
        ergebnis,
        werte,
        stand,
        hash,
    })
}

/// The checks of a period beyond the form's own, from the open questions and records of the period:
/// they do not depend on the version, so a query computes them once per period, also when the state
/// of a transmitted Voranmeldung computes its values twice (#31).
async fn weitere_pruefungen(
    ctx: &mut Ctx,
    z: &Zeitraum,
    ist_fest: Option<bool>,
    def: &Definition,
    zeilen: &[Line],
    datum_wechsel: Option<NaiveDate>,
) -> Result<Vec<formular::Pruefung>, Error> {
    let key = format!("decuma_meldung::weitere_pruefungen {} {} {ist_fest:?}", z.von, z.bis);
    if let Some(p) = ctx.memo::<Vec<formular::Pruefung>>(&key) {
        return Ok((*p).clone());
    }
    let mut out = vec![];
    let ueber: Vec<(NaiveDate, String)> = sqlx::query_as(
        "select u.buchungstag, r.bezug->>'betrag' from rueckfrage r join bankumsatz u on u.id = (r.bezug->>'umsatz_id')::uuid
         where r.art = 'ueberzahlung' and r.zustand = 'offen' and coalesce((r.bezug->>'sperrt')::boolean, true)
           and u.buchungstag between $1 and $2",
    )
    .bind(z.von)
    .bind(z.bis)
    .fetch_all(ctx.db())
    .await?;
    for (d, mehr) in ueber {
        let mehr: Betrag = mehr.parse().unwrap_or_default();
        out.push(formular::ueberzahlung_offen(ctx.sprache, d, mehr));
    }
    // An own invoice without a day of the supply whose day is not confirmed yet: the period of its
    // Belegdatum waits for the answer (kb belegfunktion-und-aufbewahrung.md, "Eigene Rechnung als
    // Beleg", Regel 8; re-lesen-002).
    let eigene: i64 = sqlx::query_scalar(
        "select count(*) from rueckfrage r where r.art = 'reading_question' and r.zustand = 'offen'
           and r.bezug->>'own_supply_date' = 'true' and (r.bezug->>'belegdatum')::date between $1 and $2",
    )
    .bind(z.von)
    .bind(z.bis)
    .fetch_one(ctx.db())
    .await?;
    if eigene > 0 {
        out.push(formular::Pruefung {
            payment_provider: None,
            ku_advance: None,
            code: "own_supply_date_open".into(),
            kennzahl: Some("81".into()),
            ok: false,
            text: tx(
                ctx.sprache,
                format!("{eigene} own invoices of this period name no day of the supply; confirm it in their questions."),
                format!("{eigene} eigene Rechnungen dieses Zeitraums nennen keinen Tag der Leistung; bestätige ihn in ihren Rückfragen."),
            ),
        });
    }
    // A date of a Beleg whose readings give different periods of a tax the Mandant owes: the earliest
    // of them waits for the answer (kb belegfunktion-und-aufbewahrung.md, "Datum, dessen Lesart der
    // Beleg nicht festlegt", Nummer 5).
    let datum_offen: i64 = sqlx::query_scalar(
        "select count(*) from rueckfrage r where r.art = 'reading_question' and r.zustand = 'offen'
           and (r.bezug->>'date_holds_from')::date between $1 and $2",
    )
    .bind(z.von)
    .bind(z.bis)
    .fetch_one(ctx.db())
    .await?;
    if datum_offen > 0 {
        out.push(formular::Pruefung {
            payment_provider: None,
            ku_advance: None,
            code: "date_reading_open".into(),
            kennzahl: None,
            ok: false,
            text: tx(
                ctx.sprache,
                format!("{datum_offen} Belege print a date that can be read two ways with different periods; answer their questions."),
                format!("{datum_offen} Belege tragen ein Datum mit zwei Lesarten und verschiedenen Zeiträumen; beantworte ihre Rückfragen."),
            ),
        });
    }
    // Payments through a provider in a period not transmitted yet: their days must be known when they decide
    // the period (kb soll-und-istversteuerung.md, "Vereinnahmung über Zahlungsdienstleister", Regeln 4, 9 to 12).
    {
        use decuma_buchhaltung::zahlungsdienstleister as zd;
        let providers = zd::payments_complete(ctx, z.von, z.bis).await?;
        if !providers.is_empty() && !zd::filed(ctx, z.von, z.bis).await? && zd::taxed_in(ctx, z.von, z.bis).await? {
            let mut ask = std::collections::BTreeSet::new();
            let mut ist_unconfirmed = std::collections::BTreeSet::new();
            let mut unconfirmed = std::collections::BTreeSet::new();
            for o in zd::unsettled(ctx, None).await? {
                let complete = providers.iter().any(|p| p.0 == o.payment_provider_id && p.2);
                if !o.holds(z.von, z.bis, complete) {
                    continue;
                }
                let (id, name) = (o.payment_provider_id, o.provider_name.as_str());
                if let Some(last) = o.ist_unconfirmed {
                    if ist_unconfirmed.insert(id) {
                        let check = formular::ist_supplies_unconfirmed(ctx.sprache, id, name, last);
                        out.push(check);
                    }
                } else if !o.statement_open {
                    let check = formular::payout_open(ctx.sprache, o.credit, o.contract_known, id, name);
                    out.push(check);
                    // Under Soll the confirmation of the period is asked only while a payout waits for it.
                    if o.linked.is_none() && o.contract_known {
                        unconfirmed.insert(id);
                    }
                } else if ask.insert(id) {
                    out.push(formular::before_supply_open(ctx.sprache, id, name));
                }
            }
            let ist = zd::ist_in(ctx, z.von, z.bis).await?;
            for (id, name, _) in providers.iter().filter(|p| !p.2 && (ist || unconfirmed.contains(&p.0))) {
                out.push(formular::provider_payments_unconfirmed(ctx.sprache, *id, name));
            }
        }
    }
    // An advance received as a Kleinunternehmer (kb kleinunternehmer-19-ustg.md): a period transmitted, or wholly
    // under § 19 UStG, never waits.
    {
        use decuma_buchhaltung::{ku_advance, zahlungsdienstleister as zd};
        let here = |d: &NaiveDate| *d >= z.von && *d <= z.bis;
        let advances = ku_advance::open(ctx).await?;
        if advances.iter().any(|a| a.days.iter().any(here))
            && !zd::filed(ctx, z.von, z.bis).await?
            && zd::taxed_in(ctx, z.von, z.bis).await?
        {
            for a in advances.iter().filter(|a| a.days.iter().any(here)) {
                out.push(formular::ku_advance_open(ctx.sprache, a));
            }
        }
    }
    // A payment of the period booked while Sollversteuerung applied, for a supply under Istversteuerung now (the change
    // was recorded after it): its tax counts on the payment (§ 13 Abs. 1 Nr. 1 Buchst. b UStG, Abschnitt 13.6 Abs. 3
    // UStAE), but no line of it says so. Held until it is booked again (D-262).
    // ponytail: a gate, not a re-posting; the change could re-post such payments itself.
    // Per Posten and own tax line: a payment Buchung covers a line only with a line of the same key that keeps the
    // line's day (posted at payment, or an advance and its counter line).
    let gebucht_unter_soll: Vec<(NaiveDate, NaiveDate)> = sqlx::query_as(
        "select z.datum, l.meldedatum from zahlung z
           join buchungszeile l on l.buchung_id = z.posten_id and l.rolle = 'steuer' and not l.bei_zahlung
             and l.meldedatum is not null and l.steuerschluessel is not null
         where z.datum between $1 and $2 and z.betrag > 0 and z.art = 'forderung' and z.weg not in ('verrechnung', 'erlass')
           and not exists (select 1 from buchung r where r.storno_von = z.buchung_id)
           and not exists (select 1 from buchungszeile x where x.buchung_id = z.buchung_id
             and x.steuerschluessel = l.steuerschluessel and (x.buchung_id, x.pos) <> (l.buchung_id, l.pos)
             and (x.leistung_meldedatum = l.meldedatum or (x.leistung_meldedatum is null and x.meldedatum = l.meldedatum)))",
    )
    .bind(z.von)
    .bind(z.bis)
    .fetch_all(ctx.db())
    .await?;
    let v = Verlauf::laden(ctx).await?;
    if ist_fest.is_none()
        && let Some((tag, _)) = gebucht_unter_soll
            .iter()
            .find(|(_, leistung)| v.am::<String>("besteuerungsart", *leistung).as_deref() == Some("ist"))
    {
        out.push(formular::paid_before_change(ctx.sprache, *tag));
    }
    let nachsteuer = |r: &Option<String>| r.as_deref() == Some("nachsteuer");
    if zeilen.iter().any(|l| nachsteuer(&l.rolle)) && !def.felder.iter().any(|f| f.kennzahl.as_deref() == Some("65")) {
        out.push(formular::nachsteuer_not_supported(ctx.sprache));
    }
    // A provider's fee not classified, credited in the period.
    let anbieter: Vec<(NaiveDate, Option<String>)> = sqlx::query_as(
        "select u.buchungstag, r.bezug->>'betrag' from rueckfrage r join bankumsatz u on u.id = (r.bezug->>'umsatz_id')::uuid
         where r.art = 'provider_fee' and r.zustand = 'offen' and u.buchungstag between $1 and $2",
    )
    .bind(z.von)
    .bind(z.bis)
    .fetch_all(ctx.db())
    .await?;
    for (d, betrag) in anbieter {
        let b: Betrag = betrag.and_then(|x| x.parse().ok()).unwrap_or_default();
        out.extend(formular::gebuehr_offen(ctx.sprache, d, b));
    }
    // A month of an unentgeltliche Wertabgabe ended in the period and not booked: the period is not
    // complete (kb gemischte-nutzung-und-unentgeltliche-wertabgabe.md, Verteilung Nr. 3).
    let offen = decuma_buchhaltung::wertabgabe::offen_bis(ctx, z.bis).await?;
    if let Some((was, m)) = offen.iter().find(|(_, m)| *m <= z.bis) {
        out.push(formular::Pruefung {
            payment_provider: None,
            ku_advance: None,
            code: "wertabgabe_offen".into(),
            kennzahl: Some("81".into()),
            ok: false,
            text: tx(
                ctx.sprache,
                format!(
                    "The unentgeltliche Wertabgabe of {was} for {m} is not booked yet; book it first (wertabgabe.post)."
                ),
                format!(
                    "Die unentgeltliche Wertabgabe für {was} im {} ist noch nicht gebucht; buche sie zuerst.",
                    Sprache::De.monat(*m)
                ),
            ),
        });
    }
    if let Some(w) = datum_wechsel {
        // The Leistungsdatum of the crossing turnover, stored with the answer of the Rückfrage.
        let leistung: Option<String> = sqlx::query_scalar(
            "select bezug->>'leistungsdatum' from rueckfrage where art = 'kleinunternehmer_grenze'
               and antwort = 'regelbesteuerung' and bezug->>'datum' = $1 limit 1",
        )
        .bind(w.to_string())
        .fetch_optional(ctx.db())
        .await?
        .flatten();
        if let Some(l) = leistung.and_then(|v| v.parse::<NaiveDate>().ok()).filter(|l| *l != w) {
            out.push(formular::kz70_datum_offen(ctx.sprache, l, w));
        }
    }
    ctx.memo_put(key, out.clone());
    Ok(out)
}

/// An accepted Übermittlung of a version.
#[derive(Clone)]
pub struct Gesendet {
    pub version: i32,
    pub weg: String,
    /// None: recorded as filed outside with another evidence.
    pub transferticket: Option<String>,
    pub uebermittelt_am: NaiveDate,
    pub werte: BTreeMap<String, String>,
    pub protokoll: Option<Vec<u8>>,
    /// Transmitted under Istversteuerung (the master data stored with it).
    pub ist: bool,
}

pub(crate) async fn gesendet(ctx: &mut Ctx, meldung: &str) -> Result<Vec<Gesendet>, Error> {
    #[allow(clippy::type_complexity)]
    let rows: Vec<(i32, String, Option<String>, NaiveDate, Value, Option<Vec<u8>>, bool)> = sqlx::query_as(
        "select u.version, u.weg, e.transferticket, e.uebermittelt_am, u.stand -> 'werte', e.protokoll_datei,
                coalesce(u.stammdaten ->> 'besteuerungsart' = 'ist', false)
         from uebermittelt t join uebermittlung u on u.id = t.uebermittlung_id
         join uebermittlung_ergebnis e on e.uebermittlung_id = u.id
         where t.meldung = $1 order by u.version",
    )
    .bind(meldung)
    .fetch_all(ctx.db())
    .await?;
    rows.into_iter()
        .map(|r| {
            Ok(Gesendet {
                version: r.0,
                weg: r.1,
                transferticket: r.2,
                uebermittelt_am: r.3,
                werte: serde_json::from_value(r.4).map_err(internal)?,
                protokoll: r.5,
                ist: r.6,
            })
        })
        .collect()
}

/// The newest Freigabe of a Meldung and version.
#[derive(Clone)]
pub struct FreigabeRow {
    pub id: Uuid,
    pub version: i32,
    pub hash: Vec<u8>,
    pub stand: Value,
    pub actor: Value,
    pub erstellt_am: chrono::DateTime<chrono::Utc>,
    pub ohne_vorgaenge: Vec<Uuid>,
    pub verbraucht: bool,
}

pub(crate) async fn freigabe(ctx: &mut Ctx, meldung: &str, version: Option<i32>) -> Result<Option<FreigabeRow>, Error> {
    #[allow(clippy::type_complexity)]
    let row: Option<(Uuid, i32, Vec<u8>, Value, Value, chrono::DateTime<chrono::Utc>, Vec<Uuid>, bool)> = sqlx::query_as(
        "select f.id, f.version, f.hash, f.stand, f.actor, f.erstellt_am, f.ohne_vorgaenge,
                exists(select 1 from uebermittelt t join uebermittlung u on u.id = t.uebermittlung_id where u.freigabe_id = f.id)
         from meldung_freigabe f where f.meldung = $1 and ($2::int is null or f.version = $2)
         order by f.erstellt_am desc, f.id limit 1",
    )
    .bind(meldung)
    .bind(version)
    .fetch_optional(ctx.db())
    .await?;
    Ok(row.map(|r| FreigabeRow {
        id: r.0,
        version: r.1,
        hash: r.2,
        stand: r.3,
        actor: r.4,
        erstellt_am: r.5,
        ohne_vorgaenge: r.6,
        verbraucht: r.7,
    }))
}

/// The newest Übermittlung of a Freigabe with its result.
#[derive(Clone, Serialize, schemars::JsonSchema)]
pub struct Uebermittlung {
    pub uebermittlung_id: Uuid,
    pub weg: String,
    /// begonnen, angenommen or abgelehnt.
    #[serde(rename = "state")]
    pub zustand: String,
    #[serde(rename = "started_at")]
    pub begonnen_am: chrono::DateTime<chrono::Utc>,
    pub transferticket: Option<String>,
    #[serde(rename = "transmitted_on")]
    pub uebermittelt_am: Option<NaiveDate>,
    #[serde(rename = "reason")]
    pub grund: Option<String>,
}

pub(crate) async fn uebermittlung(ctx: &mut Ctx, freigabe: Uuid) -> Result<Option<Uebermittlung>, Error> {
    type Row = (
        Uuid,
        String,
        chrono::DateTime<chrono::Utc>,
        Option<String>,
        Option<String>,
        Option<NaiveDate>,
        Option<String>,
    );
    let r: Option<Row> = sqlx::query_as(
        "select u.id, u.weg, u.begonnen_am, e.ergebnis, e.transferticket, e.uebermittelt_am, e.grund
         from uebermittlung u left join uebermittlung_ergebnis e on e.uebermittlung_id = u.id
         where u.freigabe_id = $1 order by u.begonnen_am desc, u.id limit 1",
    )
    .bind(freigabe)
    .fetch_optional(ctx.db())
    .await?;
    Ok(r.map(|r| Uebermittlung {
        uebermittlung_id: r.0,
        weg: r.1,
        zustand: r.3.unwrap_or_else(|| "begonnen".into()),
        begonnen_am: r.2,
        transferticket: r.4,
        uebermittelt_am: r.5,
        grund: r.6,
    }))
}

/// The Sondervorauszahlung a Meldung deducts: the newest record of the year that names it.
async fn abzug(ctx: &mut Ctx, meldung: &str) -> Result<Option<Betrag>, Error> {
    Ok(sqlx::query_scalar(
        "select betrag from sondervorauszahlung s where abzug_in = $1
           and erfasst_am = (select max(erfasst_am) from sondervorauszahlung t where t.jahr = s.jahr)
         order by erfasst_am desc limit 1",
    )
    .bind(meldung)
    .fetch_optional(ctx.db())
    .await?)
}

/// The Stammdatum Organkreis: the answer, and for "ja" the days it holds from and to (#141).
#[derive(Clone, Default, Serialize, schemars::JsonSchema)]
pub struct OrgankreisStand {
    /// offen (not answered), ja or nein.
    #[serde(rename = "answer")]
    pub antwort: String,
    /// "ja" from this day; null: from the beginning.
    pub ab: Option<NaiveDate>,
    /// "ja" up to this day; null: open-ended.
    pub bis: Option<NaiveDate>,
}

impl OrgankreisStand {
    /// What it means for one Voranmeldungszeitraum: offen, ja (the whole period inside: the
    /// Mandant files no Voranmeldung of its own), nein (no day of the period inside: it files) or
    /// wechsel (the period straddles the start or the end: a Rückfrage, filed by hand).
    pub fn im_zeitraum(&self, z: &Zeitraum) -> &'static str {
        match self.antwort.as_str() {
            "offen" => "offen",
            "nein" => "nein",
            _ => {
                let (ab, bis) = (self.ab.unwrap_or(NaiveDate::MIN), self.bis.unwrap_or(NaiveDate::MAX));
                if ab <= z.von && bis >= z.bis {
                    "ja"
                } else if bis < z.von || ab > z.bis {
                    "nein"
                } else {
                    "wechsel"
                }
            }
        }
    }
}

impl OrgankreisStand {
    /// A period that straddles the start or the end (#141): whose turnover is whose, with the days;
    /// Decuma does not split one period.
    pub fn wechsel_text(&self, sp: Sprache, z: &Zeitraum) -> String {
        let last = self
            .ab
            .filter(|ab| z.von < *ab && *ab <= z.bis)
            .and_then(|ab| ab.pred_opt())
            .map(|d| sp.tag(d));
        let first = self
            .bis
            .filter(|b| z.von <= *b && *b < z.bis)
            .and_then(|b| b.succ_opt())
            .map(|d| sp.tag(d));
        let own = match (last, first) {
            (Some(l), Some(f)) => tx(
                sp,
                format!("turnover up to {l} and from {f}"),
                format!("Umsätze bis {l} und ab {f}"),
            ),
            (Some(l), None) => tx(sp, format!("turnover up to {l}"), format!("Umsätze bis {l}")),
            (_, Some(f)) => tx(sp, format!("turnover from {f}"), format!("Umsätze ab {f}")),
            _ => tx(sp, "turnover outside it", "Umsätze außerhalb"),
        };
        tx(
            sp,
            format!(
                "The Organkreis begins or ends within this period. In its own Voranmeldung the business files: {own}; the rest the Organträger files. Decuma does not split one period. File this Meldung by hand in Mein ELSTER and record it here as filed elsewhere, or correct the dates of the Organkreis."
            ),
            format!(
                "Der Organkreis beginnt oder endet innerhalb dieses Zeitraums. In die eigene Voranmeldung gehören: {own}; das Übrige meldet der Organträger. Einen Zeitraum teilt Decuma nicht auf. Gib diese Meldung von Hand in Mein ELSTER ab und erfasse sie hier als extern abgegeben, oder korrigiere die Daten des Organkreises."
            ),
        )
    }

    /// Whether a transmitted period means something else with this answer than with `old`.
    pub fn changes(&self, old: &OrgankreisStand, z: &Zeitraum) -> bool {
        let files = |s: &OrgankreisStand| match s.im_zeitraum(z) {
            "offen" => "nein",
            x => x,
        };
        files(self) != files(old)
    }
}

pub(crate) async fn organkreis(ctx: &mut Ctx) -> Result<OrgankreisStand, Error> {
    let r: Option<(String, Option<NaiveDate>, Option<NaiveDate>)> =
        sqlx::query_as("select antwort, ab, bis from organkreis_antwort")
            .fetch_optional(ctx.db())
            .await?;
    Ok(r.map_or(
        OrgankreisStand {
            antwort: "offen".into(),
            ..Default::default()
        },
        |(antwort, ab, bis)| OrgankreisStand { antwort, ab, bis },
    ))
}

/// The Frist of the period from the Fristen part; none where no Fristen rule data cover it.
pub(crate) async fn frist(ctx: &mut Ctx, z: &Zeitraum) -> Result<Option<Frist>, Error> {
    match fristen::frist_der_meldung(ctx, MELDUNGSART, *z).await {
        Ok(f) => Ok(Some(f)),
        Err(e) if e.code == Code::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// Everything known about one Meldung now.
#[derive(Clone)]
pub struct Stand {
    pub meldung: String,
    pub z: Zeitraum,
    pub vaz: Option<Voranmeldungszeitraum>,
    pub status: regeln::Status,
    pub steuernummer: Option<String>,
    pub nummer: i32,
    pub b: Berechnet,
    pub gesendet: Vec<Gesendet>,
    /// The values differ from the last transmitted version.
    pub abweichend: bool,
    pub freigabe: Option<FreigabeRow>,
    pub freigabe_zustand: Option<&'static str>,
    /// offen, ja, nein or wechsel for this period ([`OrgankreisStand::im_zeitraum`]).
    pub organkreis: String,
    pub organkreis_stand: OrgankreisStand,
    pub frist: Option<Frist>,
    /// The caller's language, for the texts of the result.
    pub sp: Sprache,
}

impl Stand {
    pub fn bereits_uebermittelt(&self) -> bool {
        !self.gesendet.is_empty() && !self.abweichend
    }
    pub fn zustand(&self) -> &'static str {
        if self.bereits_uebermittelt() {
            "uebermittelt"
        } else if self.freigabe_zustand == Some("gueltig") {
            "freigegeben"
        } else if !self.gesendet.is_empty() {
            "berichtigung_noetig"
        } else if self.organkreis == "ja" {
            "entfaellt"
        } else {
            "entwurf"
        }
    }
    /// Kennzahl 83 as reported.
    pub fn zahllast(&self) -> Betrag {
        self.b.ergebnis.wert("83").map_or(Betrag::ZERO, |w| w.gemeldet)
    }
}

/// Values of the fields with a Kennzahl, except Kennzahl 10: what a Berichtigung compares.
pub fn kennzahlwerte(d: &Definition, w: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    d.felder
        .iter()
        .filter(|f| f.kennzahl.is_some() && f.schluessel != "10")
        .filter_map(|f| w.get(&f.schluessel).map(|v| (f.schluessel.clone(), v.clone())))
        .collect()
}

/// The period of a Meldung by the master data; a transmitted period keeps the bounds it was
/// transmitted with when the Voranmeldungszeitraum changed since (#114: a change never recomputes
/// a transmitted Meldung).
pub(crate) async fn zeitraum_der_meldung(ctx: &mut Ctx, v: &Verlauf, meldung: &str) -> Result<Zeitraum, Error> {
    let e = match zeitraum(v, meldung) {
        Ok(z) => return Ok(z),
        Err(e) => e,
    };
    let alt: Option<(NaiveDate, NaiveDate)> = sqlx::query_as(
        "select u.von, u.bis from uebermittelt t join uebermittlung u on u.id = t.uebermittlung_id where t.meldung = $1 limit 1",
    )
    .bind(meldung)
    .fetch_optional(ctx.db())
    .await?;
    alt.map(|(von, bis)| Zeitraum { von, bis }).ok_or(e)
}

/// The Voranmeldung whose period holds `tag`, as other parts of the product name it (the
/// Rücknahme of a Regel): name, Bezeichnung, state and Kennzahl 83. None when none is due for it.
#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct Kurz {
    pub meldung: String,
    #[serde(rename = "name")]
    pub bezeichnung: String,
    /// entwurf, freigegeben, uebermittelt, berichtigung_noetig or entfaellt.
    #[serde(rename = "state")]
    pub zustand: String,
    pub zahllast: Betrag,
}

pub async fn zum_tag(ctx: &mut Ctx, tag: NaiveDate) -> Result<Option<Kurz>, Error> {
    let v = Verlauf::laden(ctx).await?;
    let Some(z) = zeitraeume(&v, tag.year())
        .into_iter()
        .find(|z| z.von <= tag && tag <= z.bis)
    else {
        return Ok(None);
    };
    let meldung = name(&z);
    match stand(ctx, &meldung).await {
        Ok(s) => Ok(Some(Kurz {
            bezeichnung: bezeichnung(&z, ctx.sprache),
            zustand: s.zustand().into(),
            zahllast: s.zahllast(),
            meldung,
        })),
        Err(e) if e.code == Code::Internal => Err(e),
        Err(_) => Ok(None),
    }
}

pub async fn stand(ctx: &mut Ctx, meldung: &str) -> Result<Stand, Error> {
    // Within one query the state cannot change: filing.list, the Zusammenfassende Meldung and a
    // year-end read the same periods (#226).
    let key = format!("decuma_meldung::stand {meldung}");
    if let Some(s) = ctx.memo::<Stand>(&key) {
        return Ok((*s).clone());
    }
    let s = stand_rechnen(ctx, meldung).await?;
    ctx.memo_put(key, s.clone());
    Ok(s)
}

async fn stand_rechnen(ctx: &mut Ctx, meldung: &str) -> Result<Stand, Error> {
    let v = Verlauf::laden(ctx).await?;
    let z = zeitraum_der_meldung(ctx, &v, meldung).await?;
    ein_unternehmer(ctx).await?;
    let mut status = regeln::status(ctx, z.von).await?;
    let ende = regeln::status(ctx, z.bis).await?;
    status.ist |= ende.ist;
    status.kleinunternehmer |= ende.kleinunternehmer;
    let steuernummer: Option<String> = sqlx::query_scalar("select steuernummer from mandant")
        .fetch_one(ctx.db())
        .await?;
    let steuernummer = steuernummer.filter(|s| !s.trim().is_empty());
    let gesendet = gesendet(ctx, meldung).await?;
    // A transmitted period stays under the Besteuerungsart it was transmitted with; a later change
    // is listed on Steuern > Einstellungen for the person to judge (Abschnitt 13.6 Abs. 3 UStAE:
    // a Soll-taxed turnover is not taxed again on a change to Ist).
    if let Some(g) = gesendet.last() {
        status.ist = g.ist;
    }
    let abzug = abzug(ctx, meldung).await?;
    if let Some(b) = abzug {
        // The payment state of the Sondervorauszahlung: recorded as paid in the payment plan.
        let gezahlt: bool = sqlx::query_scalar("select exists(select 1 from steuerzahlung where schluessel = $1)")
            .bind(format!("svz-{}", z.von.year()))
            .fetch_one(ctx.db())
            .await?;
        if let Some((en, de)) = formular::sondervorauszahlung_unbezahlt(b, gezahlt, z.von) {
            ctx.warn("special_prepayment_unpaid", &en, &de);
        }
    }
    let letzte = gesendet.last().map_or(0, |g| g.version);
    let mut nummer = letzte + 1;
    let fest = gesendet.last().map(|g| g.ist);
    let vorher = gesendet.last().map(|g| g.werte.clone());
    let mut b = berechnen(ctx, &z, nummer, &steuernummer, fest, abzug, vorher.as_ref()).await?;
    let mut abweichend = false;
    if let Some(g) = gesendet.last() {
        abweichend = kennzahlwerte(&b.def, &g.werte) != kennzahlwerte(&b.def, &b.werte);
        if !abweichend {
            nummer = letzte;
            b = berechnen(ctx, &z, nummer, &steuernummer, fest, abzug, vorher.as_ref()).await?;
        }
    }
    if gesendet.is_empty() && !kleinunternehmer_meldet(ctx, &z, &b.zeilen).await? {
        return Err(validation(
            format!("as a Kleinunternehmer you file no Voranmeldung for {meldung}: no tax as recipient of a service or for an Erwerb lies in it (§ 19 Abs. 1 Satz 2, § 18 Abs. 4a UStG)"),
            format!("Als Kleinunternehmer gibst du für {meldung} keine Voranmeldung ab: darin liegt keine Steuer als Leistungsempfänger oder für einen Erwerb (§ 19 Abs. 1 Satz 2, § 18 Abs. 4a UStG)."),
        )
        .next("Nothing to file; the status is in Steuern > Einstellungen (kleinunternehmer.status).")
        .next_de("Nichts abzugeben; den Status siehst du unter Steuern > Einstellungen."));
    }
    let freigabe = freigabe(ctx, meldung, Some(nummer)).await?;
    let freigabe_zustand = freigabe.as_ref().map(|f| {
        if f.verbraucht {
            "verbraucht"
        } else if f.hash == b.hash {
            "gueltig"
        } else {
            "verfallen"
        }
    });
    let organkreis_stand = organkreis(ctx).await?;
    let organkreis = organkreis_stand.im_zeitraum(&z).to_string();
    let mut frist = frist(ctx, &z).await?;
    // A period with a transmitted version met its Frist (or was filed late once); a Berichtigung
    // is due without delay (§ 153 Abs. 1 AO), not late, so the late consequence is not shown
    // (kb umsatzsteuer/berichtigte-voranmeldung-und-153-ao.md).
    if let Some(f) = frist.as_mut()
        && !gesendet.is_empty()
    {
        f.clear_consequence();
    }
    Ok(Stand {
        meldung: meldung.into(),
        z,
        vaz: v.vaz(z.von),
        status,
        steuernummer,
        nummer,
        b,
        gesendet,
        abweichend,
        freigabe,
        freigabe_zustand,
        organkreis,
        organkreis_stand,
        frist,
        sp: ctx.sprache,
    })
}

/// Whether a period is due at all for the Kleinunternehmer status: not a Kleinunternehmer on its
/// first or last day, or lines of a key a Kleinunternehmer declares too (§ 18 Abs. 4a UStG) lie in it.
pub(crate) async fn kleinunternehmer_meldet(ctx: &mut Ctx, z: &Zeitraum, zeilen: &[Line]) -> Result<bool, Error> {
    let von = regeln::status(ctx, z.von).await?.kleinunternehmer;
    if !von || !regeln::status(ctx, z.bis).await?.kleinunternehmer {
        return Ok(true);
    }
    let (_, keys) = regeln::schluessel(ctx, z.von).await?;
    Ok(meldet(true, z, zeilen, &keys))
}

/// The pure part of [`kleinunternehmer_meldet`]: `kleinunternehmer` on the first and last day.
pub fn meldet(kleinunternehmer: bool, z: &Zeitraum, zeilen: &[Line], keys: &[regeln::SchluesselRegel]) -> bool {
    // A change to regular taxation inside the period makes it due (Abschnitt 19.1 Abs. 7 Satz 3 UStAE).
    !kleinunternehmer
        || zeilen.iter().any(|l| {
            l.meldedatum.is_some_and(|d| d >= z.von && d <= z.bis)
                && keys.iter().any(|k| {
                    k.erklaerung_auch_kleinunternehmer && l.steuerschluessel.as_deref() == Some(k.schluessel.as_str())
                })
        })
}

/// Open Vorgänge of the period: neither gebucht nor erledigt, with a Belegdatum (else the day
/// they arrived) in the period; the effect on Kennzahl 83 where Belegdaten with Kategorien exist.
#[derive(Clone, Serialize, schemars::JsonSchema)]
pub struct OffenerVorgang {
    #[serde(rename = "case_id")]
    pub vorgang_id: Uuid,
    #[serde(rename = "state")]
    pub zustand: String,
    pub zeile: String,
    pub belegdatum: Option<NaiveDate>,
    /// Estimated effect on Kennzahl 83, not a value of the Meldung.
    pub wirkung: Option<Wirkung>,
}

#[derive(Clone, Serialize, schemars::JsonSchema)]
pub struct Wirkung {
    pub zahllast: Betrag,
}

async fn offene_vorgaenge(ctx: &mut Ctx, z: &Zeitraum) -> Result<Vec<OffenerVorgang>, Error> {
    // A case stays in its period whoever reads; of a payroll Beleg or a bank statement in it nothing
    // shows without "Sieht Lohn".
    let verborgen: Vec<Uuid> = decuma_mandant::richtlinie::lohn_verborgen(ctx)
        .await?
        .into_keys()
        .chain(decuma_mandant::richtlinie::auszuege_verborgen(ctx).await?)
        .collect();
    #[allow(clippy::type_complexity)]
    let rows: Vec<(
        Uuid,
        String,
        chrono::DateTime<chrono::Utc>,
        Option<Value>,
        Option<Value>,
    )> = sqlx::query_as(
        "select v.id, v.zustand, v.erstellt_am,
                (select d.felder from beleg b join belegdaten d on d.beleg_id = b.id
                  where b.vorgang_id = v.id order by d.erfasst_am desc limit 1),
                (select d.felder from beleg b join belegdaten d on d.beleg_id = b.id
                  where b.vorgang_id = v.id and not b.id = any($1) order by d.erfasst_am desc limit 1)
         from vorgang v where v.zustand not in ('gebucht', 'erledigt_ohne_buchung')
           -- a Bankumsatz without Beleg counts by its Buchungstag (offene_bankumsaetze)
           and not exists (select 1 from bankumsatz_vorgang bv join rueckfrage r on r.vorgang_id = bv.vorgang_id
                            and r.art = 'bankumsatz_ohne_beleg' where bv.vorgang_id = v.id)
           -- how the books of a Bankkonto start holds the Abschluss, not a period from its opening day (kb
           -- jahreswechsel-eroeffnung-und-festschreibung.md, Einstieg während des Geschäftsjahrs)
           and not exists (select 1 from rueckfrage r join bankkonto k on k.id = (r.bezug->>'bankkonto_id')::uuid
                            where r.vorgang_id = v.id and r.art = 'anfangssaldo' and k.eroeffnet_am <= $2)
         order by v.erstellt_am",
    )
    .bind(&verborgen)
    .bind(z.von)
    .fetch_all(ctx.db())
    .await?;
    let zone = ctx.zeitzone();
    let mut out = Vec::new();
    for (id, zustand, erstellt, alle, felder) in rows {
        let datum =
            |f: &Option<Value>| -> Option<NaiveDate> { f.as_ref()?["belegdatum"]["wert"].as_str()?.parse().ok() };
        let tag = datum(&alle).unwrap_or_else(|| zone.tag(erstellt));
        if tag < z.von || tag > z.bis {
            continue;
        }
        let datum = datum(&felder);
        let f = felder.unwrap_or(Value::Null);
        let aussteller = f["aussteller"]["wert"].as_str().map(str::to_string);
        let zeile = match (aussteller, datum) {
            (Some(a), Some(d)) => format!("{a}, {}", d.format("%d.%m.%Y")),
            _ => tx(
                ctx.sprache,
                format!("Beleg of {}", zone.tag(erstellt).format("%Y-%m-%d")),
                format!("Beleg vom {}", zone.tag(erstellt).format("%d.%m.%Y")),
            ),
        };
        let wirkung = wirkung(ctx, &f, tag).await?;
        out.push(OffenerVorgang {
            vorgang_id: id,
            zustand,
            zeile,
            belegdatum: datum,
            wirkung,
        });
    }
    Ok(out)
}

// Internal: #141
/// A Bankumsatz of the period that is not resolved: its effect on the Meldung is unknown, it can
/// hide Vorsteuer, tax as recipient of a service or, under Istversteuerung, received turnover.
/// Listed: every one with an unanswered or open Rückfrage "Bankumsatz ohne Beleg", and under
/// Istversteuerung every incoming one not linked in full. Like an open Vorgang, each needs
/// resolving or the person's reason at the Freigabe (`ohne_bankumsaetze`).
#[derive(Clone, Serialize, schemars::JsonSchema)]
pub struct OffenerBankumsatz {
    /// Absent on a line paying payroll for whoever lacks "Sieht Lohn".
    #[serde(rename = "bank_transaction_id", alias = "umsatz_id")]
    pub umsatz_id: Option<Uuid>,
    #[serde(rename = "posting_date", alias = "buchungstag")]
    pub buchungstag: NaiveDate,
    #[serde(rename = "amount")]
    pub betrag: Betrag,
    pub zeile: String,
}

/// What of the period is open: the cases, the Bankumsätze, and whether one of them is payroll that
/// the Actor of the context may not see. Such a case is not listed and such a Bankumsatz is
/// neutral; a person with "Sieht Lohn" settles it or gives the Freigabe.
pub(crate) async fn offenes(
    ctx: &mut Ctx,
    z: &Zeitraum,
    ist: bool,
) -> Result<(Vec<OffenerVorgang>, Vec<OffenerBankumsatz>, bool), Error> {
    let verborgen = decuma_mandant::richtlinie::lohn_verborgen(ctx).await?;
    let mut offen = offene_vorgaenge(ctx, z).await?;
    let alle = offen.len();
    offen.retain(|v| !verborgen.contains_key(&v.vorgang_id));
    let bank = offene_bankumsaetze(ctx, z, ist).await?;
    let lohn = offen.len() < alle || bank.iter().any(|b| b.umsatz_id.is_none());
    Ok((offen, bank, lohn))
}

async fn offene_bankumsaetze(ctx: &mut Ctx, z: &Zeitraum, ist: bool) -> Result<Vec<OffenerBankumsatz>, Error> {
    let rows: Vec<(Uuid, NaiveDate, Betrag, String, bool, bool)> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "select u.id, u.buchungstag, u.betrag, coalesce(u.name, u.verwendungszweck),
                exists(select 1 from bankumsatz_vorgang bv join vorgang v on v.id = bv.vorgang_id
                         join rueckfrage r on r.vorgang_id = v.id and r.art = 'bankumsatz_ohne_beleg' and r.zustand = 'offen'
                        where bv.umsatz_id = u.id and v.zustand not in ('gebucht', 'erledigt_ohne_buchung')
                          -- booked gross or as an Anzahlung, its invoice to follow: it holds no Voranmeldung
                          -- (kb belegfunktion-und-aufbewahrung.md, Rechnung folgt, 1 and 7)
                          and not exists (select 1 from buchung b where b.vorgang_id = v.id and {}
                                           and b.storno_von is null and not exists (select 1 from buchung s where s.storno_von = b.id))),
                u.betrag <> coalesce((select sum(o.betrag) from zuordnung o where o.umsatz_id = u.id
                  and not exists (select 1 from zuordnung_loesung l where l.zuordnung_id = o.id)), 0)
         from bankumsatz u where u.buchungstag between $1 and $2 order by u.buchungstag, u.position, u.id",
        decuma_buchhaltung::anzahlung::WAITS_FOR_INVOICE
    )))
    .bind(z.von)
    .bind(z.bis)
    .fetch_all(ctx.db())
    .await?;
    let sp = ctx.sprache;
    let verborgen = decuma_mandant::richtlinie::lohn_verborgen(ctx).await?;
    Ok(rows
        .into_iter()
        .filter_map(|(id, tag, betrag, wer, rueckfrage, offen)| {
            let (id, wer) = if verborgen.contains_key(&id) {
                (None, "Lohnzahlung".to_string())
            } else {
                (Some(id), wer)
            };
            // A line linked in full to Buchungen is settled, whatever case it carries.
            (offen && (rueckfrage || (ist && betrag > Betrag::ZERO))).then(|| OffenerBankumsatz {
                umsatz_id: id,
                buchungstag: tag,
                betrag,
                zeile: tx(
                    sp,
                    format!("{wer}, {} of {}", eur(betrag, sp), tag.format("%Y-%m-%d")),
                    format!("{wer}, {} vom {}", eur(betrag, sp), tag.format("%d.%m.%Y")),
                ),
            })
        })
        .collect())
}

async fn wirkung(ctx: &mut Ctx, f: &Value, tag: NaiveDate) -> Result<Option<Wirkung>, Error> {
    let Some(zeilen) = f["zeilen"].as_array().filter(|z| !z.is_empty()) else {
        return Ok(None);
    };
    let Ok((_, kategorien)) = regeln::kategorien(ctx, tag).await else {
        return Ok(None);
    };
    let Ok((_, schluessel)) = regeln::schluessel(ctx, tag).await else {
        return Ok(None);
    };
    let dec = |v: &Value| v["wert"].as_str().and_then(|s| s.parse::<Betrag>().ok());
    let mut summe = Betrag::ZERO;
    for z in zeilen {
        let Some(k) = z["kategorie"]["wert"]
            .as_str()
            .and_then(|k| kategorien.iter().find(|x| x.schluessel == k))
        else {
            return Ok(None);
        };
        let satz = dec(&z["steuersatz"]).map(|s| regeln::satz_text(Some(s)));
        let key = match (satz, k.steuerschluessel.len()) {
            (Some(s), _) => k.steuerschluessel.get(&s),
            (None, 1) => k.steuerschluessel.values().next(),
            _ => None,
        };
        let Some(regel) = key.and_then(|key| schluessel.iter().find(|s| &s.schluessel == key)) else {
            return Ok(None);
        };
        let Some(satz) = regel.satz else { continue };
        let steuer = match (dec(&z["steuer"]), dec(&z["netto"]), dec(&z["brutto"])) {
            (Some(s), _, _) => s,
            (None, Some(n), _) => regeln::steuer_aus_netto(n, satz),
            (None, None, Some(b)) => regeln::steuer_aus_brutto(b, satz),
            _ => return Ok(None),
        };
        let schuldet = regel.konto_steuer.is_some();
        match (schuldet, regel.vorsteuer()) {
            (true, false) => summe += steuer,
            (false, true) => summe -= steuer,
            _ => {}
        }
    }
    Ok(Some(Wirkung { zahllast: summe }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn organkreis_dates_decide_the_period() {
        let q = |von: &str, bis: &str| Zeitraum {
            von: von.parse().unwrap(),
            bis: bis.parse().unwrap(),
        };
        let ja = |ab: Option<&str>, bis: Option<&str>| OrgankreisStand {
            antwort: "ja".into(),
            ab: ab.map(|d| d.parse().unwrap()),
            bis: bis.map(|d| d.parse().unwrap()),
        };
        let q2 = q("2026-04-01", "2026-06-30");
        assert_eq!(ja(None, None).im_zeitraum(&q2), "ja");
        assert_eq!(ja(Some("2026-04-01"), None).im_zeitraum(&q2), "ja");
        assert_eq!(ja(Some("2026-07-01"), None).im_zeitraum(&q2), "nein");
        assert_eq!(ja(None, Some("2026-03-31")).im_zeitraum(&q2), "nein");
        assert_eq!(ja(Some("2026-05-15"), None).im_zeitraum(&q2), "wechsel");
        assert_eq!(ja(Some("2026-01-01"), Some("2026-06-29")).im_zeitraum(&q2), "wechsel");
        assert_eq!(
            OrgankreisStand {
                antwort: "nein".into(),
                ..Default::default()
            }
            .im_zeitraum(&q2),
            "nein"
        );
    }
}
