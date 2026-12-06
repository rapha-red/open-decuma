//! Work 1b (#137, ADR 0041): the Rücknahme of a Regel. Everything a paused Regel booked is
//! reversed in one Command, after a preview that is a query. The source is the Command-Log: the
//! entries of the Regel as Actor, the Buchungen each entry posted (its `buchung.posted` Events),
//! the Regeln that reacted to its Events. Each reversal is the single Storno of Books 1 (or the
//! "Lösen" of Books 2 for a payment the Regel matched), run through the registry with its own log
//! entry; the Rücknahme adds no second way to change the books. What it leaves alone is listed
//! with a reason and a next step. A Rücknahme is the log entry of `rule.roll_back`.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use chrono::{DateTime, Datelike, NaiveDate, Utc};
use decuma_commands::{Actor, Code, Command, Ctx, Error, Freigabeklasse, Kind, Warnung};
use decuma_core::{Betrag, Uuid};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::ereignisse;
use crate::regel::{self, einsetzen};

/// Buchungen per Command; a larger selection is taken back in parts, newest first.
pub const GRENZE: usize = 2000;
/// Items per page of the preview (the hash covers all of them).
pub const PRO_SEITE: usize = 200;

#[derive(Clone, Debug, Default, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Auswahl {
    /// Only what the Regel did from this time on (the time of its Command, not the Buchungsdatum).
    #[serde(default)]
    pub von: Option<DateTime<Utc>>,
    /// Only what the Regel did up to this time.
    #[serde(default)]
    pub bis: Option<DateTime<Utc>>,
    /// Only what these versions of the Regel did (1 is the version as created).
    #[serde(default)]
    #[serde(rename = "versions")]
    pub versionen: Vec<i64>,
    /// Also what other Regeln did in reaction to this one; each must be paused.
    #[serde(default)]
    pub mit_folgeregeln: bool,
    /// Meldungen already transmitted whose Buchungen are reversed too (a human with the Freigabe
    /// capability and the second factor only); each then needs a Berichtigung.
    #[serde(default)]
    pub festgeschrieben: Vec<String>,
    /// The part, when the selection holds more than GRENZE Buchungen (1 is the newest).
    #[serde(default)]
    pub teil: Option<usize>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct VorschauPayload {
    #[serde(rename = "rule_id")]
    pub regel_id: Uuid,
    #[serde(default)]
    #[serde(rename = "selection")]
    pub auswahl: Auswahl,
    /// The page of `faelle` (1 is the first).
    #[serde(default)]
    pub seite: Option<usize>,
}

#[derive(Clone, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ZuruecknehmenPayload {
    #[serde(rename = "rule_id")]
    pub regel_id: Uuid,
    #[serde(default)]
    #[serde(rename = "selection")]
    pub auswahl: Auswahl,
    /// The `vorschau_hash` of rule.rollback_preview for exactly this selection.
    #[serde(default)]
    #[serde(rename = "preview_hash")]
    pub vorschau_hash: Option<String>,
    /// Why; it becomes the Begründung of every Storno.
    #[serde(default)]
    #[serde(rename = "rationale")]
    pub begruendung: Option<String>,
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
#[schemars(rename = "RuecknahmeFall")]
pub struct Fall {
    pub buchung_id: Uuid,
    #[serde(rename = "number")]
    pub nummer: i64,
    #[serde(rename = "date")]
    pub datum: NaiveDate,
    /// The Regel that posted it (this one or a Folgeregel).
    #[serde(rename = "rule_id")]
    pub regel_id: Uuid,
    /// The version of that Regel when its Command ran.
    pub version: i64,
    /// When the Command ran.
    pub am: DateTime<Utc>,
    pub brutto: Betrag,
    /// stornieren, loesen (a payment the Regel matched: Storno, the Offener Posten reopens, the
    /// Bankumsatz is open again) or ueberspringen.
    #[serde(rename = "result")]
    pub ergebnis: String,
    /// The reason of a skip: bereits_storniert, von_person_bestaetigt, zeitraum_festgeschrieben,
    /// jahr_gesperrt, jahreserklaerung_uebermittelt, posten_ausgeglichen, folgebuchung, folgeregel, beleg_geteilt.
    #[serde(rename = "reason")]
    pub grund: Option<String>,
    /// What it depends on: the payment, the later Buchung, the Folgeregel, the Storno or the Meldung.
    pub bezug: Option<String>,
    #[serde(rename = "next_step")]
    pub naechster_schritt: Option<String>,
    #[serde(skip)]
    seq: i64,
    #[serde(skip)]
    umsatz_id: Option<Uuid>,
    #[serde(skip)]
    vorgang_id: Option<Uuid>,
    #[serde(skip)]
    zeilen: Vec<(Option<NaiveDate>, Betrag, Betrag)>,
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
// The OpenAPI name: `Gruppe` is the result group of the Suche.
#[schemars(rename = "RuecknahmeGruppe")]
pub struct Gruppe {
    #[serde(rename = "reason")]
    pub grund: String,
    #[serde(rename = "count")]
    pub anzahl: usize,
    pub brutto: Betrag,
    #[serde(rename = "next_step")]
    pub naechster_schritt: String,
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
#[schemars(rename = "RuecknahmeZeitraum")]
pub struct Zeitraum {
    pub meldung: String,
    #[serde(rename = "name")]
    pub bezeichnung: String,
    /// entwurf, freigegeben, uebermittelt, berichtigung_noetig.
    #[serde(rename = "state")]
    pub zustand: String,
    /// Buchungen of the selection in it (reversed or, for a transmitted period, skipped).
    #[serde(rename = "count")]
    pub anzahl: usize,
    /// The Umsatzsteuer and the Vorsteuer of their lines in this period.
    pub umsatzsteuer: Betrag,
    pub vorsteuer: Betrag,
    /// Its Buchungen are skipped (transmitted, not included).
    pub uebersprungen: bool,
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct NichtRuecknehmbar {
    /// rechnung_ausgestellt, extern_gesendet or stammdaten.
    #[serde(rename = "kind")]
    pub art: String,
    pub command: String,
    pub am: DateTime<Utc>,
    /// The ids and values of the Command as logged (recipient, Rechnung, new value).
    pub objekt: Value,
    #[serde(rename = "next_step")]
    pub naechster_schritt: String,
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct Folgeregel {
    #[serde(rename = "rule_id")]
    pub regel_id: Uuid,
    pub name: String,
    #[serde(rename = "active")]
    pub aktiv: bool,
    pub buchungen: usize,
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
#[schemars(rename = "RuecknahmeVersion")]
pub struct Version {
    pub version: i64,
    pub buchungen: usize,
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct Vorschau {
    #[serde(rename = "rule_id")]
    pub regel_id: Uuid,
    pub satz: String,
    #[serde(rename = "active")]
    pub aktiv: bool,
    #[serde(rename = "versions")]
    pub versionen: Vec<Version>,
    /// Buchungen reversed by this part.
    #[serde(rename = "count")]
    pub anzahl: usize,
    pub brutto: Betrag,
    pub umsatzsteuer: Betrag,
    pub vorsteuer: Betrag,
    /// Abgleiche released; each reopens its Offene Posten.
    pub abgleiche: usize,
    /// Open confirmations of the Regel, withdrawn.
    #[serde(rename = "proposals")]
    pub vorschlaege: usize,
    /// Entwürfe of Rechnungen and Mahnungen the Regel created, discarded.
    #[serde(rename = "drafts")]
    pub entwuerfe: usize,
    #[serde(rename = "periods")]
    pub zeitraeume: Vec<Zeitraum>,
    pub uebersprungen: Vec<Gruppe>,
    pub nicht_ruecknehmbar: Vec<NichtRuecknehmbar>,
    pub folgeregeln: Vec<Folgeregel>,
    pub teil: usize,
    pub teile: usize,
    /// The items of this part, one page: reversed and skipped.
    pub faelle: Vec<Fall>,
    pub faelle_gesamt: usize,
    /// Over the selection and every item with its outcome; the Command carries it.
    #[serde(rename = "preview_hash")]
    pub vorschau_hash: String,
    #[serde(rename = "warnings")]
    pub warnungen: Vec<Warnung>,
    #[serde(skip)]
    alle: Vec<Fall>,
    #[serde(skip)]
    bestaetigungen: Vec<Uuid>,
    #[serde(skip)]
    entwurf_ids: Vec<(String, Uuid)>,
}

struct Eintrag {
    seq: i64,
    at: DateTime<Utc>,
    command: String,
    payload: Value,
    regel: Option<Uuid>,
    /// A person accepted a pending confirmation of this Regel.
    bestaetigt: Option<Uuid>,
    eltern: Option<i64>,
}

fn sp(ctx: &Ctx, en: &str, de: &str) -> String {
    ctx.sprache.pick(en, de).to_string()
}

fn schritt(ctx: &Ctx, grund: &str) -> String {
    let (en, de) = match grund {
        "bereits_storniert" => (
            "Nothing to do; the replacement a person booked stays.",
            "Nichts zu tun; was ein Mensch neu gebucht hat, bleibt.",
        ),
        "von_person_bestaetigt" => (
            "A person decided this case: correct it on its own (Korrektur).",
            "Ein Mensch hat das entschieden: einzeln korrigieren.",
        ),
        "zeitraum_festgeschrieben" => (
            "Correct it on its own; the Meldung then needs a Berichtigung.",
            "Einzeln korrigieren; die Meldung braucht dann eine Berichtigung.",
        ),
        "jahr_gesperrt" => (
            "The year is locked: begin the Berichtigung of the year.",
            "Das Jahr ist festgeschrieben: Berichtigung des Jahres beginnen.",
        ),
        "jahreserklaerung_uebermittelt" => (
            "The Umsatzsteuererklärung of this year is transmitted: correct the Buchung on its own and the yearly return with it.",
            "Die Umsatzsteuererklärung dieses Jahres ist übermittelt: Korrigiere die Buchung einzeln und berichtige die Jahreserklärung.",
        ),
        "posten_ausgeglichen" => (
            "Release the Abgleich, then correct.",
            "Abgleich lösen, dann korrigieren",
        ),
        "folgebuchung" => (
            "Correct the later Buchung first.",
            "Erst die spätere Buchung korrigieren",
        ),
        "folgeregel" => (
            "Repeat with the Folgeregeln (mit_folgeregeln).",
            "mit Folgeregeln wiederholen",
        ),
        "beleg_geteilt" => ("Correct the Vorgang on its own.", "Den Vorgang einzeln korrigieren"),
        "rechnung_ausgestellt" => (
            "Create a Stornorechnung (invoice.storno) and give its reason.",
            "Stornorechnung erstellen",
        ),
        "extern_gesendet" => (
            "Nothing is sent; tell the recipient yourself if needed.",
            "Nichts wird gesendet; sag es dem Empfänger selbst, wenn nötig.",
        ),
        _ => (
            "Change the master data by hand if it is wrong.",
            "Stammdaten von Hand ändern, wenn sie falsch sind.",
        ),
    };
    sp(ctx, en, de)
}

/// The rule data that says in which period such a Storno takes effect (art `storno`). Until it is
/// loaded, Buchungen of a transmitted period are always skipped.
async fn festgeschrieben_erlaubt(ctx: &mut Ctx) -> Result<bool, Error> {
    Ok(sqlx::query_scalar(
        "select exists(select 1 from regelwerk_version where art = 'storno' and kennung = 'zeitraum')",
    )
    .fetch_one(ctx.db())
    .await?)
}

fn begruendung_regel(b: Option<&str>) -> Option<(Uuid, Uuid)> {
    // "Regel <id>: Event <id>, Tiefe <n>"
    let rest = b?.strip_prefix("Regel ")?;
    let (r, rest) = rest.split_once(": Event ")?;
    let e = rest.split(',').next()?;
    Some((r.parse().ok()?, e.trim().parse().ok()?))
}

async fn eintraege(ctx: &mut Ctx) -> Result<Vec<Eintrag>, Error> {
    #[allow(clippy::type_complexity)]
    let rows: Vec<(
        i64,
        DateTime<Utc>,
        String,
        Value,
        Option<String>,
        Option<Uuid>,
        Option<Uuid>,
    )> = sqlx::query_as(
        "select l.seq, l.at, l.command, l.payload, l.begruendung,
           case when l.actor->>'kind' = 'regel' then (l.actor->>'id')::uuid end,
           (select b.regel_id from bestaetigung b where l.command = 'confirmation.accept'
              and b.id::text = l.payload->>'bestaetigung_id' and b.command <> 'rule.roll_back')
         from command_log l where l.actor->>'kind' = 'regel' or l.command = 'confirmation.accept'
         order by l.seq",
    )
    .fetch_all(ctx.db())
    .await?;
    let events: Vec<Uuid> = rows
        .iter()
        .filter_map(|r| begruendung_regel(r.4.as_deref()).map(|(_, e)| e))
        .collect();
    let eltern: HashMap<Uuid, i64> =
        sqlx::query_as::<_, (Uuid, i64)>("select id, log_seq from event where id = any($1)")
            .bind(&events)
            .fetch_all(ctx.db())
            .await?
            .into_iter()
            .collect();
    Ok(rows
        .into_iter()
        .map(|(seq, at, command, payload, b, regel, bestaetigt)| Eintrag {
            eltern: begruendung_regel(b.as_deref()).and_then(|(_, e)| eltern.get(&e).copied()),
            seq,
            at,
            command,
            payload,
            regel,
            bestaetigt,
        })
        .collect())
}

/// The version of a Regel when the entry `seq` ran: 1 plus the rule.update entries before it.
async fn aenderungen(ctx: &mut Ctx) -> Result<HashMap<Uuid, Vec<i64>>, Error> {
    let rows: Vec<(String, i64)> =
        sqlx::query_as("select payload->>'rule_id', seq from command_log where command = 'rule.update' order by seq")
            .fetch_all(ctx.db())
            .await?;
    let mut m: HashMap<Uuid, Vec<i64>> = HashMap::new();
    for (r, s) in rows {
        if let Ok(r) = r.parse() {
            m.entry(r).or_default().push(s);
        }
    }
    Ok(m)
}

fn version(a: &HashMap<Uuid, Vec<i64>>, regel: Uuid, seq: i64) -> i64 {
    1 + a.get(&regel).map_or(0, |v| v.iter().filter(|s| **s < seq).count()) as i64
}

fn hex_hash(v: &Value) -> String {
    hex::encode(Sha256::digest(serde_jcs::to_string(v).expect("serialises").as_bytes()))
}

type BuchungRow = (Uuid, i64, NaiveDate, Option<Uuid>, bool, Option<i64>, Option<Uuid>);

/// Computes the preview; also the first step of the Command, inside its transaction.
pub async fn berechnen(ctx: &mut Ctx, regel_id: Uuid, a: &Auswahl) -> Result<Vorschau, Error> {
    let r = regel::lesen(ctx, regel_id).await?;
    let alle_regeln: HashMap<Uuid, (String, bool)> =
        sqlx::query_as::<_, (Uuid, String, bool)>("select id, name, aktiv from regel")
            .fetch_all(ctx.db())
            .await?
            .into_iter()
            .map(|(id, n, aktiv)| (id, (n, aktiv)))
            .collect();
    let eintraege = eintraege(ctx).await?;
    let nach_seq: HashMap<i64, &Eintrag> = eintraege.iter().map(|e| (e.seq, e)).collect();
    let aend = aenderungen(ctx).await?;
    // The entry of this Regel an entry rests on (itself, or an ancestor through Events, depth 5).
    let wurzel = |e: &Eintrag| -> Option<i64> {
        let mut cur = Some(e.seq);
        for _ in 0..=regel::MAX_TIEFE + 1 {
            let x = nach_seq.get(&cur?)?;
            if x.regel == Some(regel_id) {
                return Some(x.seq);
            }
            cur = x.eltern;
        }
        None
    };
    let in_auswahl = |seq: i64| -> bool {
        let e = nach_seq[&seq];
        a.von.is_none_or(|v| e.at >= v)
            && a.bis.is_none_or(|b| e.at <= b)
            && (a.versionen.is_empty() || a.versionen.contains(&version(&aend, regel_id, seq)))
    };
    // Entries: own (Some(root == self)), Folgeregel (root is an own entry), confirmed by a person.
    let mut eigene: BTreeMap<i64, i64> = BTreeMap::new(); // seq -> root seq
    let mut folge: BTreeMap<i64, i64> = BTreeMap::new();
    let mut bestaetigt: Vec<i64> = vec![];
    for e in &eintraege {
        if e.bestaetigt == Some(regel_id) {
            bestaetigt.push(e.seq);
        } else if let Some(w) = wurzel(e) {
            if e.regel == Some(regel_id) {
                eigene.insert(e.seq, w);
            } else if e.regel.is_some() {
                folge.insert(e.seq, w);
            }
        }
    }
    // What each entry posted.
    let seqs: Vec<i64> = eigene
        .keys()
        .chain(folge.keys())
        .chain(bestaetigt.iter())
        .copied()
        .collect();
    let gebucht: Vec<(i64, Uuid)> = sqlx::query_as(
        "select e.log_seq, (e.payload->>'buchung_id')::uuid from event e
         where e.type = 'buchung.posted' and e.log_seq = any($1)",
    )
    .bind(&seqs)
    .fetch_all(ctx.db())
    .await?;
    let ids: Vec<Uuid> = gebucht.iter().map(|g| g.1).collect();
    let rows: Vec<BuchungRow> = sqlx::query_as(
        "select b.id, b.nummer, b.datum, b.vorgang_id, b.storno_von is not null,
           (select s.nummer from buchung s where s.storno_von = b.id),
           (select o.umsatz_id from zuordnung o where o.buchung_id = b.id and o.eigene_buchung
              and not exists (select 1 from zuordnung_loesung x where x.zuordnung_id = o.id) limit 1)
         from buchung b where b.id = any($1)",
    )
    .bind(&ids)
    .fetch_all(ctx.db())
    .await?;
    #[allow(clippy::type_complexity)]
    let zeilen: Vec<(Uuid, Option<NaiveDate>, String, Option<String>, Betrag)> = sqlx::query_as(
        "select buchung_id, meldedatum, seite, rolle, betrag from buchungszeile where buchung_id = any($1)",
    )
    .bind(&ids)
    .fetch_all(ctx.db())
    .await?;
    let buchung: HashMap<Uuid, BuchungRow> = rows.into_iter().map(|r| (r.0, r)).collect();
    // Live Buchungen that rest on one of them, and the other Buchungen of their Vorgänge.
    let zahlungen: Vec<(Uuid, Uuid, i64, bool)> = sqlx::query_as(
        "select z.posten_id, z.buchung_id, b.nummer,
           exists(select 1 from zuordnung o where o.buchung_id = z.buchung_id
             and not exists (select 1 from zuordnung_loesung x where x.zuordnung_id = o.id))
         from zahlung z join buchung b on b.id = z.buchung_id
         where z.posten_id = any($1) and z.posten_id <> z.buchung_id
           and not exists (select 1 from buchung s where s.storno_von = z.buchung_id)",
    )
    .bind(&ids)
    .fetch_all(ctx.db())
    .await?;
    let korrekturen: Vec<(Uuid, Uuid, i64)> = sqlx::query_as(
        "select b.korrektur_von, b.id, b.nummer from buchung b where b.korrektur_von = any($1)
           and not exists (select 1 from buchung s where s.storno_von = b.id)",
    )
    .bind(&ids)
    .fetch_all(ctx.db())
    .await?;
    // Live Buchungen that share a Vorgang or a Beleg with one of them: (that one, other, number).
    let geschwister: Vec<(Uuid, Uuid, i64)> = sqlx::query_as(
        "select a.id, b.id, b.nummer from buchung a join buchung b on b.id <> a.id and b.storno_von is null
           and (b.vorgang_id = a.vorgang_id or exists (select 1 from buchung_beleg x join buchung_beleg y on y.beleg_id = x.beleg_id
                  where x.buchung_id = a.id and y.buchung_id = b.id))
           and not exists (select 1 from buchung s where s.storno_von = b.id)
           and not exists (select 1 from zahlung z where (z.buchung_id = a.id and z.posten_id = b.id)
                             or (z.buchung_id = b.id and z.posten_id = a.id))
         where a.id = any($1)",
    )
    .bind(&ids)
    .fetch_all(ctx.db())
    .await?;
    // Transmitted Voranmeldungen and Umsatzsteuererklärungen (a Storno changes no other Meldung).
    let fest: Vec<(String, String, NaiveDate, NaiveDate)> = sqlx::query_as(
        "select distinct u.meldungsart, u.meldung, u.von, u.bis from uebermittelt t join uebermittlung u on u.id = t.uebermittlung_id
         join uebermittlung_ergebnis e on e.uebermittlung_id = u.id where u.meldungsart = any($1)",
    )
    .bind([decuma_meldung::MELDUNGSART, decuma_meldung::JAHRESERKLAERUNG])
    .fetch_all(ctx.db())
    .await?;
    // A locked year (I-28): `year.festschreiben` of Year-end 1 (not built yet; keyed on its planned
    // name). Nobody includes its Buchungen.
    let gesperrt: Vec<i32> = sqlx::query_scalar(
        "select distinct (payload->>'year')::int from command_log where command = 'year.festschreiben' and payload ? 'year'",
    )
    .fetch_all(ctx.db())
    .await?;
    let einbeziehen = festgeschrieben_erlaubt(ctx).await?;
    let fest_von = |art: &str, d: NaiveDate| {
        fest.iter()
            .find(|f| f.0 == art && f.2 <= d && d <= f.3)
            .map(|f| f.1.clone())
    };

    // The items.
    let mut faelle: Vec<Fall> = vec![];
    let mut posted_by: HashMap<Uuid, i64> = HashMap::new();
    for (seq, id) in &gebucht {
        let Some(b) = buchung.get(id) else { continue };
        if b.4 {
            continue; // a Storno itself
        }
        let e = nach_seq[seq];
        // Rechnungen and Mahnungen: only listed (below).
        if ["invoice.", "dunning_notice.", "recurring_invoice."]
            .iter()
            .any(|p| e.command.starts_with(p))
        {
            continue;
        }
        let (eigen, root) = if let Some(r) = eigene.get(seq) {
            (true, *r)
        } else if let Some(r) = folge.get(seq) {
            (false, *r)
        } else {
            (true, *seq) // confirmed by a person
        };
        // A Folgeregel's own Buchung is part of a Rücknahme only with the chain.
        if !in_auswahl(root) || (!eigen && !a.mit_folgeregeln) {
            continue;
        }
        let z: Vec<(Option<NaiveDate>, Betrag, Betrag)> = zeilen
            .iter()
            .filter(|z| z.0 == *id)
            .map(|(_, md, seite, rolle, betrag)| {
                let s = |soll: bool| if (seite == "soll") == soll { *betrag } else { -*betrag };
                match rolle.as_deref() {
                    Some("steuer") => (*md, s(false), Betrag::ZERO),
                    Some("vorsteuer") => (*md, Betrag::ZERO, s(true)),
                    _ => (*md, Betrag::ZERO, Betrag::ZERO),
                }
            })
            .collect();
        let brutto: Betrag = zeilen.iter().filter(|z| z.0 == *id && z.2 == "soll").map(|z| z.4).sum();
        let regel_des = e.regel.or(e.bestaetigt).unwrap_or(regel_id);
        posted_by.insert(*id, *seq);
        faelle.push(Fall {
            buchung_id: *id,
            nummer: b.1,
            datum: b.2,
            regel_id: regel_des,
            version: version(&aend, regel_des, *seq),
            am: e.at,
            brutto,
            ergebnis: if b.6.is_some() { "loesen" } else { "stornieren" }.into(),
            grund: if b.5.is_some() {
                Some("bereits_storniert".into())
            } else if e.bestaetigt.is_some() {
                Some("von_person_bestaetigt".into())
            } else {
                None
            },
            bezug: b.5.map(|n| format!("Storno {n}")),
            naechster_schritt: None,
            seq: *seq,
            umsatz_id: b.6,
            vorgang_id: b.3,
            zeilen: z,
        });
    }
    // Folgeregeln with live Buchungen, per own root entry.
    let mut folge_lebend: HashMap<i64, Uuid> = HashMap::new();
    for (seq, id) in &gebucht {
        if let (Some(root), Some(b)) = (folge.get(seq), buchung.get(id))
            && !b.4
            && b.5.is_none()
        {
            folge_lebend
                .entry(*root)
                .or_insert(nach_seq[seq].regel.unwrap_or_default());
        }
    }
    // Payroll Buchungen are taken back, and shown, only with "Sieht Lohn".
    let verborgen = decuma_mandant::richtlinie::lohn_verborgen(ctx).await?;
    if faelle
        .iter()
        .any(|f| verborgen.contains_key(&f.buchung_id) || f.umsatz_id.is_some_and(|u| verborgen.contains_key(&u)))
    {
        return Err(Error::new(
            Code::NotAllowed,
            "this Regel booked payroll; taking it back needs the right \"Sees payroll\", which your Zugriff does not include",
        )
        .de("Diese Regel hat Lohn gebucht; für die Rücknahme braucht dein Zugriff das Recht „Sieht Lohn“; er enthält es nicht.")
        .next("Ask the Inhaber for the right, or narrow the selection.")
        .next_de("Bitte den Inhaber um das Recht oder schränke die Auswahl ein."));
    }
    // Skip reasons, to a fixed point: a skipped Buchung holds back what rests on it.
    loop {
        let rein: BTreeSet<Uuid> = faelle
            .iter()
            .filter(|f| f.grund.is_none())
            .map(|f| f.buchung_id)
            .collect();
        let mut geaendert = false;
        for f in faelle.iter_mut().filter(|f| f.grund.is_none()) {
            let tage: Vec<NaiveDate> = f.zeilen.iter().filter_map(|z| z.0).collect();
            let va = tage.iter().find_map(|d| fest_von(decuma_meldung::MELDUNGSART, *d));
            let jahr = tage.iter().find_map(|d| fest_von(decuma_meldung::JAHRESERKLAERUNG, *d));
            use decuma_meldung::Berichtigung;
            let grund: Option<(&str, String)> =
                if let Some(j) = tage.iter().map(|d| d.year()).find(|j| gesperrt.contains(j)) {
                    Some(("jahr_gesperrt", j.to_string()))
                } else if let (Berichtigung::Jahreserklaerung, Some(j)) =
                    (decuma_meldung::berichtigung(va.is_some(), jahr.is_some()), jahr.clone())
                {
                    // Never a berichtigte Voranmeldung on its own: the person decides (kb, Folge Nr. 7).
                    Some(("jahreserklaerung_uebermittelt", j))
                } else if let Some(m) = va
                    && !(einbeziehen && a.festgeschrieben.contains(&m))
                {
                    Some(("zeitraum_festgeschrieben", m))
                } else if let Some(r2) = (!a.mit_folgeregeln)
                    .then(|| posted_by.get(&f.buchung_id).and_then(|s| eigene.get(s)))
                    .flatten()
                    .and_then(|root| folge_lebend.get(root))
                {
                    Some((
                        "folgeregel",
                        alle_regeln.get(r2).map_or(r2.to_string(), |x| x.0.clone()),
                    ))
                } else if let Some(z) = zahlungen.iter().find(|z| z.0 == f.buchung_id && !rein.contains(&z.1)) {
                    Some((
                        if z.3 { "posten_ausgeglichen" } else { "folgebuchung" },
                        format!("Buchung {}", z.2),
                    ))
                } else if let Some(k) = korrekturen.iter().find(|k| k.0 == f.buchung_id && !rein.contains(&k.1)) {
                    Some(("folgebuchung", format!("Buchung {}", k.2)))
                } else if let Some(g) = geschwister.iter().find(|g| g.0 == f.buchung_id && !rein.contains(&g.1)) {
                    Some(("beleg_geteilt", format!("Buchung {}", g.2)))
                } else {
                    None
                };
            if let Some((g, bezug)) = grund {
                f.grund = Some(g.into());
                f.bezug = Some(bezug);
                geaendert = true;
            }
        }
        if !geaendert {
            break;
        }
    }
    for f in faelle.iter_mut() {
        if let Some(g) = &f.grund {
            f.ergebnis = "ueberspringen".into();
            f.naechster_schritt = Some(schritt(ctx, g));
        }
    }
    // Newest first: what rests on a Buchung goes before it.
    faelle.sort_by(|x, y| y.seq.cmp(&x.seq).then(y.nummer.cmp(&x.nummer)));
    let rueck: Vec<&Fall> = faelle.iter().filter(|f| f.grund.is_none()).collect();
    let teile = rueck.len().div_ceil(GRENZE).max(1);
    let teil = a.teil.unwrap_or(1).clamp(1, teile);
    let im_teil: BTreeSet<Uuid> = rueck
        .iter()
        .skip((teil - 1) * GRENZE)
        .take(GRENZE)
        .map(|f| f.buchung_id)
        .collect();
    let mut liste: Vec<Fall> = faelle
        .iter()
        .filter(|f| f.grund.is_some() || im_teil.contains(&f.buchung_id))
        .cloned()
        .collect();
    liste.sort_by(|x, y| y.seq.cmp(&x.seq).then(y.nummer.cmp(&x.nummer)));

    // Pending confirmations and Entwürfe of the Regel (and of included Folgeregeln).
    let mut regeln: Vec<Uuid> = vec![regel_id];
    let mut folgeregeln: BTreeMap<Uuid, usize> = BTreeMap::new();
    for (seq, id) in &gebucht {
        if let Some(e) = folge.get(seq).map(|_| nach_seq[seq])
            && in_auswahl(folge[seq])
            && buchung.get(id).is_some_and(|b| !b.4)
        {
            *folgeregeln.entry(e.regel.unwrap_or_default()).or_default() += 1;
        }
    }
    if a.mit_folgeregeln {
        regeln.extend(folgeregeln.keys());
    }
    let bestaetigungen: Vec<Uuid> = sqlx::query_scalar(
        "select id from bestaetigung where zustand = 'offen' and regel_id = any($1) and command <> 'rule.roll_back'
         order by id",
    )
    .bind(&regeln)
    .fetch_all(ctx.db())
    .await?;
    let mut entwurf_ids = vec![];
    let mut nicht = vec![];
    for e in &eintraege {
        let Some(root) = (if e.regel == Some(regel_id) {
            eigene.get(&e.seq)
        } else if a.mit_folgeregeln {
            folge.get(&e.seq)
        } else {
            None
        }) else {
            continue;
        };
        if !in_auswahl(*root) {
            continue;
        }
        let art = match e.command.as_str() {
            "invoice.create_draft" | "dunning_notice.create" => {
                let (k, feld) = if e.command.starts_with("rechnung") {
                    ("rechnung", "rechnung_id")
                } else {
                    ("mahnung", "mahnung_id")
                };
                let id: Option<Uuid> = sqlx::query_scalar("select result->>$2 from command_log where seq = $1")
                    .bind(e.seq)
                    .bind(feld)
                    .fetch_one(ctx.db())
                    .await
                    .ok()
                    .flatten()
                    .and_then(|s: String| s.parse().ok());
                let offen: bool = match (k, id) {
                    ("rechnung", Some(id)) => {
                        sqlx::query_scalar(
                            "select exists(select 1 from rechnung where id = $1 and nummer is null)
                           and not exists(select 1 from command_log where command = 'invoice.update_draft'
                             and payload->>'invoice_id' = $1::text and actor->>'kind' <> 'regel')",
                        )
                        .bind(id)
                        .fetch_one(ctx.db())
                        .await?
                    }
                    (_, Some(id)) => {
                        sqlx::query_scalar("select exists(select 1 from mahnung where id = $1 and zustand = 'entwurf')")
                            .bind(id)
                            .fetch_one(ctx.db())
                            .await?
                    }
                    _ => false,
                };
                if let (true, Some(id)) = (offen, id) {
                    entwurf_ids.push((k.to_string(), id));
                }
                continue;
            }
            "invoice.issue" | "recurring_invoice.execute" => "rechnung_ausgestellt",
            "invoice.send"
            | "dunning_notice.send"
            | "webhook.send"
            | "invoice.mark_as_sent"
            | "dunning_notice.mark_as_sent" => "extern_gesendet",
            c if ctx.registry.get(c).is_some_and(|x| x.freigabeklasse.is_none()) => "stammdaten",
            _ => continue,
        };
        nicht.push(NichtRuecknehmbar {
            art: art.into(),
            command: e.command.clone(),
            am: e.at,
            objekt: e.payload.clone(),
            naechster_schritt: schritt(ctx, art),
        });
    }

    // Figures, periods, warnings.
    let rein: Vec<&Fall> = liste.iter().filter(|f| f.grund.is_none()).collect();
    let summe = |f: &dyn Fn(&Fall) -> Betrag, v: &[&Fall]| v.iter().map(|x| f(x)).sum::<Betrag>();
    let mut zeitraeume: BTreeMap<String, Zeitraum> = BTreeMap::new();
    // ponytail: one Meldung computation per line day; a cache per period when previews get slow.
    for f in liste
        .iter()
        .filter(|f| f.grund.is_none() || f.grund.as_deref() == Some("zeitraum_festgeschrieben"))
    {
        let mut gezaehlt = BTreeSet::new();
        for (md, ust, vst) in &f.zeilen {
            let Some(d) = md else { continue };
            let Some(m) = decuma_meldung::zum_tag(ctx, *d).await? else {
                continue;
            };
            let z = zeitraeume.entry(m.meldung.clone()).or_insert(Zeitraum {
                meldung: m.meldung.clone(),
                bezeichnung: m.bezeichnung.clone(),
                zustand: m.zustand.clone(),
                anzahl: 0,
                umsatzsteuer: Betrag::ZERO,
                vorsteuer: Betrag::ZERO,
                uebersprungen: f.grund.is_some(),
            });
            if gezaehlt.insert(m.meldung.clone()) {
                z.anzahl += 1;
            }
            z.umsatzsteuer += *ust;
            z.vorsteuer += *vst;
        }
    }
    let mut versionen: BTreeMap<i64, usize> = BTreeMap::new();
    for f in &faelle {
        if f.regel_id == regel_id {
            *versionen.entry(f.version).or_default() += 1;
        }
    }
    let mut gruppen: BTreeMap<String, Gruppe> = BTreeMap::new();
    for f in liste.iter().filter(|f| f.grund.is_some()) {
        let g = f.grund.clone().unwrap_or_default();
        let e = gruppen.entry(g.clone()).or_insert(Gruppe {
            naechster_schritt: schritt(ctx, &g),
            grund: g,
            anzahl: 0,
            brutto: Betrag::ZERO,
        });
        e.anzahl += 1;
        e.brutto += f.brutto;
    }
    let mut warnungen = vec![];
    let mut warn = |code: &str, text: String| {
        warnungen.push(Warnung {
            code: code.into(),
            text,
            next_command: None,
        })
    };
    if r.aktiv {
        warn(
            "regel_aktiv",
            sp(
                ctx,
                "The Regel is active: the list can still grow. Pause it before you take anything back.",
                "Die Regel ist aktiv: die Liste kann noch wachsen. Pausiere sie, bevor du zurücknimmst.",
            ),
        );
    }
    if !gruppen.is_empty() {
        let t: Vec<String> = gruppen.values().map(|g| format!("{} {}", g.anzahl, g.grund)).collect();
        warn(
            "uebersprungen",
            sp(
                ctx,
                &format!("Skipped: {}.", t.join(", ")),
                &format!("Übersprungen: {}.", t.join(", ")),
            ),
        );
    }
    for z in zeitraeume.values().filter(|z| z.uebersprungen) {
        let zu_niedrig = z.vorsteuer > z.umsatzsteuer;
        let (en, de) = if zu_niedrig {
            (
                format!(
                    "Wrong Buchungen stay in {}, which is transmitted; if they are wrong, the tax filed there is too low: the correction is due without delay once the error is recognised (§ 153 Abs. 1 AO, AEAO zu § 153 Nr. 5.1).",
                    z.bezeichnung
                ),
                format!(
                    "Die Buchungen bleiben in der übermittelten {}. Sind sie falsch, ist dort zu wenig Steuer angemeldet: die Berichtigung ist unverzüglich nachzuholen, sobald der Fehler erkannt ist (§ 153 Abs. 1 AO, AEAO zu § 153 Nr. 5.1).",
                    z.bezeichnung
                ),
            )
        } else {
            (
                format!(
                    "The Buchungen stay in {}, which is transmitted; correct them on their own.",
                    z.bezeichnung
                ),
                format!(
                    "Die Buchungen bleiben in der übermittelten {}; korrigiere sie einzeln.",
                    z.bezeichnung
                ),
            )
        };
        warn("festgeschrieben_untouched", sp(ctx, &en, &de));
    }
    for z in zeitraeume.values().filter(|z| !z.uebersprungen) {
        if z.zustand == "freigegeben" {
            warn(
                "freigabe_verfaellt",
                sp(
                    ctx,
                    &format!(
                        "The Freigabe of {} becomes void; it is an Entwurf again.",
                        z.bezeichnung
                    ),
                    &format!(
                        "Die Freigabe der {} verfällt; sie ist wieder ein Entwurf.",
                        z.bezeichnung
                    ),
                ),
            );
        }
        if z.zustand == "uebermittelt" || z.zustand == "berichtigung_noetig" {
            let sinkt = z.umsatzsteuer > z.vorsteuer;
            let zusatz_en = if sinkt {
                " The corrected Anmeldung lowers the tax and takes effect only once the Finanzamt agrees (§ 168 Satz 2 AO)."
            } else {
                " The correction is due without delay (§ 153 Abs. 1 AO)."
            };
            let zusatz_de = if sinkt {
                " Die berichtigte Anmeldung senkt die Steuer und wirkt erst mit Zustimmung des Finanzamts (§ 168 Satz 2 AO)."
            } else {
                " Die Berichtigung ist unverzüglich abzugeben (§ 153 Abs. 1 AO)."
            };
            warn(
                "berichtigung_noetig",
                sp(
                    ctx,
                    &format!(
                        "{} needs a Berichtigung with its full new values.{zusatz_en}",
                        z.bezeichnung
                    ),
                    &format!(
                        "{}: Berichtigung nötig, mit den vollständigen neuen Werten.{zusatz_de}",
                        z.bezeichnung
                    ),
                ),
            );
        }
    }
    let abgleiche = rein.iter().filter(|f| f.ergebnis == "loesen").count();
    if abgleiche > 0 {
        warn(
            "posten_wieder_offen",
            sp(
                ctx,
                &format!("{abgleiche} Abgleiche are released; their Offene Posten are open again."),
                &format!("{abgleiche} Abgleiche werden gelöst; ihre Offenen Posten sind wieder offen."),
            ),
        );
    }
    if !nicht.is_empty() {
        let n = |a: &str| nicht.iter().filter(|x| x.art == a).count();
        warn(
            "nicht_ruecknehmbar",
            sp(
                ctx,
                &format!(
                    "Not taken back, only listed: {} Rechnungen issued, {} messages sent, {} changes of master data.",
                    n("rechnung_ausgestellt"),
                    n("extern_gesendet"),
                    n("stammdaten")
                ),
                &format!(
                    "Wird nicht zurückgenommen, nur aufgelistet: {} ausgestellte Rechnungen, {} gesendete Nachrichten, {} Änderungen von Stammdaten.",
                    n("rechnung_ausgestellt"),
                    n("extern_gesendet"),
                    n("stammdaten")
                ),
            ),
        );
    }
    if teil < teile {
        warn(
            "weitere_teile",
            sp(
                ctx,
                &format!(
                    "Part {teil} of {teiles}: take back the next part afterwards.",
                    teiles = teile
                ),
                &format!("Teil {teil} von {teile}: danach den nächsten Teil zurücknehmen."),
            ),
        );
    }
    let hash = hex_hash(&json!({
        "regel_id": regel_id,
        "auswahl": a,
        "teil": teil,
        "faelle": liste.iter().map(|f| json!([f.buchung_id, f.ergebnis, f.grund])).collect::<Vec<_>>(),
        "bestaetigungen": bestaetigungen,
        "entwuerfe": entwurf_ids.iter().map(|e| e.1).collect::<Vec<_>>(),
    }));
    Ok(Vorschau {
        regel_id,
        satz: r.satz.clone(),
        aktiv: r.aktiv,
        versionen: versionen
            .into_iter()
            .map(|(version, buchungen)| Version { version, buchungen })
            .collect(),
        anzahl: rein.len(),
        brutto: summe(&|f| f.brutto, &rein),
        umsatzsteuer: summe(&|f| f.zeilen.iter().map(|z| z.1).sum(), &rein),
        vorsteuer: summe(&|f| f.zeilen.iter().map(|z| z.2).sum(), &rein),
        abgleiche,
        vorschlaege: bestaetigungen.len(),
        entwuerfe: entwurf_ids.len(),
        zeitraeume: zeitraeume.into_values().collect(),
        uebersprungen: gruppen.into_values().collect(),
        nicht_ruecknehmbar: nicht,
        folgeregeln: folgeregeln
            .into_iter()
            .map(|(id, n)| {
                let (name, aktiv) = alle_regeln.get(&id).cloned().unwrap_or_default();
                Folgeregel {
                    regel_id: id,
                    name,
                    aktiv,
                    buchungen: n,
                }
            })
            .collect(),
        teil,
        teile,
        faelle_gesamt: liste.len(),
        faelle: vec![],
        vorschau_hash: hash,
        warnungen,
        alle: liste,
        bestaetigungen,
        entwurf_ids,
    })
}

pub struct VorschauLesen;

impl Command for VorschauLesen {
    const NAME: &'static str = "rule.rollback_preview";
    const DESCRIPTION: &'static str = "The preview of a Rücknahme in the form of the test run: which Buchungen of the Regel would be reversed, which skipped and why, the Meldungen touched, what cannot be taken back, and the hash rule.roll_back carries. This is the dry run; it changes nothing.";
    const KIND: Kind = Kind::Query;
    type Payload = VorschauPayload;
    type Output = Vorschau;
    async fn handle(p: VorschauPayload, ctx: &mut Ctx) -> Result<Vorschau, Error> {
        let mut v = berechnen(ctx, p.regel_id, &p.auswahl).await?;
        let seite = p.seite.unwrap_or(1).max(1);
        v.faelle = v
            .alle
            .iter()
            .skip((seite - 1) * PRO_SEITE)
            .take(PRO_SEITE)
            .cloned()
            .collect();
        Ok(v)
    }
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct StornoPaar {
    pub buchung_id: Uuid,
    pub storno_id: Uuid,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Zurueckgenommen {
    #[serde(rename = "rollback_id")]
    pub ruecknahme_id: Uuid,
    #[serde(rename = "rule_id")]
    pub regel_id: Uuid,
    #[serde(rename = "rationale")]
    pub begruendung: String,
    /// Absent with `brutto` in a repeated answer when it counts payroll, for whoever lacks "Sieht Lohn".
    #[serde(rename = "count")]
    pub anzahl: Option<usize>,
    pub brutto: Option<Betrag>,
    pub stornos: Vec<StornoPaar>,
    /// The Vorgänge back in the Eingang, as one group.
    #[serde(rename = "cases")]
    pub vorgaenge: Vec<Uuid>,
    pub abgleiche: usize,
    #[serde(rename = "proposals")]
    pub vorschlaege: usize,
    #[serde(rename = "drafts")]
    pub entwuerfe: usize,
    /// What was left alone, each with its reason and next step.
    pub uebersprungen: Vec<Fall>,
    pub nicht_ruecknehmbar: Vec<NichtRuecknehmbar>,
    #[serde(rename = "periods")]
    pub zeitraeume: Vec<Zeitraum>,
    pub teil: usize,
    pub teile: usize,
}

use decuma_commands::konflikt;

fn ungueltig(en: impl Into<String>, de: impl Into<String>) -> Error {
    Error::new(Code::Validation, en).de(de)
}

/// The checks before anything is computed: active Regel, hash, Begründung, who may include
/// transmitted periods. Shared by the Command and the pending confirmation.
async fn vorpruefen(ctx: &mut Ctx, p: &ZuruecknehmenPayload, actor: &Actor) -> Result<(String, String), Error> {
    let r = regel::lesen(ctx, p.regel_id).await?;
    if r.aktiv {
        return Err(konflikt(
            "the Regel is active; it could add items while they are reversed",
            "Die Regel ist aktiv; sie könnte weiter buchen, während zurückgenommen wird.",
        )
        .next("Pause the Regel (rule.pause), then look at the preview.")
        .next_de("Regel pausieren"));
    }
    let hash = p
        .vorschau_hash
        .clone()
        .filter(|h| !h.trim().is_empty())
        .ok_or_else(|| {
            ungueltig("the preview hash is missing", "Der Hash der Vorschau fehlt.")
                .next("Get the preview (rule.rollback_preview) and send its vorschau_hash.")
                .next_de("Vorschau abrufen")
        })?;
    let begruendung = p.begruendung.clone().filter(|b| !b.trim().is_empty()).ok_or_else(|| {
        ungueltig("the Begründung is missing", "Die Begründung fehlt.")
            .next("Say why the Regel's Buchungen are taken back.")
            .next_de("Begründung angeben")
    })?;
    if !p.auswahl.festgeschrieben.is_empty() {
        let Actor::Human { account_id } = actor else {
            return Err(Error::new(
                Code::NeedsHuman,
                "only a human who may give a Freigabe includes transmitted periods",
            )
            .de("Übermittelte Zeiträume bezieht nur ein Mensch mit Freigaberecht ein.")
            .next("Take back without transmitted periods, or ask a human with the Freigabe capability.")
            .next_de("ohne festgeschriebene Zeiträume zurücknehmen oder einen Menschen mit Freigaberecht bitten"));
        };
        let darf: bool = sqlx::query_scalar(
            "select exists(select 1 from mandant where inhaber_account_id = $1)
                 or exists(select 1 from zugriff where mitglied = $1 and zustand = 'erteilt' and not nur_lesen
                           and coalesce((rechte->>'release')::boolean, false))",
        )
        .bind(account_id.0)
        .fetch_one(ctx.db())
        .await?;
        if !darf {
            return Err(Error::new(
                Code::NeedsHuman,
                "only a human who may give a Freigabe includes transmitted periods",
            )
            .de("Übermittelte Zeiträume bezieht nur ein Mensch mit Freigaberecht ein.")
            .next_de("ohne festgeschriebene Zeiträume zurücknehmen oder einen Menschen mit Freigaberecht bitten"));
        }
        if let Some(session) = ctx.session {
            match decuma_commands::second_factor(&ctx.pool, *account_id, session, ctx.now).await? {
                decuma_commands::SecondFactor::Fresh => {}
                decuma_commands::SecondFactor::Stale => {
                    return Err(decuma_commands::second_factor_stale("including transmitted periods"));
                }
                decuma_commands::SecondFactor::Off => {
                    return Err(Error::new(
                        Code::SecondFactorRequired,
                        "including transmitted periods needs the second factor",
                    )
                    .de("Übermittelte Zeiträume einzubeziehen braucht den zweiten Faktor.")
                    .next("Set up the second factor, then retry.")
                    .next_de("zweiten Faktor einrichten, dann erneut versuchen"));
                }
            }
        }
    }
    Ok((hash, begruendung))
}

async fn pruefen(ctx: &mut Ctx, p: &ZuruecknehmenPayload, hash: &str) -> Result<Vorschau, Error> {
    let v = berechnen(ctx, p.regel_id, &p.auswahl).await?;
    if let Some(f) = v.folgeregeln.iter().find(|f| p.auswahl.mit_folgeregeln && f.aktiv) {
        return Err(konflikt(
            format!("the Folgeregel {:?} is active", f.name),
            format!("Die Folgeregel „{}“ ist aktiv.", f.name),
        )
        .next(format!("Pause the Folgeregel {:?} (rule.pause).", f.name))
        .next_de(format!("Folgeregel „{}“ pausieren", f.name)));
    }
    if v.teile > 1 && p.auswahl.teil.is_none() {
        return Err(ungueltig(
            format!("the selection holds more than {GRENZE} Buchungen"),
            format!("Die Auswahl umfasst mehr als {GRENZE} Buchungen."),
        )
        .next("Take it back in parts (auswahl.teil); the preview names them.")
        .next_de("in Teilen zurücknehmen, die Vorschau nennt sie"));
    }
    if v.vorschau_hash != hash {
        return Err(konflikt(
            "something changed since the preview",
            "Seit der Vorschau hat sich etwas geändert.",
        )
        .next("Look at the preview again (rule.rollback_preview).")
        .next_de("Vorschau erneut ansehen"));
    }
    if v.anzahl == 0 && v.vorschlaege == 0 && v.entwuerfe == 0 {
        let t: Vec<String> = v
            .uebersprungen
            .iter()
            .map(|g| format!("{} {}: {}", g.anzahl, g.grund, g.naechster_schritt))
            .collect();
        return Err(
            konflikt("nothing is left to take back", "Es gibt nichts mehr zurückzunehmen.")
                .next(if t.is_empty() {
                    "Nothing to do.".to_string()
                } else {
                    t.join("; ")
                })
                .next_de(if t.is_empty() {
                    "Nichts zu tun.".to_string()
                } else {
                    t.join("; ")
                }),
        );
    }
    Ok(v)
}

pub struct Zuruecknehmen;

impl Command for Zuruecknehmen {
    const NAME: &'static str = "rule.roll_back";
    const DESCRIPTION: &'static str = "Rücknahme: reverse everything a paused Regel booked, exactly as its preview (rule.rollback_preview) showed, in one transaction: a Storno per Buchung (a matched payment is released), the cases back in the inbox, open confirmations withdrawn, untouched Entwürfe discarded. Needs the preview hash and a Begründung. Cannot be undone; the corrected Regel is applied again with rule.apply_again.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::Sammelkorrektur);
    const BEI_NACHFRAGE: Option<&'static str> = Some("rule.stage_rollback");
    type Payload = ZuruecknehmenPayload;
    type Output = Zurueckgenommen;
    async fn replayed(out: Value, ctx: &mut Ctx) -> Result<Value, Error> {
        // The sums count what is left out.
        let alle = out.clone();
        let mut out = decuma_mandant::richtlinie::ohne_lohnzeilen(ctx, out).await?;
        if out != alle {
            out["count"] = Value::Null;
            out["brutto"] = Value::Null;
        }
        Ok(out)
    }
    async fn handle(p: ZuruecknehmenPayload, ctx: &mut Ctx) -> Result<Zurueckgenommen, Error> {
        let actor = ctx.actor.clone();
        let (hash, begruendung) = vorpruefen(ctx, &p, &actor).await?;
        let v = pruefen(ctx, &p, &hash).await?;
        let id = Uuid::new_v4();
        let origin = format!("Rücknahme {id} der Regel {}: {begruendung}", p.regel_id);
        let vorher: Vec<String> = v.zeitraeume.iter().map(|z| z.zustand.clone()).collect();
        let mut stornos = vec![];
        let mut vorgaenge: Vec<Uuid> = vec![];
        let mut geloest: BTreeSet<Uuid> = BTreeSet::new();
        for f in v.alle.iter().filter(|f| f.grund.is_none()) {
            if let Some(u) = f.umsatz_id {
                if geloest.insert(u) {
                    let r = ctx
                        .ausfuehren(
                            "bank_transaction.unassign",
                            json!({ "bank_transaction_id": u }),
                            Some(&origin),
                        )
                        .await?;
                    for s in r["storno_ids"].as_array().into_iter().flatten() {
                        if let Some(s) = s.as_str().and_then(|s| s.parse().ok()) {
                            stornos.push(StornoPaar {
                                buchung_id: f.buchung_id,
                                storno_id: s,
                            });
                        }
                    }
                }
                continue;
            }
            let r = ctx
                .ausfuehren("buchung.storno", json!({ "buchung_id": f.buchung_id }), Some(&origin))
                .await?;
            stornos.push(StornoPaar {
                buchung_id: f.buchung_id,
                storno_id: r["storno_id"].as_str().and_then(|s| s.parse().ok()).unwrap_or_default(),
            });
            if let Some(vg) = f.vorgang_id
                && !vorgaenge.contains(&vg)
            {
                vorgaenge.push(vg);
            }
        }
        sqlx::query("update bestaetigung set zustand = 'zurueckgezogen', entschieden_am = $2, entschieden_von = $3 where id = any($1)")
            .bind(&v.bestaetigungen)
            .bind(ctx.now)
            .bind(json!(ctx.actor))
            .execute(ctx.db())
            .await?;
        for (k, e) in &v.entwurf_ids {
            let (c, feld) = if k == "rechnung" {
                ("invoice.delete_draft", "invoice_id")
            } else {
                ("dunning_notice.discard", "dunning_notice_id")
            };
            ctx.ausfuehren(c, json!({ feld: e }), Some(&origin)).await?;
        }
        // The Meldungen after the Stornos: a void Freigabe and a Berichtigung are told exactly.
        let mut zeitraeume = v.zeitraeume.clone();
        for (z, zustand_vorher) in zeitraeume.iter_mut().zip(vorher) {
            if z.uebersprungen {
                continue;
            }
            if let Some(m) = nach_meldung(ctx, &v, &z.meldung).await? {
                if zustand_vorher == "freigegeben" && m.zustand != "freigegeben" {
                    ctx.warn(
                        "freigabe_verfaellt",
                        &format!("The Freigabe of {} is void; it is an Entwurf again.", m.bezeichnung),
                        &format!(
                            "Die Freigabe der {} ist verfallen; sie ist wieder ein Entwurf.",
                            m.bezeichnung
                        ),
                    );
                }
                if m.zustand == "berichtigung_noetig" {
                    let sinkt = z.umsatzsteuer > z.vorsteuer;
                    let (en, de) = if sinkt {
                        (
                            "It takes effect only once the Finanzamt agrees (§ 168 Satz 2 AO).",
                            "Sie wirkt erst mit Zustimmung des Finanzamts (§ 168 Satz 2 AO).",
                        )
                    } else {
                        (
                            "It is due without delay (§ 153 Abs. 1 AO).",
                            "Sie ist unverzüglich abzugeben (§ 153 Abs. 1 AO).",
                        )
                    };
                    ctx.warn(
                        "berichtigung_noetig",
                        &format!(
                            "{} needs a Berichtigung with its full new values (amount due now {}). {en}",
                            m.bezeichnung, m.zahllast
                        ),
                        &format!(
                            "{}: Berichtigung nötig, mit den vollständigen neuen Werten (Zahllast jetzt {}). {de}",
                            m.bezeichnung,
                            decuma_commands::Sprache::De.eur(m.zahllast)
                        ),
                    );
                }
                z.zustand = m.zustand;
            }
        }
        for w in v
            .warnungen
            .iter()
            .filter(|w| !["regel_aktiv", "freigabe_verfaellt", "berichtigung_noetig"].contains(&w.code.as_str()))
        {
            let t = w.text.clone();
            ctx.warn(&w.code, &t, &t);
        }
        let brutto = v.alle.iter().filter(|f| f.grund.is_none()).map(|f| f.brutto).sum();
        ctx.emit(
            "rule.rolled_back",
            json!({ "ruecknahme_id": id, "regel_id": p.regel_id, "anzahl": v.anzahl, "begruendung": begruendung }),
        );
        Ok(Zurueckgenommen {
            ruecknahme_id: id,
            regel_id: p.regel_id,
            begruendung,
            anzahl: Some(v.anzahl),
            brutto: Some(brutto),
            stornos,
            vorgaenge,
            abgleiche: v.abgleiche,
            vorschlaege: v.vorschlaege,
            entwuerfe: v.entwuerfe,
            uebersprungen: v.alle.into_iter().filter(|f| f.grund.is_some()).collect(),
            nicht_ruecknehmbar: v.nicht_ruecknehmbar,
            zeitraeume,
            teil: v.teil,
            teile: v.teile,
        })
    }
}

/// The Meldung as it stands now, by one day of the reversed lines in it.
async fn nach_meldung(ctx: &mut Ctx, v: &Vorschau, meldung: &str) -> Result<Option<decuma_meldung::Kurz>, Error> {
    let tage: Vec<NaiveDate> = v
        .alle
        .iter()
        .flat_map(|f| f.zeilen.iter().filter_map(|z| z.0))
        .collect();
    for d in tage {
        if let Some(m) = decuma_meldung::zum_tag(ctx, d).await?
            && m.meldung == meldung
        {
            return Ok(Some(m));
        }
    }
    Ok(None)
}

#[derive(Deserialize, schemars::JsonSchema)]
#[schemars(rename = "RuecknahmeVormerkenPayload")]
#[serde(deny_unknown_fields)]
pub struct VormerkenPayload {
    pub actor: Value,
    pub payload: ZuruecknehmenPayload,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Vorgemerkt {
    pub bestaetigung_id: Uuid,
}

/// When the Freigaberichtlinie asks (API-Schlüssel, Agent): one pending confirmation that carries
/// the preview and its hash; it is stale when the preview is.
pub struct Vormerken;

impl Command for Vormerken {
    const NAME: &'static str = "rule.stage_rollback";
    const FREIGABEKLASSE: Option<decuma_commands::Freigabeklasse> =
        Some(decuma_commands::Freigabeklasse::Administration);
    const RUN_BY: decuma_commands::RunBy = decuma_commands::RunBy::Installation;
    const DESCRIPTION: &'static str = "Record a Rücknahme the Freigaberichtlinie does not allow alone as a pending confirmation with its preview (the installation only).";
    type Payload = VormerkenPayload;
    type Output = Vorgemerkt;
    async fn handle(p: VormerkenPayload, ctx: &mut Ctx) -> Result<Vorgemerkt, Error> {
        if !matches!(ctx.actor, Actor::System { .. }) {
            return Err(
                Error::new(Code::NotAllowed, "only the installation records confirmations")
                    .de("Bestätigungen legt nur die Installation an."),
            );
        }
        let actor: Actor = serde_json::from_value(p.actor).map_err(|e| Error::new(Code::Internal, e.to_string()))?;
        let (hash, _) = vorpruefen(ctx, &p.payload, &actor).await?;
        let v = pruefen(ctx, &p.payload, &hash).await?;
        let begruendung = format!(
            "Rücknahme der Regel {}: Vorschau {hash}, {}",
            p.payload.regel_id,
            json!(actor)
        );
        let vorschau = json!({ "anzahl": v.anzahl, "brutto": v.brutto, "uebersprungen": v.uebersprungen, "zeitraeume": v.zeitraeume, "vorschau_hash": hash });
        sqlx::query(
            "insert into bestaetigung (mandant_id, id, regel_id, command, payload, begruendung, zustand, erstellt_am, vorschau)
             values ($1, $2, $3, 'rule.roll_back', $4, $5, 'offen', $6, $7) on conflict (begruendung) do nothing",
        )
        .bind(ctx.target.id())
        .bind(Uuid::new_v4())
        .bind(p.payload.regel_id)
        .bind(json!(p.payload))
        .bind(&begruendung)
        .bind(ctx.now)
        .bind(vorschau)
        .execute(ctx.db())
        .await?;
        let id: Uuid = sqlx::query_scalar("select id from bestaetigung where begruendung = $1")
            .bind(&begruendung)
            .fetch_one(ctx.db())
            .await?;
        Ok(Vorgemerkt { bestaetigung_id: id })
    }
}

// ---------- the Rücknahmen of a Regel, and applying it again ----------

#[derive(Serialize, schemars::JsonSchema)]
pub struct Rueckgekehrt {
    #[serde(rename = "case_id")]
    pub vorgang_id: Uuid,
    /// Still unbooked.
    pub offen: bool,
    /// The Regel as it now stands matches it.
    #[serde(rename = "matches", alias = "passt")]
    pub passt: bool,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Ruecknahme {
    #[serde(rename = "rollback_id")]
    pub ruecknahme_id: Uuid,
    pub am: DateTime<Utc>,
    pub actor: Value,
    #[serde(rename = "rationale")]
    pub begruendung: String,
    /// Absent with `brutto` when it counts payroll, for whoever lacks "Sieht Lohn".
    #[serde(rename = "count")]
    pub anzahl: Option<usize>,
    pub brutto: Option<Betrag>,
    /// The skipped items not settled since (a Buchung reversed or corrected since is settled).
    pub uebersprungen: Vec<Value>,
    #[serde(rename = "cases")]
    pub vorgaenge: Vec<Rueckgekehrt>,
}

async fn ruecknahmen(ctx: &mut Ctx, regel_id: Uuid, nur: Option<Uuid>) -> Result<Vec<Ruecknahme>, Error> {
    let r = regel::lesen(ctx, regel_id).await?;
    let typ = ereignisse::typ(&r.regel.ausloeser);
    let rows: Vec<(DateTime<Utc>, Value, Value)> = sqlx::query_as(
        "select at, actor, result from command_log where command = 'rule.roll_back' and payload->>'rule_id' = $1
           and ($2::text is null or result->>'rollback_id' = $2) order by seq desc",
    )
    .bind(regel_id.to_string())
    .bind(nur.map(|n| n.to_string()))
    .fetch_all(ctx.db())
    .await?;
    // A payroll Buchung or case only with "Sieht Lohn" (the filter of every read).
    let verborgen = decuma_mandant::richtlinie::lohn_verborgen(ctx).await?;
    let mut out = vec![];
    for (am, actor, res) in rows {
        let mut uebersprungen = vec![];
        for f in res["uebersprungen"].as_array().into_iter().flatten() {
            let id: Option<Uuid> = f["buchung_id"].as_str().and_then(|s| s.parse().ok());
            let erledigt: bool = sqlx::query_scalar("select exists(select 1 from buchung where storno_von = $1)")
                .bind(id)
                .fetch_one(ctx.db())
                .await?;
            if !erledigt && !decuma_mandant::richtlinie::nennt(f, &verborgen) && f["reason"] != "bereits_storniert" {
                uebersprungen.push(f.clone());
            }
        }
        let mut vorgaenge = vec![];
        for v in res["cases"].as_array().into_iter().flatten() {
            let Some(vid) = v.as_str().and_then(|s| s.parse::<Uuid>().ok()) else {
                continue;
            };
            if verborgen.contains_key(&vid) {
                continue;
            }
            let (offen, w) = werte_vorgang(ctx, vid).await?;
            let passt = offen && typ.is_some_and(|t| r.regel.bedingung.as_ref().is_none_or(|b| b.gilt(&w, t.felder)));
            vorgaenge.push(Rueckgekehrt {
                vorgang_id: vid,
                offen,
                passt,
            });
        }
        let lohn = decuma_mandant::richtlinie::nennt(&res, &verborgen);
        out.push(Ruecknahme {
            ruecknahme_id: res["rollback_id"]
                .as_str()
                .and_then(|s| s.parse().ok())
                .unwrap_or_default(),
            am,
            actor,
            begruendung: res["rationale"].as_str().unwrap_or_default().into(),
            anzahl: (!lohn).then(|| res["count"].as_u64().unwrap_or(0) as usize),
            brutto: (!lohn).then(|| res["brutto"].as_str().and_then(|s| s.parse().ok()).unwrap_or_default()),
            uebersprungen,
            vorgaenge,
        });
    }
    Ok(out)
}

/// Whether a returned Vorgang is unbooked, and the values of its Event `case.ready`.
async fn werte_vorgang(ctx: &mut Ctx, vorgang: Uuid) -> Result<(bool, serde_json::Map<String, Value>), Error> {
    let row: Option<(String, Option<Uuid>)> = sqlx::query_as(
        "select v.zustand, (select b.id from beleg b where b.vorgang_id = v.id order by b.nummer limit 1) from vorgang v where v.id = $1",
    )
    .bind(vorgang)
    .fetch_optional(ctx.db())
    .await?;
    let Some((zustand, beleg)) = row else {
        return Ok((false, Default::default()));
    };
    let typ = ereignisse::typ("case.ready").expect("known type");
    let w = ereignisse::werte(ctx.db(), typ, &json!({ "vorgang_id": vorgang, "beleg_id": beleg })).await?;
    Ok((zustand != "gebucht" && zustand != "erledigt_ohne_buchung", w))
}

pub struct RuecknahmenLesen;

impl Command for RuecknahmenLesen {
    const NAME: &'static str = "rule.rollbacks";
    const DESCRIPTION: &'static str = "The Rücknahmen of a Regel, newest first: who, when, Begründung, counts, the skip list as it stands (it shrinks as items are settled) and the returned cases with whether the Regel as it now stands matches each (the preview of rule.apply_again).";
    const KIND: Kind = Kind::Query;
    type Payload = regel::RegelId;
    type Output = Vec<Ruecknahme>;
    async fn handle(p: regel::RegelId, ctx: &mut Ctx) -> Result<Vec<Ruecknahme>, Error> {
        ruecknahmen(ctx, p.regel_id, None).await
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ErneutPayload {
    #[serde(rename = "rule_id")]
    pub regel_id: Uuid,
    #[serde(rename = "rollback_id")]
    pub ruecknahme_id: Uuid,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Erneut {
    /// Booked by the Regel now.
    #[serde(rename = "posted")]
    pub gebucht: Vec<Uuid>,
    /// Waiting for a person's confirmation (Freigaberichtlinie).
    pub vorgemerkt: Vec<Uuid>,
    /// The condition no longer matches, or the Command was refused: they stay in the Eingang.
    pub im_eingang: Vec<Uuid>,
}

pub struct ErneutAnwenden;

impl Command for ErneutAnwenden {
    const NAME: &'static str = "rule.apply_again";
    const DESCRIPTION: &'static str = "Apply the Regel as it now stands to the cases one of its Rücknahmen returned that are still unbooked, as Actor Regel under the Freigaberichtlinie; the preview is rule.rollbacks. cases the condition no longer matches stay in the inbox.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    /// Books through the Command of the Regel, which it runs as the Regel.
    const BOOKS_BELEGE: bool = true;
    type Payload = ErneutPayload;
    type Output = Erneut;
    async fn replayed(out: Value, ctx: &mut Ctx) -> Result<Value, Error> {
        decuma_mandant::richtlinie::ohne_lohnzeilen(ctx, out).await
    }
    async fn handle(p: ErneutPayload, ctx: &mut Ctx) -> Result<Erneut, Error> {
        let r = regel::lesen(ctx, p.regel_id).await?;
        if !r.aktiv {
            return Err(konflikt("the Regel is paused", "Die Regel ist pausiert.")
                .next("Switch the Regel on (rule.activate), then apply it again.")
                .next_de("Regel fortsetzen"));
        }
        // A payroll Regel only with "Sieht Lohn", as rule.activate (it acts with its owner's rights).
        if regel::lohn_verwehrt(ctx, &r.regel).await? {
            return Err(Error::new(
                Code::NotAllowed,
                "this Regel is for payroll; that needs the right \"Sees payroll\", which your Zugriff does not include",
            )
            .de("Diese Regel ist für den Lohn; dafür braucht dein Zugriff das Recht „Sieht Lohn“; er enthält es nicht.")
            .next("Ask the Inhaber for the right.")
            .next_de("Bitte den Inhaber um das Recht."));
        }
        let rn = ruecknahmen(ctx, p.regel_id, Some(p.ruecknahme_id))
            .await?
            .pop()
            .ok_or_else(|| Error::new(Code::NotFound, "no such Rücknahme").de("Diese Rücknahme gibt es nicht."))?;
        let mut out = Erneut {
            gebucht: vec![],
            vorgemerkt: vec![],
            im_eingang: vec![],
        };
        let person = ctx.actor.clone();
        for v in rn.vorgaenge.iter().filter(|v| v.offen) {
            if !v.passt {
                out.im_eingang.push(v.vorgang_id);
                continue;
            }
            let (_, w) = werte_vorgang(ctx, v.vorgang_id).await?;
            let payload = einsetzen(&r.regel.aktion.payload, &w);
            let b = format!(
                "Regel {}: Rücknahme {}, Vorgang {}",
                r.regel_id, p.ruecknahme_id, v.vorgang_id
            );
            sqlx::query("savepoint erneut").execute(ctx.db()).await?;
            ctx.actor = Actor::Regel { id: r.regel_id };
            let res = ctx.ausfuehren(&r.regel.aktion.command, payload.clone(), Some(&b)).await;
            ctx.actor = person.clone();
            match res {
                Ok(_) => {
                    sqlx::query("release savepoint erneut").execute(ctx.db()).await?;
                    out.gebucht.push(v.vorgang_id);
                }
                Err(e) if e.code == Code::Internal => return Err(e),
                Err(e) => {
                    sqlx::query("rollback to savepoint erneut").execute(ctx.db()).await?;
                    if e.code == Code::NeedsHuman {
                        sqlx::query(
                            "insert into bestaetigung (mandant_id, id, regel_id, command, payload, begruendung, zustand, erstellt_am)
                             values ($1, $2, $3, $4, $5, $6, 'offen', $7) on conflict (begruendung) do nothing",
                        )
                        .bind(ctx.target.id())
                        .bind(Uuid::new_v4())
                        .bind(r.regel_id)
                        .bind(&r.regel.aktion.command)
                        .bind(&payload)
                        .bind(&b)
                        .bind(ctx.now)
                        .execute(ctx.db())
                        .await?;
                        out.vorgemerkt.push(v.vorgang_id);
                    } else {
                        out.im_eingang.push(v.vorgang_id);
                    }
                }
            }
        }
        Ok(out)
    }
}

/// After a Rücknahme, a Regel switched on again without a change warns (it may be the data).
pub(crate) async fn unveraendert(ctx: &mut Ctx, regel_id: Uuid) -> Result<bool, Error> {
    Ok(sqlx::query_scalar(
        "select coalesce((select max(seq) from command_log where command = 'rule.roll_back' and payload->>'rule_id' = $1), 0)
              > coalesce((select max(seq) from command_log where command = 'rule.update' and payload->>'rule_id' = $1), 0)",
    )
    .bind(regel_id.to_string())
    .fetch_one(ctx.db())
    .await?)
}
