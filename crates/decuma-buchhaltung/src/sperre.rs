//! The year lock of Year-end 1 (ADR 0042) as every Buchung sees it: a Buchung dated in a locked
//! Wirtschaftsjahr is refused with the next step to begin its Berichtigung; during a Berichtigung it
//! is accepted and carries the reference. A layer of the product on top of the protection every
//! Buchung has from the moment it is captured (kb jahresabschluss/jahreswechsel-eroeffnung-und-
//! festschreibung.md, GoBD Rz. 58, 108, 110).

use chrono::{Datelike, NaiveDate};
use decuma_commands::{Code, Ctx, Error};
use decuma_core::Uuid;

/// The month the Wirtschaftsjahr begins with, valid on `tag` (master data, default January).
pub async fn wj_monat(ctx: &mut Ctx, tag: NaiveDate) -> Result<u32, Error> {
    let v: Option<serde_json::Value> = sqlx::query_scalar(
        "select wert from stammdaten_stand where feld = 'wirtschaftsjahr_beginn_monat' and gueltig_ab <= $1
         order by gueltig_ab desc limit 1",
    )
    .bind(tag)
    .fetch_optional(ctx.db())
    .await?;
    Ok(v.and_then(|v| v.as_u64()).filter(|m| (1..=12).contains(m)).unwrap_or(1) as u32)
}

/// The Wirtschaftsjahr that holds a day, named by the year of its Stichtag.
pub fn wj_jahr(d: NaiveDate, wj_monat: u32) -> i32 {
    if wj_monat == 1 || d.month() < wj_monat {
        d.year()
    } else {
        d.year() + 1
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lage {
    Offen,
    Gesperrt,
    /// Opened again as a named Berichtigung.
    Berichtigung(Uuid),
}

/// Whether a payment on `tag` moves with the correction of the Buchung `alt`: its Wirtschaftsjahr is open, or under
/// the Berichtigung that also holds `alt` (the year being amended). Nothing moves out of a locked year or out of
/// another year's Berichtigung.
pub(crate) async fn offen_am(ctx: &mut Ctx, betrieb: Uuid, tag: NaiveDate, alt: Uuid) -> Result<bool, Error> {
    Ok(match lage_am(ctx, betrieb, tag).await? {
        Lage::Offen => true,
        Lage::Gesperrt => false,
        b => {
            let d: NaiveDate = sqlx::query_scalar("select datum from buchung where id = $1")
                .bind(alt)
                .fetch_one(ctx.db())
                .await?;
            lage_am(ctx, betrieb, d).await? == b
        }
    })
}

async fn lage_am(ctx: &mut Ctx, betrieb: Uuid, tag: NaiveDate) -> Result<Lage, Error> {
    let m = wj_monat(ctx, tag).await?;
    lage(ctx, betrieb, wj_jahr(tag, m)).await
}

/// The state of a Wirtschaftsjahr: a Berichtigung no lock row closes is open; else a lock row locks.
pub async fn lage(ctx: &mut Ctx, betrieb: Uuid, jahr: i32) -> Result<Lage, Error> {
    let offen: Option<Uuid> = sqlx::query_scalar(
        "select b.id from berichtigung b where b.betrieb_id = $1 and b.jahr = $2
           and not exists (select 1 from jahressperre s where s.berichtigung_id = b.id) limit 1",
    )
    .bind(betrieb)
    .bind(jahr)
    .fetch_optional(ctx.db())
    .await?;
    if let Some(id) = offen {
        return Ok(Lage::Berichtigung(id));
    }
    let gesperrt: bool =
        sqlx::query_scalar("select exists(select 1 from jahressperre where betrieb_id = $1 and jahr = $2)")
            .bind(betrieb)
            .bind(jahr)
            .fetch_one(ctx.db())
            .await?;
    Ok(if gesperrt { Lage::Gesperrt } else { Lage::Offen })
}

pub fn gesperrt(jahr: i32) -> Error {
    Error::new(
        Code::Conflict,
        format!("the year {jahr} is locked with its Jahresabschluss; a Buchung dated in it is refused"),
    )
    .de(format!(
        "Das Jahr {jahr} ist mit seinem Jahresabschluss festgeschrieben; eine Buchung mit Datum in diesem Jahr ist nicht möglich. Jede Buchung ist ohnehin ab ihrer Erfassung geschützt; die Festschreibung des Jahres kommt hinzu."
    ))
    .next(format!(
        "Begin the Berichtigung of the year {jahr} (year.start_amendment), or book in the open year."
    ))
    .next_de(format!("Berichtigung des Jahres {jahr} beginnen oder im offenen Jahr buchen"))
}

/// The check of journal::buchen: Err for a locked year, the Berichtigung a Buchung belongs to, and
/// the warnings of a Buchung in a year whose Jahresabschluss is aufgestellt.
pub async fn pruefen(ctx: &mut Ctx, betrieb: Uuid, datum: NaiveDate) -> Result<Option<Uuid>, Error> {
    let m = wj_monat(ctx, datum).await?;
    let jahr = wj_jahr(datum, m);
    let berichtigung = match lage(ctx, betrieb, jahr).await? {
        Lage::Gesperrt => return Err(gesperrt(jahr)),
        Lage::Berichtigung(id) => Some(id),
        Lage::Offen => None,
    };
    let aufgestellt: bool =
        sqlx::query_scalar("select exists(select 1 from jahresabschluss where betrieb_id = $1 and jahr = $2)")
            .bind(betrieb)
            .bind(jahr)
            .fetch_one(ctx.db())
            .await?;
    if aufgestellt {
        ctx.warn(
            "closing_superseded",
            &format!("The Jahresabschluss {jahr} is aufgestellt; this Buchung makes it out of date. Prepare it again before the year is locked."),
            &format!("Der Jahresabschluss {jahr} ist aufgestellt; diese Buchung macht ihn überholt. Stelle ihn neu auf, bevor das Jahr festgeschrieben wird."),
        );
    }
    Ok(berichtigung)
}
