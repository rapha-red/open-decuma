//! The one search (#238) for people and programs: Seiten und Funktionen, Belege, Rechnungen,
//! Kontakte, Buchungen, Bankumsätze and Wissen by a few letters, a number, an amount in German notation or a
//! date. Deterministic: PostgreSQL full-text (German configuration) and substrings for words, the
//! register `seiten.toml` with synonyms and typing errors for pages, no model and no service.
//!
//! Ranking, fixed: tier 0 an exact ref, number, amount or date (a whole page name or synonym),
//! tier 1 a prefix of the name or ref, tier 2 every word found (full-text or inside a word), tier 3
//! a page found with typing errors; within a tier the full-text rank, then newest first. Groups are
//! ordered by the tier of their first hit, then in the order page, beleg, invoice, contact, buchung,
//! bank_transaction, knowledge. Row-level security keeps every object to the caller's Mandant; a page the caller
//! cannot open (payroll without "Sieht Lohn", a Bilanz the Mandant does not keep) is no hit.

use chrono::NaiveDate;
use decuma_commands::{Code, Command, Ctx, Error, Kind, Sprache};
use decuma_core::{Betrag, Uuid};
use serde::{Deserialize, Serialize};

use crate::seiten;

/// The kinds in their order of precedence.
pub const ARTEN: [&str; 7] = [
    "page",
    "beleg",
    "invoice",
    "contact",
    "buchung",
    "bank_transaction",
    "knowledge",
];

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SuchePayload {
    /// At least two characters.
    pub text: String,
    /// Only this kind (page, beleg, invoice, contact, buchung, bank_transaction, knowledge): "Alle n
    /// anzeigen".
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
    /// The object; none for a page or a section of Wissen.
    pub id: Option<Uuid>,
    pub zeile: String,
    #[serde(rename = "date")]
    pub datum: Option<NaiveDate>,
    #[serde(rename = "amount")]
    pub betrag: Option<Betrag>,
    /// The app route; for Wissen the document's address with the section's anchor.
    pub href: String,
    /// A function: the Command the page starts.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    /// A Bankumsatz waiting for its Rückfrage: the Command that answers it. bank_transaction.clarify
    /// takes this id as bank_transaction_id, the others the question_id of its bank_transaction.list row.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_command: Option<String>,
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
    #[serde(skip)]
    stufe: i32,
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

/// Every object kind is one statement: `basis` yields id, name, refs, nr, hay, line, tag, betrag,
/// ord, href; the tier and the order are the same for all. Parameters: $1 text, $2 its lower case,
/// $3 prefix pattern, $4 one substring pattern per word, $5 and $6 the amount range, $7 the date,
/// $8 the number, $9 the limit.
// ponytail: computed per query without an index; trigram and full-text indexes over the newest
// Belegdaten when a Mandant's tables outgrow the 100 ms budget.
fn objekte(basis: &str) -> String {
    format!(
        "with e as ({basis}),
         q as (select plainto_tsquery('german', $1) as q),
         v as (select e.*, to_tsvector('german', hay) as v from e),
         m as (
           select v.*, case
             when exists (select 1 from unnest(refs) r where lower(r) = $2)
               or ($8::bigint is not null and nr = $8)
               or ($5::numeric is not null and betrag >= $5 and betrag < $6)
               or ($7::date is not null and tag = $7) then 0
             when name ilike $3 or exists (select 1 from unnest(refs) r where r ilike $3) then 1
             when not exists (select 1 from unnest($4::text[]) w where hay not ilike w) or v @@ q.q then 2
           end as stufe, ts_rank(v, q.q) as rang
           from v, q)
         select id, line, tag, betrag, count(*) over (), stufe, href
         from m where stufe is not null
         order by stufe, rang desc, tag desc nulls last, ord desc nulls last
         limit $9"
    )
}

// $12: the payroll rows hidden from the caller (`richtlinie::lohn_verborgen`): the Lohnjournal of a run,
// and the amount of a payroll Buchung a Beleg is linked to. $13: the bank statements whose Belegdaten
// are hidden from the caller.
const BELEG: &str = "select b.id, f->'aussteller'->>'wert' as name,
        array[f->'rechnungsnummer'->>'wert'] as refs, b.nummer as nr,
        concat_ws(' ', f->'aussteller'->>'wert', f->'rechnungsnummer'->>'wert', f->'belegart'->>'wert') as hay,
        concat_ws(' ', 'Beleg ' || b.nummer, f->'aussteller'->>'wert', f->'rechnungsnummer'->>'wert') as line,
        (f->'belegdatum'->>'wert')::date as tag,
        coalesce((f->'brutto'->>'wert')::numeric,
                 (select sum(z.betrag) from buchungszeile z where z.seite = 'soll' and z.buchung_id =
                    (select bb.buchung_id from buchung_beleg bb join buchung u on u.id = bb.buchung_id
                      where bb.beleg_id = b.id and not u.id = any($12) order by u.nummer limit 1))) as betrag, b.nummer as ord,
        '#/belege/' || b.id as href
      from beleg b
      left join lateral (select d.felder as f from belegdaten d where d.beleg_id = b.id
                           and not d.beleg_id = any($13)
                         order by d.erfasst_am desc limit 1) x on true
      where not b.id = any($12)";

const RECHNUNG: &str = "select r.id, coalesce(r.kunde->>'name', g.name) as name, array[r.nummer] as refs,
        null::bigint as nr,
        concat_ws(' ', r.nummer, coalesce(r.kunde->>'name', g.name), r.text,
                  (select string_agg(coalesce(p->>'name', p->>'bezeichnung'), ' ') from jsonb_array_elements(r.positionen) p)) as hay,
        concat_ws(' ', $10::text, coalesce(r.nummer, $11::text), coalesce(r.kunde->>'name', g.name)) as line,
        r.rechnungsdatum as tag,
        (select sum(z.betrag) from buchungszeile z where z.buchung_id = r.buchung_id and z.seite = 'soll') as betrag,
        r.zaehler as ord, '#/einnahmen/rechnungen/' || r.id as href
      from rechnung r join geschaeftspartner g on g.id = r.kunde_id";

// A Kontakt's name is its own ref: the whole name ranks it first.
const KONTAKT: &str = "select id, name, array[nummer, ust_idnr, name] as refs, null::bigint as nr,
        concat_ws(' ', name, nummer, ort, ust_idnr) as hay,
        concat_ws(', ', concat_ws(' ', nummer, name), ort) as line,
        null::date as tag, null::numeric as betrag, null::bigint as ord,
        case when 'kunde' = any(rollen) then '#/einnahmen/kunden/' else '#/ausgaben/lieferanten/' end || id as href
      from geschaeftspartner where archiviert_am is null";

// $12: the payroll rows hidden from the caller: the Buchungen of a run, the payments, their Stornos.
const BUCHUNG: &str = "select b.id, b.text as name, array[]::text[] as refs, b.nummer as nr, b.text as hay,
        'Buchung ' || b.nummer || ': ' || b.text as line, b.datum as tag,
        (select sum(z.betrag) from buchungszeile z where z.buchung_id = b.id and z.seite = 'soll') as betrag,
        b.nummer as ord, '#/journal/' || b.id as href
      from buchung b
      where not b.id = any($12)";

// A Bankumsatz: payer or payee, the remittance text and the references; the amount without its sign
// (a search types it so), the line with it.
const BANKUMSATZ: &str =
    "select u.id, u.name, array[u.bankreferenz, u.ende_zu_ende_referenz] as refs, null::bigint as nr,
        concat_ws(' ', u.name, u.verwendungszweck, u.iban) as hay,
        concat_ws(', ', u.name, u.verwendungszweck) || ' (' || u.betrag::text || ')' as line,
        u.buchungstag as tag, abs(u.betrag) as betrag, null::bigint as ord, '#/ausgaben/zahlungen/' || u.id as href
      from bankumsatz u
      where not u.id = any($12)";

/// A statement past the limit (SQLSTATE 57014) becomes a neutral refusal with a next step.
fn zu_lange(e: sqlx::Error) -> Error {
    if let sqlx::Error::Database(d) = &e
        && d.code().as_deref() == Some("57014")
    {
        return Error::new(Code::Validation, "the search took too long")
            .de("Die Suche hat zu lange gedauert.")
            .next("Type more of the name, the number or the amount.")
            .next_de("Gib mehr vom Namen, der Nummer oder dem Betrag ein.");
    }
    e.into()
}

type Row = (Uuid, String, Option<NaiveDate>, Option<Betrag>, i64, i32, String);

pub struct Suche;

impl Command for Suche {
    const NAME: &'static str = "search";
    const DESCRIPTION: &'static str = "One search over pages and functions, Belege, invoices, contacts, Buchungen, Bankumsätze (payer or payee, remittance text) and the knowledge base: a few letters, a number, an amount in German notation (1.428,00) or a date (TT.MM.JJJJ). Ranked: exact ref, number, amount or date; then a prefix of the name; then every word found; newest first within a tie. Groups by kind, best first; each hit one line, date, amount and its link (a page hit may name the Command it starts).";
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
        if let Some(a) = p.art.as_deref().filter(|a| !ARTEN.contains(a)) {
            return Err(Error::new(Code::Validation, format!("unknown kind {a}"))
                .de(format!("Unbekannte Art {a}."))
                .next(format!("Use one of {}.", ARTEN.join(", ")))
                .next_de(format!("Nimm eine von {}.", ARTEN.join(", "))));
        }
        let je = p.je_art.unwrap_or(5).clamp(1, 100);
        let esc = |s: &str| s.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_");
        let woerter: Vec<String> = text.split_whitespace().map(|w| format!("%{}%", esc(w))).collect();
        let (bv, bb) = betrag_bereich(&text).map_or((None, None), |(a, b)| (Some(a), Some(b)));
        let tag = datum(&text);
        let nummer: Option<i64> = text.parse().ok();
        let de = ctx.sprache == Sprache::De;
        let will = |a: &str| p.art.as_deref().is_none_or(|x| x == a);
        let mut gruppen = vec![];
        // A search never holds the database long: past the limit it is refused (the transaction of
        // a query ends with it).
        sqlx::query("set local statement_timeout = '2s'")
            .execute(ctx.db())
            .await?;
        // Payroll stays with "Sieht Lohn" (ADR 0040): its pages and its Buchungen.
        let lohn = decuma_mandant::richtlinie::sieht_lohn(ctx).await?;
        let verborgen: Vec<Uuid> = if lohn {
            vec![]
        } else {
            decuma_mandant::richtlinie::lohn_verborgen(ctx)
                .await?
                .into_keys()
                .collect()
        };
        let auszuege: Vec<Uuid> = decuma_mandant::richtlinie::auszuege_verborgen(ctx)
            .await?
            .into_iter()
            .collect();

        if will("page") {
            let betrieb: bool = sqlx::query_scalar("select exists(select 1 from betrieb)")
                .fetch_one(ctx.db())
                .await?;
            let bilanz = betrieb
                && decuma_mandant::mandant::gewinnermittlung(ctx, ctx.heute()).await?
                    == Some(decuma_mandant::mandant::Gewinnermittlung::Bilanz);
            let funde = seiten::suchen(&text, |n| match n {
                "bilanz" => bilanz,
                "lohn" => lohn,
                _ => false,
            });
            // A page or function only when the caller may run what it names: the Command it starts
            // and the query its screen reads (the policy's own list, as for the tools of MCP).
            let registry = ctx.registry.clone();
            let entries: Vec<_> = funde
                .iter()
                .flat_map(|(_, s)| s.command.iter().chain(&s.query))
                .filter_map(|n| registry.get(n))
                .collect();
            let (policy, actor, target) = (ctx.policy.clone(), ctx.actor.clone(), ctx.target);
            let darf = policy.visible(ctx.db(), &actor, target, entries).await;
            let funde: Vec<_> = funde
                .into_iter()
                .filter(|(_, s)| s.command.iter().chain(&s.query).all(|n| darf.iter().any(|d| d == n)))
                .collect();
            gruppen.push(Gruppe {
                art: "page".into(),
                anzahl: funde.len() as i64,
                stufe: funde.first().map_or(9, |f| f.0 as i32),
                treffer: funde
                    .into_iter()
                    .take(je as usize)
                    .map(|(_, s)| Treffer {
                        art: "page".into(),
                        id: None,
                        zeile: if de { &s.de } else { &s.en }.clone(),
                        datum: None,
                        betrag: None,
                        href: s.href.clone(),
                        command: s.command.clone(),
                        next_command: None,
                    })
                    .collect(),
            });
        }
        for (art, basis) in [
            ("beleg", BELEG),
            ("invoice", RECHNUNG),
            ("contact", KONTAKT),
            ("buchung", BUCHUNG),
            ("bank_transaction", BANKUMSATZ),
        ] {
            if !will(art) {
                continue;
            }
            let rows: Vec<Row> = sqlx::query_as(sqlx::AssertSqlSafe(objekte(basis)))
                .bind(&text)
                .bind(text.to_lowercase())
                .bind(format!("{}%", esc(&text)))
                .bind(&woerter)
                .bind(bv)
                .bind(bb)
                .bind(tag)
                .bind(nummer)
                .bind(je)
                .bind(if de { "Rechnung" } else { "Invoice" })
                .bind(if de { "Entwurf" } else { "Draft" })
                .bind(&verborgen)
                .bind(&auszuege)
                .fetch_all(ctx.db())
                .await
                .map_err(zu_lange)?;
            gruppen.push(Gruppe {
                art: art.into(),
                anzahl: rows.first().map_or(0, |r| r.4),
                stufe: rows.first().map_or(9, |r| r.5),
                treffer: rows
                    .into_iter()
                    .map(|(id, zeile, datum, betrag, _, _, href)| Treffer {
                        art: art.into(),
                        id: Some(id),
                        zeile,
                        datum,
                        betrag,
                        href,
                        command: None,
                        next_command: None,
                    })
                    .collect(),
            });
        }
        if let Some(g) = gruppen.iter_mut().find(|g| g.art == "bank_transaction") {
            let ids: Vec<Uuid> = g.treffer.iter().filter_map(|t| t.id).collect();
            let fragen = decuma_buchhaltung::abgleich::open_questions(ctx, Some(&ids)).await?;
            for t in &mut g.treffer {
                t.next_command = t.id.and_then(|i| fragen.get(&i)).map(|f| f.command.clone());
            }
        }
        if will("knowledge") {
            // All words in one document (its title, headings and text) only filter; the sections
            // rank by how many of the words they hold themselves, all of them first (decision dev-8).
            let rows: Vec<(String, String, String, String, i64, i32)> = sqlx::query_as(
                "with q as (select plainto_tsquery('german', $1) as a),
                 o as (select a, nullif(replace(a::text, '&', '|'), '')::tsquery as o from q)
                 select d.url || '#' || s.anchor, d.title, s.heading, s.path, count(*) over (),
                        case when lower(s.heading) = $2 or lower(d.title) = $2 then 0
                             when s.heading ilike $3 or d.title ilike $3 then 1 else 2 end as stufe
                 from knowledge_document d join knowledge_section s using (path), o
                 where d.tsv @@ o.a and s.tsv @@ o.o
                 order by stufe,
                          (select count(*) from unnest(tsvector_to_array(to_tsvector('german', $1))) w
                            where s.tsv @@ to_tsquery('simple', quote_literal(w))) desc,
                          ts_rank(s.tsv, o.o) desc, s.path, s.anchor
                 limit $4",
            )
            .bind(&text)
            .bind(text.to_lowercase())
            .bind(format!("{}%", esc(&text)))
            .bind(je)
            .fetch_all(ctx.db())
            .await
            .map_err(zu_lange)?;
            gruppen.push(Gruppe {
                art: "knowledge".into(),
                anzahl: rows.first().map_or(0, |r| r.4),
                stufe: rows.first().map_or(9, |r| r.5),
                treffer: rows
                    .into_iter()
                    .map(|(href, titel, ueberschrift, _, _, _)| Treffer {
                        art: "knowledge".into(),
                        id: None,
                        zeile: format!("{titel}: {ueberschrift}"),
                        datum: None,
                        betrag: None,
                        href,
                        command: None,
                        next_command: None,
                    })
                    .collect(),
            });
        }
        gruppen.retain(|g| g.anzahl > 0);
        // Stable: within a tier the order of ARTEN stays.
        gruppen.sort_by_key(|g| g.stufe);
        let f = |a: &str, x: &[&str]| Durchsucht {
            art: a.into(),
            felder: x.iter().map(|s| s.to_string()).collect(),
        };
        Ok(SucheAusgabe {
            text,
            gruppen,
            durchsucht: vec![
                f("page", &["name", "synonyms"]),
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
                f("invoice", &["number", "customer", "text", "items", "date", "amount"]),
                f("contact", &["number", "name", "city", "ust_idnr"]),
                f("buchung", &["text", "nummer", "datum", "betrag"]),
                f(
                    "bank_transaction",
                    &[
                        "name",
                        "remittance_info",
                        "iban",
                        "bank_reference",
                        "posting_date",
                        "amount",
                    ],
                ),
                f("knowledge", &["title", "heading", "text"]),
            ],
        })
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
