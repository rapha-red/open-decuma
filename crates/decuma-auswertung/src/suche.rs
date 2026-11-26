//! The one search of the shell (D-245): Vorgänge, Belege and Buchungen of the Mandant by text, an
//! amount in German notation, a date or a number. PostgreSQL only, a limit per kind; row-level
//! security keeps it to the Mandant. Rechnungen and Geschäftspartner join when their tables exist.

use chrono::NaiveDate;
use decuma_commands::{Code, Command, Ctx, Error, Kind, Sprache};
use decuma_core::{Betrag, Uuid};
use serde::{Deserialize, Serialize};

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SuchePayload {
    /// At least two characters.
    pub text: String,
    /// Only this kind (vorgang, beleg, buchung): "Alle n anzeigen".
    #[serde(default)]
    #[serde(rename = "kind")]
    pub art: Option<String>,
    /// Hits per kind, default 5, at most 100.
    #[serde(default)]
    pub je_art: Option<i64>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Treffer {
    #[serde(rename = "kind")]
    pub art: String,
    pub id: Uuid,
    pub zeile: String,
    #[serde(rename = "date")]
    pub datum: Option<NaiveDate>,
    #[serde(rename = "amount")]
    pub betrag: Option<Betrag>,
    pub href: String,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Gruppe {
    #[serde(rename = "kind")]
    pub art: String,
    /// Every hit of the kind; `treffer` holds at most `je_art`.
    #[serde(rename = "count")]
    pub anzahl: i64,
    #[serde(rename = "hits")]
    pub treffer: Vec<Treffer>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Durchsucht {
    #[serde(rename = "kind")]
    pub art: String,
    pub felder: Vec<String>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct SucheAusgabe {
    pub text: String,
    #[serde(rename = "groups")]
    pub gruppen: Vec<Gruppe>,
    #[serde(rename = "searched")]
    pub durchsucht: Vec<Durchsucht>,
}

/// An amount typed in German notation: with a comma to the cent (a range of one cent), without one
/// every amount of that many whole euros. Returns the range [von, bis).
pub fn betrag_bereich(t: &str) -> Option<(Betrag, Betrag)> {
    let t = t.trim().trim_end_matches('€').trim();
    let ohne_tsd = t.replace('.', "");
    if let Some((g, c)) = ohne_tsd.split_once(',') {
        if g.is_empty()
            || !g.bytes().all(|b| b.is_ascii_digit())
            || c.is_empty()
            || c.len() > 2
            || !c.bytes().all(|b| b.is_ascii_digit())
        {
            return None;
        }
        let v: Betrag = format!("{g}.{c}").parse().ok()?;
        return Some((v, v + Betrag::new(1, 2)));
    }
    // Without a comma: digits, optionally with dots between groups of three.
    let gruppen_ok = t
        .split('.')
        .enumerate()
        .all(|(i, x)| !x.is_empty() && x.bytes().all(|b| b.is_ascii_digit()) && (i == 0 || x.len() == 3));
    if !gruppen_ok {
        return None;
    }
    let v: Betrag = ohne_tsd.parse().ok()?;
    Some((v, v + Betrag::ONE))
}

fn datum(t: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(t.trim(), "%d.%m.%Y").ok()
}

type Row = (Uuid, String, Option<NaiveDate>, Option<Betrag>, i64, i64);

pub struct Suche;

impl Command for Suche {
    const NAME: &'static str = "search";
    const DESCRIPTION: &'static str = "One search over Vorgänge, Belege and Buchungen of the Mandant: text, an amount in German notation, a date or a number; results grouped by kind, each with one line and its link.";
    const KIND: Kind = Kind::Query;
    type Payload = SuchePayload;
    type Output = SucheAusgabe;
    async fn handle(p: SuchePayload, ctx: &mut Ctx) -> Result<SucheAusgabe, Error> {
        let text = p.text.trim().to_string();
        if text.chars().count() < 2 || text.chars().count() > 200 {
            return Err(Error::new(Code::Validation, "the search needs 2 to 200 characters")
                .de("Die Suche braucht 2 bis 200 Zeichen.")
                .next("Type at least two characters.")
                .next_de("Gib mindestens zwei Zeichen ein."));
        }
        let je = p.je_art.unwrap_or(5).clamp(1, 100);
        let muster = format!(
            "%{}%",
            text.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_")
        );
        let (bv, bb) = betrag_bereich(&text).map_or((None, None), |(a, b)| (Some(a), Some(b)));
        let tag = datum(&text);
        let nummer: Option<i64> = text.parse().ok();
        let de = ctx.sprache == Sprache::De;
        let mut gruppen = vec![];
        let will = |a: &str| p.art.as_deref().is_none_or(|x| x == a);
        if will("vorgang") {
            let rows: Vec<Row> = sqlx::query_as(
                "with d as (
                   select v.id, v.erstellt_am, x.felder
                   from vorgang v
                   left join lateral (select d.felder from beleg b join belegdaten d on d.beleg_id = b.id
                                      where b.vorgang_id = v.id order by d.erfasst_am desc limit 1) x on true)
                 select id, coalesce(felder->'aussteller'->>'wert', ''), (felder->'belegdatum'->>'wert')::date,
                        (felder->'brutto'->>'wert')::numeric, count(*) over (), 0::bigint
                 from d
                 where felder->'aussteller'->>'wert' ilike $1
                    or (felder->'zeilen')::text ilike $1
                    or ($2::numeric is not null and (felder->'brutto'->>'wert')::numeric >= $2 and (felder->'brutto'->>'wert')::numeric < $3)
                    or ($4::date is not null and (felder->'belegdatum'->>'wert')::date = $4)
                 order by erstellt_am desc limit $5",
            )
            .bind(&muster)
            .bind(bv)
            .bind(bb)
            .bind(tag)
            .bind(je)
            .fetch_all(ctx.db())
            .await?;
            gruppen.push(gruppe("vorgang", rows, |id| format!("#/eingang/{id}"), de));
        }
        if will("beleg") {
            let rows: Vec<Row> = sqlx::query_as(
                "with d as (
                   select b.id, b.nummer, b.eingang_am, coalesce(x.felder, '{}'::jsonb) as felder
                   from beleg b
                   left join lateral (select d.felder from belegdaten d where d.beleg_id = b.id
                                      order by d.erfasst_am desc limit 1) x on true)
                 select id, concat_ws(' ', 'Beleg ' || nummer, felder->'aussteller'->>'wert', felder->'rechnungsnummer'->>'wert'),
                        (felder->'belegdatum'->>'wert')::date, (felder->'brutto'->>'wert')::numeric, count(*) over (), nummer
                 from d
                 where felder->'aussteller'->>'wert' ilike $1
                    or felder->'rechnungsnummer'->>'wert' ilike $1
                    or felder->'belegart'->>'wert' ilike $1
                    or ($6::bigint is not null and nummer = $6)
                    or ($2::numeric is not null and (felder->'brutto'->>'wert')::numeric >= $2 and (felder->'brutto'->>'wert')::numeric < $3)
                    or ($4::date is not null and (felder->'belegdatum'->>'wert')::date = $4)
                 order by eingang_am desc limit $5",
            )
            .bind(&muster)
            .bind(bv)
            .bind(bb)
            .bind(tag)
            .bind(je)
            .bind(nummer)
            .fetch_all(ctx.db())
            .await?;
            gruppen.push(gruppe("beleg", rows, |id| format!("#/belege/{id}"), de));
        }
        if will("buchung") {
            let rows: Vec<Row> = sqlx::query_as(
                "with s as (
                   select b.id, b.nummer, b.datum, b.text,
                          (select sum(z.betrag) from buchungszeile z where z.buchung_id = b.id and z.seite = 'soll') as summe
                   from buchung b)
                 select id, 'Buchung ' || nummer || ': ' || text, datum, summe, count(*) over (), nummer
                 from s
                 where text ilike $1
                    or ($6::bigint is not null and nummer = $6)
                    or ($2::numeric is not null and summe >= $2 and summe < $3)
                    or ($4::date is not null and datum = $4)
                 order by datum desc, nummer desc limit $5",
            )
            .bind(&muster)
            .bind(bv)
            .bind(bb)
            .bind(tag)
            .bind(je)
            .bind(nummer)
            .fetch_all(ctx.db())
            .await?;
            gruppen.push(gruppe("buchung", rows, |id| format!("#/journal/{id}"), de));
        }
        gruppen.retain(|g| g.anzahl > 0);
        let f = |a: &str, x: &[&str]| Durchsucht {
            art: a.into(),
            felder: x.iter().map(|s| s.to_string()).collect(),
        };
        Ok(SucheAusgabe {
            text,
            gruppen,
            durchsucht: vec![
                f("vorgang", &["aussteller", "kategorie", "belegdatum", "brutto"]),
                f(
                    "beleg",
                    &[
                        "nummer",
                        "aussteller",
                        "rechnungsnummer",
                        "belegart",
                        "belegdatum",
                        "brutto",
                    ],
                ),
                f("buchung", &["text", "nummer", "datum", "betrag"]),
            ],
        })
    }
}

fn gruppe(art: &str, rows: Vec<Row>, href: impl Fn(Uuid) -> String, _de: bool) -> Gruppe {
    Gruppe {
        art: art.into(),
        anzahl: rows.first().map_or(0, |r| r.4),
        treffer: rows
            .into_iter()
            .map(|(id, zeile, datum, betrag, _, _)| Treffer {
                art: art.into(),
                id,
                zeile,
                datum,
                betrag,
                href: href(id),
            })
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn german_amounts_with_and_without_comma() {
        let b = |s: &str| betrag_bereich(s).map(|(a, b)| (a.to_string(), b.to_string()));
        assert_eq!(b("1.428,00"), Some(("1428.00".into(), "1428.01".into())));
        assert_eq!(b("1428"), Some(("1428".into(), "1429".into())), "whole euros");
        assert_eq!(b("1.428"), Some(("1428".into(), "1429".into())));
        assert_eq!(b("Muster"), None);
        assert_eq!(b("14.28"), None, "no English notation");
    }
}
