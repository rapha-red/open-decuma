//! The shared part of a Meldung whose values come from records other than Buchungen (ADR 0037):
//! the Einkommensteuererklärung, the Lohnsteuer-Anmeldung, later the typed Angaben of the yearly
//! returns. The Meldungsart computes its values and its Meldungsstand; this module holds what is
//! the same for every such Meldung on the tables of Filing 1 (`meldung_freigabe`, `uebermittlung`,
//! `uebermittlung_ergebnis`, `uebermittelt`): the Freigabe bound to the hash, the Übermittlung by
//! hand with its Transferticket, the record of a Meldung filed elsewhere, the version of a
//! Berichtigung and the difference between transmitted and computed values. The Commands stay
//! with their Meldungsart: each declares the Freigabe mark (human of the Mandant, second factor,
//! the Freigaberichtlinie row of D-260 through `FREIGABEKLASSE = Filing`).

use chrono::{DateTime, NaiveDate, Utc};
use decuma_commands::{Ctx, Error};
use decuma_core::Uuid;
use serde_json::Value;

use crate::{conflict, internal, validation};

/// The newest Freigabe of one version.
pub struct Freigabe {
    pub id: Uuid,
    pub version: i32,
    pub hash: Vec<u8>,
    pub stand: Value,
    pub stammdaten: Value,
    pub am: DateTime<Utc>,
}

/// A transmitted (accepted) version: by hand with its Transferticket, or filed elsewhere.
pub struct Gesendet {
    pub version: i32,
    pub uebermittlung_id: Uuid,
    pub weg: String,
    pub stand: Value,
    pub transferticket: Option<String>,
    pub uebermittelt_am: Option<NaiveDate>,
    /// When the Übermittlung was recorded.
    pub erfasst_am: Option<DateTime<Utc>>,
}

/// What is recorded about one Meldung.
pub struct Fakten {
    /// Every transmitted version, oldest first.
    pub gesendet: Vec<Gesendet>,
    /// The newest Freigabe of `version`, the one of the current hash first.
    pub freigabe: Option<Freigabe>,
    /// The version the current values would be transmitted as.
    pub version: i32,
}

/// The version the computed values (without the mark of a Berichtigung) are transmitted as: the
/// last transmitted one while they equal what it sent (nothing to transmit), the next one when
/// they differ (a Berichtigung), 1 before any.
pub fn version(gesendet: &[Gesendet], werte: &Value) -> i32 {
    match gesendet.last() {
        None => 1,
        Some(g) if ohne_berichtigung(&g.stand["werte"]) == ohne_berichtigung(werte) => g.version,
        Some(g) => g.version + 1,
    }
}

impl Fakten {
    pub async fn laden(
        ctx: &mut Ctx,
        meldung: &str,
        gesendet: Vec<Gesendet>,
        version: i32,
        hash: &[u8],
    ) -> Result<Self, Error> {
        let freigabe = freigabe(ctx, meldung, version, hash).await?;
        Ok(Self {
            gesendet,
            freigabe,
            version,
        })
    }
    /// The values computed now were transmitted already.
    pub fn bereits_uebermittelt(&self) -> bool {
        self.gesendet.last().is_some_and(|g| g.version == self.version)
    }
    /// `gueltig`, `verbraucht` (its version was transmitted) or `verfallen` (a value changed).
    pub fn freigabe_zustand(&self, hash: &[u8]) -> Option<&'static str> {
        self.freigabe.as_ref().map(|f| {
            if self.gesendet.iter().any(|g| g.version == f.version) {
                "verbraucht"
            } else if f.hash == hash {
                "gueltig"
            } else {
                "verfallen"
            }
        })
    }
    /// The Freigabe of exactly the current values, unused.
    pub fn gueltige(&self, hash: &[u8]) -> Option<&Freigabe> {
        (self.freigabe_zustand(hash) == Some("gueltig"))
            .then_some(self.freigabe.as_ref())
            .flatten()
    }
}

fn ohne_berichtigung(w: &Value) -> Value {
    let mut w = w.clone();
    if let Some(o) = w.as_object_mut() {
        o.remove("10");
    }
    w
}

/// Every accepted Übermittlung of a Meldung, oldest version first.
pub async fn gesendet(ctx: &mut Ctx, meldung: &str) -> Result<Vec<Gesendet>, Error> {
    type Row = (
        i32,
        Uuid,
        String,
        Value,
        Option<String>,
        Option<NaiveDate>,
        Option<DateTime<Utc>>,
    );
    let rows: Vec<Row> = sqlx::query_as(
        "select t.version, u.id, u.weg, u.stand, e.transferticket, e.uebermittelt_am, e.erfasst_am
           from uebermittelt t join uebermittlung u on u.id = t.uebermittlung_id
           left join uebermittlung_ergebnis e on e.uebermittlung_id = u.id
          where t.meldung = $1 order by t.version",
    )
    .bind(meldung)
    .fetch_all(ctx.db())
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| Gesendet {
            version: r.0,
            uebermittlung_id: r.1,
            weg: r.2,
            stand: r.3,
            transferticket: r.4,
            uebermittelt_am: r.5,
            erfasst_am: r.6,
        })
        .collect())
}

/// The newest Freigabe of a version, the one of `hash` first.
pub async fn freigabe(ctx: &mut Ctx, meldung: &str, version: i32, hash: &[u8]) -> Result<Option<Freigabe>, Error> {
    type Row = (Uuid, i32, Vec<u8>, Value, Value, DateTime<Utc>);
    let r: Option<Row> = sqlx::query_as(
        "select id, version, hash, stand, stammdaten, erstellt_am from meldung_freigabe where meldung = $1 and version = $2
          order by hash = $3 desc, erstellt_am desc, id desc limit 1",
    )
    .bind(meldung)
    .bind(version)
    .bind(hash)
    .fetch_optional(ctx.db())
    .await?;
    Ok(r.map(|r| Freigabe {
        id: r.0,
        version: r.1,
        hash: r.2,
        stand: r.3,
        stammdaten: r.4,
        am: r.5,
    }))
}

/// A Freigabe to store: the Meldungsstand the person saw and its hash.
pub struct NeueFreigabe<'a> {
    pub meldung: &'a str,
    pub version: i32,
    pub hash: &'a [u8],
    pub stand: &'a Value,
    /// What stands behind each value (snapshot of the records).
    pub werte: Value,
    pub formular: &'a str,
    pub formular_ab: NaiveDate,
    pub stammdaten: Value,
}

pub async fn freigabe_speichern(ctx: &mut Ctx, f: NeueFreigabe<'_>) -> Result<Uuid, Error> {
    let id = Uuid::new_v4();
    let actor = serde_json::to_value(&ctx.actor).map_err(internal)?;
    sqlx::query(
        "insert into meldung_freigabe (mandant_id, id, meldung, version, hash, stand, werte, formular, formular_ab,
           stammdaten, ohne_vorgaenge, actor, erstellt_am) values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, '{}', $11, $12)",
    )
    .bind(ctx.target.id())
    .bind(id)
    .bind(f.meldung)
    .bind(f.version)
    .bind(f.hash)
    .bind(f.stand)
    .bind(f.werte)
    .bind(f.formular)
    .bind(f.formular_ab)
    .bind(f.stammdaten)
    .bind(actor)
    .bind(ctx.now)
    .execute(ctx.db())
    .await?;
    Ok(id)
}

/// An Übermittlung to begin: by hand (`von_hand`, with the input sheet as protocol and its
/// Freigabe) or recorded as filed elsewhere (`extern`, without one).
pub struct Beginn<'a> {
    pub meldung: &'a str,
    pub meldungsart: &'a str,
    pub von: NaiveDate,
    pub bis: NaiveDate,
    pub version: i32,
    pub freigabe_id: Option<Uuid>,
    pub weg: &'a str,
    pub hash: &'a [u8],
    pub stand: &'a Value,
    pub stammdaten: &'a Value,
    pub protokoll: Option<Value>,
}

pub async fn uebermittlung_beginnen(ctx: &mut Ctx, b: Beginn<'_>) -> Result<Uuid, Error> {
    let id = Uuid::new_v4();
    let actor = serde_json::to_value(&ctx.actor).map_err(internal)?;
    sqlx::query(
        "insert into uebermittlung (mandant_id, id, meldung, meldungsart, von, bis, version, freigabe_id, weg, hash, stand,
           stammdaten, protokoll, actor, begonnen_am) values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15)",
    )
    .bind(ctx.target.id())
    .bind(id)
    .bind(b.meldung)
    .bind(b.meldungsart)
    .bind(b.von)
    .bind(b.bis)
    .bind(b.version)
    .bind(b.freigabe_id)
    .bind(b.weg)
    .bind(b.hash)
    .bind(b.stand)
    .bind(b.stammdaten)
    .bind(b.protokoll)
    .bind(actor)
    .bind(ctx.now)
    .execute(ctx.db())
    .await?;
    Ok(id)
}

/// The newest Übermittlung begun for a Freigabe.
pub async fn begonnene(ctx: &mut Ctx, freigabe_id: Uuid) -> Result<Option<Uuid>, Error> {
    Ok(
        sqlx::query_scalar("select id from uebermittlung where freigabe_id = $1 order by begonnen_am desc limit 1")
            .bind(freigabe_id)
            .fetch_optional(ctx.db())
            .await?,
    )
}

/// Records the Übermittlung as accepted with its Transferticket and day: the version is
/// transmitted, its Freigabe used up. A second record of the same version is refused by the
/// primary key of `uebermittelt`.
pub async fn angenommen(
    ctx: &mut Ctx,
    uebermittlung_id: Uuid,
    meldung: &str,
    version: i32,
    transferticket: &str,
    am: NaiveDate,
) -> Result<(), Error> {
    let actor = serde_json::to_value(&ctx.actor).map_err(internal)?;
    sqlx::query(
        "insert into uebermittlung_ergebnis (mandant_id, uebermittlung_id, ergebnis, transferticket, uebermittelt_am, actor, erfasst_am)
         values ($1, $2, 'angenommen', $3, $4, $5, $6)",
    )
    .bind(ctx.target.id())
    .bind(uebermittlung_id)
    .bind(transferticket)
    .bind(am)
    .bind(actor)
    .bind(ctx.now)
    .execute(ctx.db())
    .await?;
    sqlx::query("insert into uebermittelt (mandant_id, meldung, version, uebermittlung_id) values ($1, $2, $3, $4)")
        .bind(ctx.target.id())
        .bind(meldung)
        .bind(version)
        .bind(uebermittlung_id)
        .execute(ctx.db())
        .await?;
    Ok(())
}

/// The keys whose transmitted and computed values differ: (key, transmitted, computed).
pub fn abweichungen(alt: &Value, neu: &Value) -> Vec<(String, Option<String>, Option<String>)> {
    let alt = alt.as_object().cloned().unwrap_or_default();
    let neu = neu.as_object().cloned().unwrap_or_default();
    let mut keys: Vec<&String> = alt.keys().chain(neu.keys()).collect();
    keys.sort();
    keys.dedup();
    keys.into_iter()
        .filter(|k| alt.get(*k) != neu.get(*k))
        .map(|k| {
            (
                k.clone(),
                alt.get(k).and_then(|x| x.as_str().map(String::from)),
                neu.get(k).and_then(|x| x.as_str().map(String::from)),
            )
        })
        .collect()
}

/// The Transferticket as typed, trimmed; empty is refused.
pub fn transferticket(t: &str) -> Result<String, Error> {
    let t = t.trim();
    if t.is_empty() {
        return Err(validation("transferticket is empty", "Das Transferticket fehlt."));
    }
    Ok(t.to_string())
}

pub fn hash_geaendert() -> Error {
    conflict(
        "the values changed since you saw them",
        "Die Werte haben sich geändert, seit du sie gesehen hast.",
        "Read the Meldung again and release again.",
        "Meldung neu ansehen und erneut freigeben",
    )
}

pub fn nicht_freigegeben() -> Error {
    conflict(
        "the Meldung has no Freigabe",
        "Die Meldung ist nicht freigegeben.",
        "Release it first.",
        "erst freigeben",
    )
}

pub fn keine_gueltige() -> Error {
    conflict(
        "no valid Freigabe of the current values",
        "Keine gültige Freigabe der aktuellen Werte.",
        "Release again and use the new input sheet.",
        "erneut freigeben, neues Eingabeblatt verwenden",
    )
}

pub fn verfallen() -> Error {
    conflict(
        "a value changed since the Freigabe",
        "Ein Wert hat sich seit der Freigabe geändert.",
        "Release again and use the new input sheet.",
        "erneut freigeben, neues Eingabeblatt verwenden",
    )
}

pub fn nicht_begonnen() -> Error {
    conflict(
        "no Übermittlung was started",
        "Keine Übermittlung begonnen.",
        "Open the input sheet.",
        "Eingabeblatt öffnen",
    )
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    fn g(version: i32, werte: serde_json::Value) -> super::Gesendet {
        super::Gesendet {
            version,
            uebermittlung_id: decuma_core::Uuid::nil(),
            weg: "von_hand".into(),
            stand: json!({ "werte": werte }),
            transferticket: None,
            uebermittelt_am: None,
            erfasst_am: None,
        }
    }

    /// A Berichtigung is the next version; equal values (the mark aside) are the transmitted one.
    #[test]
    fn version_der_berichtigung() {
        assert_eq!(super::version(&[], &json!({"83": "1.00"})), 1);
        let v1 = [g(1, json!({"83": "1.00"}))];
        assert_eq!(super::version(&v1, &json!({"83": "1.00"})), 1);
        assert_eq!(super::version(&v1, &json!({"83": "2.00"})), 2);
        let v2 = [g(1, json!({"83": "1.00"})), g(2, json!({"83": "2.00", "10": "1"}))];
        assert_eq!(super::version(&v2, &json!({"83": "2.00"})), 2);
    }

    #[test]
    fn abweichungen_nennt_jeden_geaenderten_schluessel() {
        let a = super::abweichungen(
            &json!({"42": "1.00", "61": "2.00"}),
            &json!({"42": "1.00", "83": "3.00"}),
        );
        assert_eq!(
            a,
            vec![
                ("61".into(), Some("2.00".into()), None),
                ("83".into(), None, Some("3.00".into()))
            ]
        );
    }
}
