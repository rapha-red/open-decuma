//! Books 2 (issue #115, ADR 0028): the Abgleich, the link between a Bankumsatz and what it pays.
//! Candidates come from plain, deterministic rules (amount, invoice number in the reference text,
//! name or IBAN of the other side; no model) and only propose: a person or an API caller links.
//! A link posts the payment Buchung, or links a payment recorded before without booking twice.
//! "Zuordnung lösen" ends a link; a Buchung the link posted is reversed by a Storno.

use chrono::Datelike;
use chrono::{DateTime, NaiveDate, Utc};
use decuma_commands::liste::{Liste, Listenabfrage};
use decuma_commands::{Command, Ctx, Error, Freigabeklasse, Kind};
use decuma_core::{Betrag, Uuid};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::bank::{self, Bankumsatz, UMSAETZE};
use crate::eingang::{self, Rueckfrage};
use crate::erfassung::{self, BelegdatenEingabe, Bezahlt, Erfassung, ZeileErfassung};
use crate::journal::{self, Basis, EigenbelegEingabe, ManuelleBuchung, Neu, Seite, ZeileEingabe};
use crate::regeln::{self, Tage};
use crate::zahlung::{self, Art, OffenerPosten, PostenStand, Teil, Weg};
use crate::{DE, betrieb, not_found, validation};

/// Days a payment recorded before, or the other side of a transfer, may lie from a Bankumsatz.
const TAGE: i64 = 5;

use decuma_commands::konflikt;

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
#[schemars(rename = "AbgleichGrund")]
pub struct Grund {
    /// betrag, rechnungsnummer, anzahlungsrechnung, name, iban, datum.
    pub code: String,
    pub text: String,
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct Kandidat {
    /// posten, zahlung, umbuchung, rueckbuchung, fixkosten.
    #[serde(rename = "kind")]
    pub art: String,
    #[serde(rename = "open_item_id", alias = "posten_id")]
    pub posten_id: Option<Uuid>,
    pub buchung_id: Option<Uuid>,
    #[serde(rename = "bank_transaction_id", alias = "umsatz_id")]
    pub umsatz_id: Option<Uuid>,
    /// An expected expense of a recurring expense (art fixkosten).
    pub lauf_id: Option<Uuid>,
    #[serde(rename = "date")]
    pub datum: NaiveDate,
    pub text: String,
    #[serde(rename = "amount")]
    pub betrag: Betrag,
    #[serde(rename = "reasons")]
    pub gruende: Vec<Grund>,
    #[serde(rename = "matches", alias = "passt")]
    pub passt: bool,
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct Zuordnung {
    #[serde(rename = "assignment_id")]
    pub zuordnung_id: Uuid,
    #[serde(skip)]
    pub umsatz_id: Uuid,
    pub buchung_id: Uuid,
    #[serde(rename = "number")]
    pub nummer: i64,
    #[serde(rename = "amount")]
    pub betrag: Betrag,
    pub eigene_buchung: bool,
    #[serde(rename = "created_at")]
    pub angelegt_am: DateTime<Utc>,
    #[serde(rename = "resolved_at")]
    pub geloest_am: Option<DateTime<Utc>>,
    pub storno_id: Option<Uuid>,
    pub posten: Vec<Uuid>,
    #[serde(skip)]
    pub lebt: bool,
}

/// A Buchung recorded before that a Bankumsatz may be: the signed amount on the Konto of a
/// Bankkonto (credit positive).
struct Frei {
    buchung_id: Uuid,
    nummer: i64,
    datum: NaiveDate,
    konto: String,
    betrag: Betrag,
    text: String,
    /// A capture paid with the card to the Bankkonto (paid `card`): booked on the Belegdatum.
    karte: bool,
    /// The issuer of the captured Beleg.
    aussteller: Option<String>,
}

/// Everything the rules need, read once.
pub(crate) struct Lage {
    pub umsaetze: Vec<Bankumsatz>,
    pub posten: Vec<OffenerPosten>,
    pub links: Vec<Zuordnung>,
    konten: Vec<(Uuid, String, String, bool)>,
    frei: Vec<Frei>,
    /// (umsatz, vorgang, open Rückfrage).
    vorgaenge: Vec<(Uuid, Uuid, bool)>,
    /// Expected expenses of recurring expenses not completed yet.
    fixkosten: Vec<crate::fixkosten::Offen>,
    /// Buchungen converted from another currency: the currency and the gross amount in it.
    original: std::collections::HashMap<Uuid, (String, Betrag)>,
}

type LinkRow = (
    Uuid,
    Uuid,
    Uuid,
    i64,
    Betrag,
    bool,
    DateTime<Utc>,
    Option<DateTime<Utc>>,
    Option<Uuid>,
    bool,
    Vec<Uuid>,
);

type Verborgen = std::collections::BTreeMap<Uuid, decuma_mandant::richtlinie::Lohnzeile>;

/// Whether a candidate may be shown: none that is a payroll row hidden from the caller.
fn sichtbar(k: &Kandidat, verborgen: &Verborgen) -> bool {
    ![k.posten_id, k.buchung_id, k.umsatz_id]
        .iter()
        .flatten()
        .any(|id| verborgen.contains_key(id))
}

/// Refuses to book a Bankumsatz anew to whoever cannot see that it may be a payroll payment recorded
/// before (any hidden candidate, whatever its amount): it would be booked twice.
async fn verborgene_zahlung_pruefen(ctx: &mut Ctx, umsatz: Uuid) -> Result<(), Error> {
    let verborgen = decuma_mandant::richtlinie::lohn_verborgen(ctx).await?;
    if verborgen.is_empty() {
        return Ok(());
    }
    let l = lage(ctx).await?;
    let u = l.umsatz(umsatz)?;
    if l.kandidaten(u).iter().all(|k| sichtbar(k, &verborgen)) {
        return Ok(());
    }
    Err(konflikt(
        "this Bankumsatz may be booked already (a Buchung your Zugriff does not include)",
        "Dieser Bankumsatz ist womöglich schon gebucht (in einer Buchung, die dein Zugriff nicht enthält).",
    )
    .next("Ask the Inhaber, or a person with the right \"Sees payroll\", to link it.")
    .next_de("Bitte den Inhaber oder jemanden mit dem Recht „Sieht Lohn“, ihn zuzuordnen."))
}

pub(crate) async fn lage(ctx: &mut Ctx) -> Result<Lage, Error> {
    let umsaetze = bank::umsaetze(ctx).await?;
    // Complete, whoever asks: what a Command stores does not depend on "Sieht Lohn". The payroll
    // candidates are left out where they are shown ([`sichtbar`]).
    let posten = zahlung::alle(ctx, NaiveDate::MAX, None).await?;
    let rows: Vec<LinkRow> = sqlx::query_as(
        "select o.id, o.umsatz_id, o.buchung_id, b.nummer, o.betrag, o.eigene_buchung, o.angelegt_am, l.geloest_am, l.storno_id,
           exists(select 1 from buchung s where s.storno_von = b.id),
           coalesce((select array_agg(distinct z.posten_id) from zahlung z where z.buchung_id = b.id and z.posten_id <> b.id), '{}')
         from zuordnung o join buchung b on b.id = o.buchung_id left join zuordnung_loesung l on l.zuordnung_id = o.id
         order by o.angelegt_am",
    )
    .fetch_all(ctx.db())
    .await?;
    let links = rows
        .into_iter()
        .map(|r| Zuordnung {
            zuordnung_id: r.0,
            umsatz_id: r.1,
            buchung_id: r.2,
            nummer: r.3,
            betrag: r.4,
            eigene_buchung: r.5,
            angelegt_am: r.6,
            geloest_am: r.7,
            storno_id: r.8,
            lebt: r.7.is_none() && !r.9,
            posten: r.10,
        })
        .collect::<Vec<_>>();
    let konten: Vec<(Uuid, String, String, bool)> =
        sqlx::query_as("select id, konto, iban, geschlossen_am is null from bankkonto")
            .fetch_all(ctx.db())
            .await?;
    // Every Buchung that moved money on the Konto of a Bankkonto (a payment by hand, a capture
    // paid by bank, a manual Buchung) is a payment a Bankumsatz may be.
    #[allow(clippy::type_complexity)]
    let frei_rows: Vec<(Uuid, i64, NaiveDate, String, Betrag, String, bool, Option<String>)> = sqlx::query_as(
        "select b.id, b.nummer, b.datum, l.konto, sum(case when l.seite = 'soll' then l.betrag else -l.betrag end), b.text,
           coalesce(b.erfassung->>'paid' = 'card', false), coalesce(b.erfassung->'belegdaten'->>'issuer', b.erfassung->'belegdaten'->>'aussteller')
         from buchung b join buchungszeile l on l.buchung_id = b.id
         where l.konto in (select konto from bankkonto) and b.storno_von is null
           and not exists (select 1 from buchung s where s.storno_von = b.id)
         group by b.id, b.nummer, b.datum, l.konto, b.text, b.erfassung
         having sum(case when l.seite = 'soll' then l.betrag else -l.betrag end) <> 0",
    )
    .fetch_all(ctx.db())
    .await?;
    let frei = frei_rows
        .into_iter()
        .filter(|r| !links.iter().any(|l| l.lebt && l.buchung_id == r.0))
        .map(|r| Frei {
            buchung_id: r.0,
            nummer: r.1,
            datum: r.2,
            konto: r.3,
            betrag: r.4,
            text: r.5,
            karte: r.6,
            aussteller: r.7,
        })
        .collect();
    let vorgaenge: Vec<(Uuid, Uuid, bool)> = sqlx::query_as(
        "select bv.umsatz_id, bv.vorgang_id,
           exists(select 1 from rueckfrage r where r.vorgang_id = bv.vorgang_id and r.zustand = 'offen')
         from bankumsatz_vorgang bv",
    )
    .fetch_all(ctx.db())
    .await?;
    let fixkosten = crate::fixkosten::offene(ctx).await?;
    let original: Vec<(Uuid, String, Betrag)> = sqlx::query_as(
        "select u.buchung_id, u.waehrung, sum(coalesce((z->>'brutto')::numeric,
            (z->>'netto')::numeric + coalesce((z->>'steuer')::numeric, 0), 0))
         from umrechnung u, jsonb_array_elements(u.betraege) z group by u.buchung_id, u.waehrung",
    )
    .fetch_all(ctx.db())
    .await?;
    Ok(Lage {
        umsaetze,
        posten,
        links,
        konten,
        frei,
        vorgaenge,
        fixkosten,
        original: original.into_iter().map(|(b, w, x)| (b, (w, x))).collect(),
    })
}

fn norm(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_whitespace())
        .flat_map(char::to_lowercase)
        .collect()
}

// ponytail: a plausibility span, no rule of law: a debit a few days before the invoice date is
// usual, one weeks before it pays something else.
const MAX_DAYS_BEFORE_INVOICE: i64 = 14;

/// Whether the payer quoted the number of the candidate.
fn quotes_number(k: &Kandidat) -> bool {
    k.gruende.iter().any(|g| {
        matches!(
            g.code.as_str(),
            "rechnungsnummer" | "ende_zu_ende" | "anzahlungsrechnung"
        )
    })
}

/// Whether a Posten with the amount of a line may be its match: the number quoted, or another
/// reason beside the amount and a payment not weeks before the invoice.
fn plausible(g: &[Grund], invoice: NaiveDate, paid: NaiveDate) -> bool {
    g.iter()
        .any(|g| matches!(g.code.as_str(), "rechnungsnummer" | "ende_zu_ende"))
        || (g.iter().any(|g| g.code != "betrag") && (invoice - paid).num_days() <= MAX_DAYS_BEFORE_INVOICE)
}

impl Lage {
    pub fn zugeordnet(&self, u: Uuid) -> Betrag {
        self.links
            .iter()
            .filter(|l| l.lebt && l.umsatz_id == u)
            .map(|l| l.betrag)
            .sum()
    }

    pub(crate) fn umsatz(&self, id: Uuid) -> Result<&Bankumsatz, Error> {
        self.umsaetze
            .iter()
            .find(|u| u.umsatz_id == id)
            .ok_or_else(|| not_found("Bankumsatz", "Diesen Bankumsatz"))
    }

    fn konto(&self, bankkonto: Uuid) -> (String, String) {
        self.konten
            .iter()
            .find(|k| k.0 == bankkonto)
            .map(|k| (k.1.clone(), k.2.clone()))
            .unwrap_or_default()
    }

    fn offen(&self, u: &Bankumsatz) -> bool {
        self.zugeordnet(u.umsatz_id) != u.betrag
    }

    /// The candidates of a Bankumsatz by the rules of the contract. The match is unique on both
    /// sides: of several open lines of the same amount that match one
    /// candidate, only one that quotes its number keeps it.
    pub fn kandidaten(&self, u: &Bankumsatz) -> Vec<Kandidat> {
        let mut out = self.kandidaten_der_zeile(u);
        if let Some(k) = out.iter_mut().find(|k| k.passt && k.art != "umbuchung") {
            let target = |x: &Kandidat| (x.art.clone(), x.posten_id, x.buchung_id, x.lauf_id);
            let numbered = quotes_number(k);
            let rival = self
                .umsaetze
                .iter()
                .filter(|v| v.umsatz_id != u.umsatz_id && v.betrag == u.betrag && self.offen(v))
                .filter_map(|v| {
                    self.kandidaten_der_zeile(v)
                        .into_iter()
                        .find(|x| x.passt && target(x) == target(k))
                })
                .any(|x| !numbered || quotes_number(&x));
            k.passt = !rival;
        }
        out
    }

    fn kandidaten_der_zeile(&self, u: &Bankumsatz) -> Vec<Kandidat> {
        let mut out = Vec::new();
        let betrag = u.betrag.abs();
        let vwz = norm(&u.verwendungszweck);
        let e2e = u.ende_zu_ende_referenz.as_deref().map(norm).filter(|r| !r.is_empty());
        let name = u.name.as_deref().map(norm).filter(|n| !n.is_empty());
        let (konto, eigene_iban) = self.konto(u.bankkonto_id);
        let gruende = |p: &OffenerPosten, soll: Betrag| {
            let mut g = Vec::new();
            if soll == betrag {
                g.push(Grund {
                    code: "betrag".into(),
                    text: format!("Betrag {} wie offen", DE.eur(betrag)),
                });
            }
            // The end-to-end reference the payer gave comes before the reference text.
            let rn = p.rechnungsnummer.as_deref().map(norm).filter(|r| !r.is_empty());
            if let (Some(rn), Some(e)) = (&rn, &e2e)
                && e == rn
            {
                g.push(Grund {
                    code: "ende_zu_ende".into(),
                    text: format!(
                        "Ende-zu-Ende-Referenz {} ist die Rechnungsnummer",
                        u.ende_zu_ende_referenz.clone().unwrap_or_default()
                    ),
                });
            } else if let Some(rn) = rn
                && vwz.contains(&rn)
            {
                g.push(Grund {
                    code: "rechnungsnummer".into(),
                    text: format!(
                        "Rechnungsnummer {} im Verwendungszweck",
                        p.rechnungsnummer.clone().unwrap_or_default()
                    ),
                });
            }
            if let Some(n) = &name
                && (norm(&p.text).contains(n.as_str())
                    || p.aussteller
                        .as_deref()
                        .map(norm)
                        .is_some_and(|a| a.contains(n.as_str()) || n.contains(&a)))
            {
                g.push(Grund {
                    code: "name".into(),
                    text: format!("Name {} passt", u.name.clone().unwrap_or_default()),
                });
            }
            // The statement names the amount in the currency of the invoice.
            if let (Some(o), Some((w, x))) = (&u.original, self.original.get(&p.buchung_id))
                && &o.currency == w
                && o.amount == *x
            {
                g.push(Grund {
                    code: "original_amount".into(),
                    text: format!("Ursprungsbetrag {} {w} wie die Rechnung", o.amount),
                });
            }
            if let Some(iban) = &u.iban
                && self
                    .links
                    .iter()
                    .filter(|l| l.lebt && l.umsatz_id != u.umsatz_id)
                    .any(|l| {
                        self.umsaetze
                            .iter()
                            .any(|x| x.umsatz_id == l.umsatz_id && x.iban.as_ref() == Some(iban))
                            && l.posten
                                .iter()
                                .any(|pid| self.posten.iter().any(|q| q.posten_id == *pid && q.text == p.text))
                    })
            {
                g.push(Grund {
                    code: "iban".into(),
                    text: format!("IBAN {iban} schon früher zu diesem Posten"),
                });
            }
            g
        };
        let eingang = u.betrag > Betrag::ZERO;
        for p in self
            .posten
            .iter()
            .filter(|p| p.art.eingang() == eingang && p.rest > Betrag::ZERO)
        {
            let g = gruende(p, p.rest);
            if !g.is_empty() {
                out.push(Kandidat {
                    art: "posten".into(),
                    posten_id: Some(p.posten_id),
                    buchung_id: Some(p.buchung_id),
                    umsatz_id: None,
                    lauf_id: None,
                    datum: p.datum,
                    text: p.text.clone(),
                    betrag: p.rest,
                    passt: p.rest == betrag && plausible(&g, p.datum, u.buchungstag),
                    gruende: g,
                });
            }
        }
        // A payment quoting an Anzahlungsrechnung a Schlussrechnung settled pays that Schlussrechnung
        // (kb buchfuehrung/anzahlung-und-schlussrechnung-sonderfaelle.md, Abschnitt 4, Regel 2).
        for p in self.posten.iter().filter(|p| eingang && p.art == Art::Anzahlung) {
            let (Some((schluss, snr)), Some(rn)) = (&p.abgerechnet_mit, p.rechnungsnummer.as_deref()) else {
                continue;
            };
            let n = norm(rn);
            if n.is_empty() || !(vwz.contains(&n) || e2e.as_ref() == Some(&n)) {
                continue;
            }
            let Some(q) = self
                .posten
                .iter()
                .find(|q| q.posten_id == *schluss && q.rest > Betrag::ZERO)
            else {
                continue;
            };
            let grund = Grund {
                code: "anzahlungsrechnung".into(),
                text: format!("Anzahlungsrechnung {rn} im Verwendungszweck, abgerechnet mit Schlussrechnung {snr}"),
            };
            if let Some(k) = out.iter_mut().find(|k| k.posten_id == Some(q.posten_id)) {
                k.gruende.push(grund);
                k.passt = k.betrag == betrag;
                continue;
            }
            let mut g = gruende(q, q.rest);
            g.push(grund);
            out.push(Kandidat {
                art: "posten".into(),
                posten_id: Some(q.posten_id),
                buchung_id: Some(q.buchung_id),
                umsatz_id: None,
                lauf_id: None,
                datum: q.datum,
                text: q.text.clone(),
                betrag: q.rest,
                gruende: g,
                passt: q.rest == betrag,
            });
        }
        // A returned payment: opposite to the Posten, the amount of a payment of it (not of an
        // Anzahlung: its payment Buchung is reversed instead).
        for p in self
            .posten
            .iter()
            .filter(|p| p.art.eingang() != eingang && p.art != Art::Anzahlung)
        {
            if p.zahlungen.iter().any(|z| !z.storniert && z.betrag == betrag) {
                let mut g = gruende(p, betrag);
                g.retain(|x| x.code != "betrag");
                g.insert(
                    0,
                    Grund {
                        code: "betrag".into(),
                        text: format!("Betrag {} wie eine Zahlung dieses Postens", DE.eur(betrag)),
                    },
                );
                if g.len() > 1 {
                    out.push(Kandidat {
                        art: "rueckbuchung".into(),
                        posten_id: Some(p.posten_id),
                        buchung_id: Some(p.buchung_id),
                        umsatz_id: None,
                        lauf_id: None,
                        datum: p.datum,
                        text: p.text.clone(),
                        betrag,
                        gruende: g,
                        passt: true,
                    });
                }
            }
        }
        for f in self.frei.iter().filter(|f| f.konto == konto && f.betrag == u.betrag) {
            if (f.datum - u.buchungstag).num_days().abs() <= TAGE {
                out.push(Kandidat {
                    art: "zahlung".into(),
                    posten_id: None,
                    buchung_id: Some(f.buchung_id),
                    umsatz_id: None,
                    lauf_id: None,
                    datum: f.datum,
                    text: format!("Buchung {}: {}", f.nummer, f.text),
                    betrag,
                    gruende: vec![
                        Grund {
                            code: "betrag".into(),
                            text: format!("Betrag {} wie die erfasste Zahlung", DE.eur(betrag)),
                        },
                        Grund {
                            code: "datum".into(),
                            text: format!("Datum {} höchstens {TAGE} Tage entfernt", DE.tag(f.datum)),
                        },
                    ],
                    passt: true,
                });
            }
        }
        for v in &self.umsaetze {
            if v.bankkonto_id == u.bankkonto_id || v.betrag != -u.betrag || !self.offen(v) {
                continue;
            }
            let (_, andere_iban) = self.konto(v.bankkonto_id);
            let iban =
                u.iban.as_deref() == Some(andere_iban.as_str()) || v.iban.as_deref() == Some(eigene_iban.as_str());
            if iban && (v.buchungstag - u.buchungstag).num_days().abs() <= TAGE {
                out.push(Kandidat {
                    art: "umbuchung".into(),
                    posten_id: None,
                    buchung_id: None,
                    umsatz_id: Some(v.umsatz_id),
                    lauf_id: None,
                    datum: v.buchungstag,
                    text: format!("Umbuchung {}", v.verwendungszweck),
                    betrag,
                    gruende: vec![Grund {
                        code: "iban".into(),
                        text: "Gegenbuchung auf einem eigenen Bankkonto".into(),
                    }],
                    passt: true,
                });
            }
        }
        // An expected expense of a recurring expense: a debit to its Lieferant from a few days
        // before its date on (kb buchfuehrung/dauerschuldverhaeltnis-vertrag-als-beleg.md,
        // "Folgen für die Software" Nr. 3 and 4). Only the agreed amount completes it.
        if u.betrag < Betrag::ZERO
            && let Some(n) = &name
        {
            for f in &self.fixkosten {
                let l = norm(&f.lieferant);
                if (f.termin - u.buchungstag).num_days() > TAGE || !(l.contains(n.as_str()) || n.contains(&l)) {
                    continue;
                }
                let mut g = vec![Grund {
                    code: "name".into(),
                    text: format!("Lieferant {} der wiederkehrenden Ausgabe", f.lieferant),
                }];
                if f.brutto == betrag {
                    g.insert(
                        0,
                        Grund {
                            code: "betrag".into(),
                            text: format!("Betrag {} wie die Rate", DE.eur(betrag)),
                        },
                    );
                }
                out.push(Kandidat {
                    art: "fixkosten".into(),
                    posten_id: None,
                    buchung_id: None,
                    umsatz_id: None,
                    lauf_id: Some(f.lauf_id),
                    datum: f.termin,
                    text: format!("Wiederkehrende Ausgabe {} vom {}", f.lieferant, DE.tag(f.termin)),
                    betrag: f.brutto,
                    gruende: g,
                    passt: f.brutto == betrag && f.klar,
                });
            }
        }
        // The amount alone is the weakest reason: such a Posten stays a candidate only when no
        // stronger one exists (a Buchung with amount and date, or a Posten with a further reason).
        if out
            .iter()
            .any(|k| !(k.art == "posten" && k.gruende.len() == 1 && k.gruende[0].code == "betrag"))
        {
            out.retain(|k| !(k.art == "posten" && k.gruende.len() == 1 && k.gruende[0].code == "betrag"));
        }
        // Unambiguous (D-367 (2)): the one candidate with the amount to the cent and a second reason
        // (the amount alone is only a candidate), or of several the one whose Rechnungsnummer the
        // payer quoted. Candidates by name only, with another
        // amount, never block it; two of the same amount without a number stay ambiguous.
        let betrag_gleich: Vec<usize> = (0..out.len()).filter(|&i| out[i].passt).collect();
        let mit_nummer: Vec<usize> = betrag_gleich
            .iter()
            .copied()
            .filter(|&i| quotes_number(&out[i]))
            .collect();
        let eindeutig = match (betrag_gleich.as_slice(), mit_nummer.as_slice()) {
            ([i], _) | (_, [i]) => Some(*i),
            _ => None,
        };
        for (i, k) in out.iter_mut().enumerate() {
            k.passt = Some(i) == eindeutig;
        }
        // A month named in the reference text only orders the expected expenses (that month
        // first); it never makes one of several the match.
        // ponytail: substring match on German month names, a word parser if "mai" in other words misorders.
        const MONATE: [&str; 12] = [
            "januar",
            "februar",
            "märz",
            "april",
            "mai",
            "juni",
            "juli",
            "august",
            "september",
            "oktober",
            "november",
            "dezember",
        ];
        let genannt = |k: &Kandidat| {
            let m = MONATE[k.datum.month0() as usize];
            k.art == "fixkosten" && (vwz.contains(m) || (m == "märz" && vwz.contains("maerz")))
        };
        out.sort_by_key(|k| !genannt(k));
        out
    }

    /// A card payment on the Konto of the movement, at most TAGE days before it, that the movement
    /// does not confirm: another amount in the same direction, or the same amount back.
    fn kartenzahlung(&self, u: &Bankumsatz) -> Option<(&'static str, &Frei)> {
        let (konto, _) = self.konto(u.bankkonto_id);
        // The movement names the issuer of the card payment's Beleg.
        let name = norm(u.name.as_deref().unwrap_or_default());
        self.frei
            .iter()
            .filter(|f| f.karte && f.konto == konto && (0..=TAGE).contains(&(u.buchungstag - f.datum).num_days()))
            .filter(|f| {
                f.aussteller
                    .as_deref()
                    .map(norm)
                    .is_some_and(|a| !a.is_empty() && !name.is_empty() && (name.contains(&a) || a.contains(&name)))
            })
            .find_map(|f| {
                if f.betrag == -u.betrag {
                    Some(("card_payment_returned", f))
                } else if (f.betrag > Betrag::ZERO) == (u.betrag > Betrag::ZERO) && f.betrag != u.betrag {
                    Some(("card_payment_differs", f))
                } else {
                    None
                }
            })
    }

    fn zustand(&self, u: &Bankumsatz) -> &'static str {
        if !self.offen(u) {
            "zugeordnet"
        } else if self.vorgaenge.iter().any(|v| v.0 == u.umsatz_id && v.2) {
            "rueckfrage"
        } else {
            "offen"
        }
    }
}

/// At most so many open Bankumsätze are named by one warning list.
const OPEN_LINES_NAMED: usize = 3;

/// After a Buchung by hand that moves money on the Konto of a Bankkonto: each open Bankumsatz it may
/// be by the rule of the candidate `zahlung` (same Konto and amount, at most TAGE days apart) warns,
/// so the Bankumsatz is linked to this Buchung instead of being booked a second time; the nearest
/// days first, at most [`OPEN_LINES_NAMED`]. Every Buchung by hand passes here, so it reads the lines
/// of that amount and those days only (index on bankumsatz (bankkonto_id, buchungstag)), never the
/// books. The warning is kept in the Command-Log, which everyone of the Mandant reads: never for a
/// payroll line, whoever books, and with the day only (no name, remittance text, amount or id), as a
/// line may become payroll later (its Buchung, a stored account of an employee).
pub(crate) async fn open_bank_transaction_warn(ctx: &mut Ctx, buchung_id: Uuid) -> Result<(), Error> {
    let lines: Vec<(Uuid, NaiveDate)> = sqlx::query_as(
        "select u.id, u.buchungstag
         from buchung b
         join (select z.konto, sum(case when z.seite = 'soll' then z.betrag else -z.betrag end) as betrag
               from buchungszeile z where z.buchung_id = $1 group by z.konto) f on f.betrag <> 0
         join bankkonto k on k.konto = f.konto
         join bankumsatz u on u.bankkonto_id = k.id and u.betrag = f.betrag
           and u.buchungstag between b.datum - $2 and b.datum + $2
         where b.id = $1
           and coalesce((select sum(o.betrag) from zuordnung o where o.umsatz_id = u.id
                 and not exists (select 1 from zuordnung_loesung x where x.zuordnung_id = o.id)
                 and not exists (select 1 from buchung s where s.storno_von = o.buchung_id)), 0) = 0
         order by abs(u.buchungstag - b.datum), u.buchungstag, u.id",
    )
    .bind(buchung_id)
    .bind(TAGE as i32)
    .fetch_all(ctx.db())
    .await?;
    if lines.is_empty() {
        return Ok(());
    }
    let lohn = decuma_mandant::richtlinie::lohn_zeilen(ctx.db()).await?;
    for (_, tag) in lines
        .into_iter()
        .filter(|(id, _)| !lohn.contains_key(id))
        .take(OPEN_LINES_NAMED)
    {
        let tag = ctx.sprache.tag(tag);
        ctx.warn(
            "open_bank_transaction_same_amount",
            &format!(
                "An open Bankumsatz of {tag} on this Bankkonto has the amount of this Buchung. If this Buchung is that payment, link them with bank_transaction.assign (zahlung_buchung_id: this Buchung; the Bankumsatz: bank_transaction.list), so it is not booked twice."
            ),
            &format!(
                "Ein offener Bankumsatz vom {tag} auf diesem Bankkonto hat den Betrag dieser Buchung. Ist diese Buchung diese Zahlung, ordne ihn ihr zu, damit sie nicht doppelt gebucht wird."
            ),
        );
    }
    Ok(())
}

/// After an import: a new line without any candidate becomes a Vorgang with the Rückfrage
/// `bankumsatz_ohne_beleg` in the Eingang.
pub(crate) async fn nach_import(ctx: &mut Ctx, neu: &[Uuid]) -> Result<(), Error> {
    if neu.is_empty() {
        return Ok(());
    }
    fixkosten_zuordnen(ctx).await?;
    let l = lage(ctx).await?;
    let art: String = sqlx::query_scalar("select mandantenart from mandant")
        .fetch_one(ctx.db())
        .await?;
    for id in neu {
        let u = l.umsatz(*id)?;
        if !l.offen(u) {
            continue;
        }
        // A card payment the movement returns or does not match (a returned one before any candidate).
        let karte = l.kartenzahlung(u);
        if let Some((art, f)) = karte.filter(|(a, _)| *a == "card_payment_returned" || l.kandidaten(u).is_empty()) {
            karte_fragen(ctx, art, f, Some(u)).await?;
            continue;
        }
        if !l.kandidaten(u).is_empty() {
            continue;
        }
        let mut antworten = vec!["beleg_folgt", "kein_beleg"];
        if art == "natuerliche_person" && u.betrag > Betrag::ZERO {
            antworten.push("privat");
        }
        let wer = u.name.clone().unwrap_or_else(|| u.verwendungszweck.clone());
        let b = betrieb(ctx, None).await?;
        let v = eingang::vorgang_anlegen(ctx, b).await?;
        eingang::rueckfrage_anlegen(
            ctx,
            v,
            "bankumsatz_ohne_beleg",
            &antworten,
            json!({
                "umsatz_id": u.umsatz_id,
                "betrag": u.betrag.to_string(),
                "wer": wer,
                "datum": u.buchungstag.to_string(),
                "zeile": format!("{wer}, {} vom {}", DE.eur(u.betrag), DE.tag(u.buchungstag)),
                "frage_de": format!("Zu diesem Bankumsatz ({wer}, {} vom {}) gibt es keinen Beleg und keinen offenen Posten. Was ist es?", DE.eur(u.betrag), DE.tag(u.buchungstag)),
                "frage_en": format!("This Bankumsatz ({wer}, {} of {}) has no Beleg and no Offener Posten. What is it?", u.betrag, u.buchungstag),
            }),
        )
        .await?;
        sqlx::query("insert into bankumsatz_vorgang (mandant_id, umsatz_id, vorgang_id) values ($1, $2, $3)")
            .bind(ctx.target.id())
            .bind(u.umsatz_id)
            .bind(v)
            .execute(ctx.db())
            .await?;
    }
    // A card payment whose movement has not come although the statements of its Bankkonto cover
    // its day and run more than TAGE days past it.
    let ausbleibend: Vec<&Frei> = l
        .frei
        .iter()
        .filter(|f| {
            let umsaetze = || l.umsaetze.iter().filter(|u| l.konto(u.bankkonto_id).0 == f.konto);
            f.karte
                && umsaetze().any(|u| u.buchungstag <= f.datum)
                && umsaetze().any(|u| (u.buchungstag - f.datum).num_days() > TAGE)
                && !umsaetze()
                    .any(|u| l.offen(u) && u.betrag == f.betrag && (u.buchungstag - f.datum).num_days().abs() <= TAGE)
        })
        .collect();
    for f in ausbleibend {
        karte_fragen(ctx, "card_payment_missing", f, None).await?;
    }
    Ok(())
}

/// A card payment and a bank movement that does not confirm it (kb buchfuehrung/belegfunktion-und-
/// aufbewahrung.md, rule 7: a movement of another amount, a return, or none at all): a Rückfrage, once
/// per card payment; the Buchung of the card payment and any transmitted Voranmeldung stay as they
/// are. The person answers that the payment stands, or corrects the capture (a Storno and a new
/// Buchung, which for a transmitted period belongs to a berichtigte Voranmeldung).
async fn karte_fragen(ctx: &mut Ctx, art: &str, f: &Frei, u: Option<&Bankumsatz>) -> Result<(), Error> {
    let da: bool = sqlx::query_scalar(
        "select exists(select 1 from rueckfrage where art like 'card_payment_%' and bezug->>'buchung_id' = $1)",
    )
    .bind(f.buchung_id.to_string())
    .fetch_one(ctx.db())
    .await?;
    if da {
        return Ok(());
    }
    let karte = format!("Kartenzahlung vom {} über {}", DE.tag(f.datum), DE.eur(f.betrag.abs()));
    let (de, en) = match (art, u) {
        ("card_payment_differs", Some(u)) => (
            format!(
                "Zur {karte} kam ein Kontoumsatz über {} vom {}. Stimmt die Kartenzahlung so?",
                DE.eur(u.betrag.abs()),
                DE.tag(u.buchungstag)
            ),
            format!(
                "For the card payment of {} over {} a bank movement over {} of {} arrived. Does the card payment stand?",
                f.datum,
                f.betrag.abs(),
                u.betrag.abs(),
                u.buchungstag
            ),
        ),
        ("card_payment_returned", Some(u)) => (
            format!(
                "Die {karte} kam am {} zurück. Stimmt die Kartenzahlung so?",
                DE.tag(u.buchungstag)
            ),
            format!(
                "The card payment of {} over {} came back on {}. Does the card payment stand?",
                f.datum,
                f.betrag.abs(),
                u.buchungstag
            ),
        ),
        _ => (
            format!("Zur {karte} ist kein Kontoumsatz gekommen. Stimmt die Kartenzahlung so?"),
            format!(
                "No bank movement arrived for the card payment of {} over {}. Does the card payment stand?",
                f.datum,
                f.betrag.abs()
            ),
        ),
    };
    let hinweis = "Die gebuchte Zahlung und eine übermittelte Voranmeldung bleiben, wie sie sind; korrigierst du die Erfassung, gehört die Änderung eines übermittelten Zeitraums in eine berichtigte Voranmeldung.";
    let b = betrieb(ctx, None).await?;
    let v = eingang::vorgang_anlegen(ctx, b).await?;
    eingang::rueckfrage_anlegen(
        ctx,
        v,
        art,
        &["payment_stands", "capture_corrected"],
        json!({
            "buchung_id": f.buchung_id,
            "umsatz_id": u.map(|u| u.umsatz_id),
            "betrag": f.betrag.to_string(),
            "zeile": karte,
            "frage_de": format!("{de} {hinweis}"),
            "frage_en": format!("{en} The booked payment and a transmitted Voranmeldung stay as they are; if you correct the capture, the change of a transmitted period belongs to a berichtigte Voranmeldung."),
        }),
    )
    .await?;
    if let Some(u) = u {
        sqlx::query("insert into bankumsatz_vorgang (mandant_id, umsatz_id, vorgang_id) values ($1, $2, $3)")
            .bind(ctx.target.id())
            .bind(u.umsatz_id)
            .bind(v)
            .execute(ctx.db())
            .await?;
    }
    Ok(())
}

/// Links every open debit whose only candidate is an expected expense of a recurring expense with
/// the Lieferant and the amount (after an import, a run or a change of the amount): the payment
/// completes the rate, once (kb buchfuehrung/dauerschuldverhaeltnis-vertrag-als-beleg.md,
/// "Folgen für die Software" Nr. 3).
/// Books the rate of an expected expense paid by a debit and links it; `einmalig` for a one-off
/// deviation the person confirmed.
async fn mit_fixkosten(
    ctx: &mut Ctx,
    u: &Bankumsatz,
    konto: String,
    lauf: Uuid,
    einmalig: bool,
) -> Result<Uuid, Error> {
    if u.betrag >= Betrag::ZERO {
        return Err(validation(
            "a recurring expense is paid by a debit",
            "Eine wiederkehrende Ausgabe wird mit einer Belastung bezahlt.",
        ));
    }
    let id = crate::fixkosten::buchen(
        ctx,
        lauf,
        crate::fixkosten::Gegen::Bank(konto),
        u.buchungstag,
        u.buchungstag,
        vec![u.beleg_id],
        Some((-u.betrag, einmalig)),
    )
    .await?;
    verknuepfen(ctx, u, id, true).await?;
    Ok(id)
}

/// Links an open Bankumsatz to an expected expense after the answer to its Rückfrage.
pub(crate) async fn fixkosten_verknuepfen(
    ctx: &mut Ctx,
    umsatz: Uuid,
    lauf: Uuid,
    einmalig: bool,
) -> Result<Uuid, Error> {
    let l = lage(ctx).await?;
    let u = l.umsatz(umsatz)?.clone();
    if !l.offen(&u) {
        return Err(voll_zugeordnet());
    }
    verborgene_zahlung_pruefen(ctx, umsatz).await?;
    let (konto, _) = l.konto(u.bankkonto_id);
    mit_fixkosten(ctx, &u, konto, lauf, einmalig).await
}

pub(crate) async fn fixkosten_zuordnen(ctx: &mut Ctx) -> Result<(), Error> {
    let l = lage(ctx).await?;
    // A debit to the Lieferant whose only candidate is an expected expense with another amount:
    // nothing is linked; the Rückfrage "Betrag weicht vom Vertrag ab" asks, once per Bankumsatz.
    let fragen: Vec<(Bankumsatz, Uuid)> = l
        .umsaetze
        .iter()
        .filter(|u| {
            l.offen(u) && l.zugeordnet(u.umsatz_id).is_zero() && !l.vorgaenge.iter().any(|v| v.0 == u.umsatz_id)
        })
        .filter_map(|u| match l.kandidaten(u).as_slice() {
            [k] if k.art == "fixkosten" && !k.gruende.iter().any(|g| g.code == "betrag") => {
                Some((u.clone(), k.lauf_id?))
            }
            _ => None,
        })
        .collect();
    for (u, lauf) in fragen {
        let Some(f) = l.fixkosten.iter().find(|f| f.lauf_id == lauf) else {
            continue;
        };
        let bezahlt = -u.betrag;
        let b = betrieb(ctx, None).await?;
        let v = eingang::vorgang_anlegen(ctx, b).await?;
        eingang::rueckfrage_anlegen(
            ctx,
            v,
            "fixkosten_betrag_weicht_ab",
            &["nachtrag", "einmalig", "gehoert_nicht_dazu"],
            json!({
                "umsatz_id": u.umsatz_id,
                "lauf_id": lauf,
                "fixkosten_id": f.fixkosten_id,
                "betrag": bezahlt.to_string(),
                "zeile": format!(
                    "{}: {} € statt {} € vom {}",
                    f.lieferant,
                    crate::rechnung::betrag_text(bezahlt),
                    crate::rechnung::betrag_text(f.brutto),
                    crate::rechnung::datum_text(u.buchungstag)
                ),
                "frage_de": format!(
                    "Die Zahlung an {} über {} € vom {} weicht vom Vertrag ab ({} € je Rate). Liegt ein Nachtrag vor, ist es eine einmalige Abweichung, oder gehört die Zahlung nicht zur Serie?",
                    f.lieferant,
                    crate::rechnung::betrag_text(bezahlt),
                    crate::rechnung::betrag_text(f.brutto),
                    crate::rechnung::datum_text(u.buchungstag)
                ),
                "frage_en": format!("The payment to {} of {bezahlt} on {} differs from the contract ({} per rate). Is there a Nachtrag, is it a one-off deviation, or is the payment not part of the series?", f.lieferant, u.buchungstag, f.brutto),
            }),
        )
        .await?;
        sqlx::query("insert into bankumsatz_vorgang (mandant_id, umsatz_id, vorgang_id) values ($1, $2, $3)")
            .bind(ctx.target.id())
            .bind(u.umsatz_id)
            .bind(v)
            .execute(ctx.db())
            .await?;
    }
    let auftraege: Vec<(Uuid, Uuid)> = l
        .umsaetze
        .iter()
        .filter(|u| l.offen(u) && l.zugeordnet(u.umsatz_id).is_zero())
        .filter_map(|u| {
            let k = l.kandidaten(u);
            let k = einziger(&k)?;
            (k.art == "fixkosten").then_some((u.umsatz_id, k.lauf_id?))
        })
        .collect();
    for (umsatz_id, lauf) in auftraege {
        zuordnen(
            ctx,
            ZuordnenPayload {
                umsatz_id,
                posten: None,
                zahlung_buchung_id: None,
                umbuchung_umsatz_id: None,
                erfassung: None,
                fixkosten_lauf_id: Some(lauf),
                differenz: None,
                customer_paid_on: None,
                receipt_day: None,
                provider_payments: None,
            },
        )
        .await?;
    }
    Ok(())
}

// ---------- list and read ----------

#[derive(Serialize, schemars::JsonSchema)]
pub struct Umsatzzeile {
    #[serde(flatten)]
    pub umsatz: Bankumsatz,
    /// offen, zugeordnet, rueckfrage.
    #[serde(rename = "state")]
    pub zustand: String,
    #[serde(rename = "assigned")]
    pub zugeordnet: Betrag,
    #[serde(rename = "matches", alias = "passt")]
    pub passt: bool,
    #[serde(rename = "case_id")]
    pub vorgang_id: Option<Uuid>,
    /// The open Rückfrage (state rueckfrage), the oldest of several: its `command` answers it with one
    /// of its answer codes.
    pub question: Option<eingang::OpenQuestion>,
}

/// The open Rückfrage of each of these Bankumsätze (of all without `only`) that has one: the oldest
/// of all its cases, of the same instant the one with the smallest id.
pub async fn open_questions(
    ctx: &mut Ctx,
    only: Option<&[Uuid]>,
) -> Result<std::collections::HashMap<Uuid, eingang::OpenQuestion>, Error> {
    let rows: Vec<(Uuid, Option<serde_json::Value>)> = sqlx::query_as(
        "select distinct on (bv.umsatz_id) bv.umsatz_id,
           jsonb_build_object('id', r.id, 'art', r.art, 'antworten', r.antworten)
         from bankumsatz_vorgang bv join rueckfrage r on r.vorgang_id = bv.vorgang_id and r.zustand = 'offen'
         where $1::uuid[] is null or bv.umsatz_id = any($1)
         order by bv.umsatz_id, r.erstellt_am, r.id",
    )
    .bind(only)
    .fetch_all(ctx.db())
    .await?;
    Ok(rows
        .into_iter()
        .filter_map(|(u, q)| Some((u, eingang::open_question(q)?)))
        .collect())
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Umsatzliste {
    #[serde(flatten)]
    pub liste: Liste<Umsatzzeile>,
    #[serde(rename = "total_incoming", alias = "summe_eingang")]
    pub summe_eingang: Betrag,
    #[serde(rename = "total_outgoing", alias = "summe_ausgang")]
    pub summe_ausgang: Betrag,
    #[serde(rename = "total_open")]
    pub summe_offen: Betrag,
}

pub struct BankumsatzListe;

impl Command for BankumsatzListe {
    const NAME: &'static str = "bank_transaction.list";
    const DESCRIPTION: &'static str = "The Bankumsätze of the Mandant (lines of bank statements and deliveries), oldest first, with the state of their Abgleich (offen, zugeordnet, rueckfrage), whether one candidate fits, and the sums.";
    const KIND: Kind = Kind::Query;
    const COLUMNS: Option<&'static decuma_commands::liste::Spalten> = Some(&UMSAETZE);
    type Payload = Listenabfrage;
    type Output = Umsatzliste;
    async fn handle(q: Listenabfrage, ctx: &mut Ctx) -> Result<Umsatzliste, Error> {
        betrieb(ctx, None).await?;
        let l = lage(ctx).await?;
        let verborgen = decuma_mandant::richtlinie::lohn_verborgen(ctx).await?;
        let mut fragen = open_questions(ctx, None).await?;
        let zeilen: Vec<Umsatzzeile> = l
            .umsaetze
            .iter()
            .map(|u| {
                let zustand = l.zustand(u);
                let mut umsatz = u.clone();
                if verborgen.contains_key(&u.umsatz_id) {
                    neutral(&mut umsatz);
                }
                Umsatzzeile {
                    zugeordnet: l.zugeordnet(u.umsatz_id),
                    passt: zustand != "zugeordnet"
                        && l.kandidaten(u).iter().any(|k| k.passt && sichtbar(k, &verborgen)),
                    vorgang_id: l
                        .vorgaenge
                        .iter()
                        .find(|v| v.0 == u.umsatz_id)
                        .map(|v| v.1)
                        .filter(|_| !verborgen.contains_key(&u.umsatz_id)),
                    question: fragen
                        .remove(&u.umsatz_id)
                        .filter(|_| !verborgen.contains_key(&u.umsatz_id)),
                    zustand: zustand.into(),
                    umsatz,
                }
            })
            .collect();
        let (_, idx) = q.auswahl(&zeilen, &UMSAETZE)?;
        let (mut ein, mut aus, mut offen) = (Betrag::ZERO, Betrag::ZERO, Betrag::ZERO);
        for i in idx {
            let z = &zeilen[i];
            if z.umsatz.betrag > Betrag::ZERO {
                ein += z.umsatz.betrag;
            } else {
                aus += z.umsatz.betrag;
            }
            offen += z.umsatz.betrag - z.zugeordnet;
        }
        Ok(Umsatzliste {
            liste: q.anwenden(zeilen, &UMSAETZE)?,
            summe_eingang: ein,
            summe_ausgang: aus,
            summe_offen: offen,
        })
    }
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct KontoKurz {
    #[serde(rename = "bank_account_id")]
    pub bankkonto_id: Uuid,
    pub name: String,
    pub konto: String,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Abgleich {
    pub umsatz: Bankumsatz,
    #[serde(rename = "bank_account")]
    pub bankkonto: KontoKurz,
    #[serde(rename = "state")]
    pub zustand: String,
    #[serde(rename = "assigned")]
    pub zugeordnet: Betrag,
    pub offen: Betrag,
    #[serde(rename = "matches", alias = "passt")]
    pub passt: bool,
    #[serde(rename = "candidates")]
    pub kandidaten: Vec<Kandidat>,
    #[serde(rename = "assignments")]
    pub zuordnungen: Vec<Zuordnung>,
    #[serde(rename = "question")]
    pub rueckfrage: Option<Rueckfrage>,
    #[serde(rename = "case_id")]
    pub vorgang_id: Option<Uuid>,
    /// The balance of the Bankkonto after this line: the opening balance and every Bankumsatz up
    /// to it in the order of the bank (booking day, file, position in the file).
    #[serde(rename = "balance_after", alias = "saldo_danach")]
    pub saldo_danach: Betrag,
    /// A credit not linked: the earlier payments without an invoice it may refund (refund_of_payment).
    pub refundable: Vec<crate::refund::RefundablePayment>,
    /// It is marked as the payout of a payment provider.
    pub payout: Option<PayoutOf>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct PayoutOf {
    pub payment_provider_id: Uuid,
    pub name: String,
    /// What the contract with the provider says; null: not answered.
    pub contract: Option<crate::zahlungsdienstleister::ProviderContract>,
    /// The day of receipt may be needed with the link (customer_paid_on); false: only for a payment before
    /// the supply or beyond the invoice.
    pub day_needed: bool,
    /// Customers never pay through the provider before the supply; null: not answered.
    pub never_before_supply: Option<bool>,
    /// buys_claim: the buyer bears the risk of default; null: not stated.
    pub buyer_bears_risk: Option<bool>,
    /// A person stated that the customers of the sold claims have not paid up to this day.
    pub not_paid_until: Option<NaiveDate>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UmsatzId {
    #[serde(rename = "bank_transaction_id", alias = "umsatz_id")]
    pub umsatz_id: Uuid,
}

pub struct BankumsatzLesen;

impl Command for BankumsatzLesen {
    const NAME: &'static str = "bank_transaction.get";
    const DESCRIPTION: &'static str = "The Abgleich of one Bankumsatz: what it is linked to, or its candidates by rules with the reason for each, and its question.";
    const KIND: Kind = Kind::Query;
    type Payload = UmsatzId;
    type Output = Abgleich;
    async fn handle(p: UmsatzId, ctx: &mut Ctx) -> Result<Abgleich, Error> {
        betrieb(ctx, None).await?;
        let l = lage(ctx).await?;
        let u = l.umsatz(p.umsatz_id)?.clone();
        let (name, konto): (String, String) = sqlx::query_as("select name, konto from bankkonto where id = $1")
            .bind(u.bankkonto_id)
            .fetch_one(ctx.db())
            .await?;
        let zustand = l.zustand(&u);
        // A line paying payroll, for whoever lacks "Sieht Lohn": amount and day, no person, no
        // case (its question names the person), no payroll row as a candidate.
        let verborgen = decuma_mandant::richtlinie::lohn_verborgen(ctx).await?;
        let mut kandidaten = if zustand == "zugeordnet" {
            vec![]
        } else {
            l.kandidaten(&u)
        };
        kandidaten.retain(|k| sichtbar(k, &verborgen));
        let lohn = verborgen.contains_key(&u.umsatz_id);
        let vorgang_id = l
            .vorgaenge
            .iter()
            .rev()
            .find(|v| v.0 == u.umsatz_id)
            .map(|v| v.1)
            .filter(|_| !lohn);
        let rueckfrage = match vorgang_id {
            Some(v) => eingang::vorgang(ctx, v)
                .await?
                .rueckfragen
                .into_iter()
                .rev()
                .find(|r| r.zustand == "offen"),
            None => None,
        };
        // The question was asked when nothing fitted; a candidate found since is named in it.
        let rueckfrage = rueckfrage.map(|mut r| {
            if r.art == "bankumsatz_ohne_beleg" && !kandidaten.is_empty() {
                r.frage = ctx
                    .sprache
                    .pick(
                        "A recorded item may fit this Bankumsatz now (candidates): link it, or say what it is.",
                        "Zu diesem Bankumsatz passt jetzt womöglich ein erfasster Posten: Ordne ihn zu oder sag, was es ist.",
                    )
                    .to_string();
            }
            r
        });
        let zugeordnet = l.zugeordnet(u.umsatz_id);
        let mut u = u;
        if lohn {
            neutral(&mut u);
        }
        let saldo_danach: Betrag = sqlx::query_scalar(
            "select k.anfangssaldo + coalesce((select sum(coalesce(x.betrag_waehrung, x.betrag)) from bankumsatz x join einlieferung xe on xe.id = x.einlieferung_id
                where x.bankkonto_id = u.bankkonto_id
                  and (x.buchungstag, xe.eingegangen_am, x.position) <= (u.buchungstag, ue.eingegangen_am, u.position)), 0)
               from bankumsatz u join einlieferung ue on ue.id = u.einlieferung_id join bankkonto k on k.id = u.bankkonto_id
              where u.id = $1",
        )
        .bind(u.umsatz_id)
        .fetch_one(ctx.db())
        .await?;
        let payout = match crate::zahlungsdienstleister::der_auszahlung(ctx, u.umsatz_id).await? {
            Some(a) => Some(PayoutOf {
                day_needed: crate::zahlungsdienstleister::day_may_matter(ctx, &a, u.buchungstag).await?,
                payment_provider_id: a.payment_provider_id,
                name: a.name,
                contract: a.contract,
                never_before_supply: a.never_before_supply,
                buyer_bears_risk: a.buyer_bears_risk,
                not_paid_until: crate::zahlungsdienstleister::not_paid_until(ctx, u.umsatz_id).await?,
            }),
            None => None,
        };
        let refundable = if lohn {
            vec![]
        } else {
            crate::refund::candidates(ctx, &l, &u).await?
        };
        Ok(Abgleich {
            refundable,
            payout,
            saldo_danach,
            bankkonto: KontoKurz {
                bankkonto_id: u.bankkonto_id,
                name,
                konto,
            },
            zustand: zustand.into(),
            zugeordnet,
            offen: u.betrag - zugeordnet,
            passt: kandidaten.iter().any(|k| k.passt),
            kandidaten,
            zuordnungen: l
                .links
                .iter()
                .filter(|z| z.umsatz_id == u.umsatz_id && !verborgen.contains_key(&z.buchung_id))
                .cloned()
                .collect(),
            rueckfrage,
            vorgang_id,
            umsatz: u,
        })
    }
}

/// A Bankumsatz that pays payroll, as a member without "Sieht Lohn" reads it: amount, days and
/// bank reference stay (the Abgleich adds up), the other side and its text do not.
fn neutral(u: &mut Bankumsatz) {
    u.name = Some("Lohnzahlung".into());
    u.iban = None;
    u.verwendungszweck = "Lohnzahlung".into();
    u.ende_zu_ende_referenz = None;
    u.original = None;
}

// ---------- linking ----------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[schemars(rename = "AbgleichDifferenz")]
#[serde(rename_all = "snake_case")]
pub enum Differenz {
    RestOffen,
    /// The bank kept a fee: a credit shorter, or a debit longer, than the remainder.
    Bankgebuehr,
    /// A Posten booked from a foreign currency settled at another euro amount: the difference is
    /// an exchange difference of the payment (Erträge or Aufwendungen aus der Währungsumrechnung);
    /// the tax of the Rechnung stays as converted (Abschnitt 16.4 Abs. 1 Satz 2 UStAE).
    Kursdifferenz,
    /// The difference is the Skonto the Beleg's terms allow, paid within their period.
    Skonto,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[schemars(rename = "AbgleichZuordnenPayload")]
#[serde(deny_unknown_fields)]
pub struct ZuordnenPayload {
    #[serde(rename = "bank_transaction_id", alias = "umsatz_id")]
    pub umsatz_id: Uuid,
    #[serde(default)]
    pub posten: Option<Vec<Uuid>>,
    #[serde(default)]
    pub zahlung_buchung_id: Option<Uuid>,
    #[serde(default)]
    #[serde(rename = "transfer_bank_transaction_id", alias = "umbuchung_umsatz_id")]
    pub umbuchung_umsatz_id: Option<Uuid>,
    #[serde(default)]
    pub erfassung: Option<Erfassung>,
    /// An expected expense of a recurring expense (Fixkosten): books its rate, once.
    #[serde(default)]
    pub fixkosten_lauf_id: Option<Uuid>,
    #[serde(default)]
    #[serde(rename = "difference")]
    pub differenz: Option<Differenz>,
    /// A payout of a payment provider: the day the customers' payments arrived there by its report.
    #[serde(default)]
    pub customer_paid_on: Option<NaiveDate>,
    /// The same, when the contract leaves the day open: the day a person states.
    #[serde(default)]
    pub receipt_day: Option<NaiveDate>,
    /// The same: the payments recorded before (payment.record, weg payment_provider) it carries.
    #[serde(default)]
    pub provider_payments: Option<Vec<Uuid>>,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "AbgleichZugeordnet")]
pub struct Zugeordnet {
    #[serde(rename = "bank_transaction_id", alias = "umsatz_id")]
    pub umsatz_id: Uuid,
    pub buchung_id: Uuid,
    pub posten: Vec<PostenStand>,
    /// The difference to the Posten the Buchung booked (an exchange difference, a bank fee, a
    /// Skonto); none when the payment settles the Posten exactly or the rest stays open.
    pub difference: Option<BookedDifference>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct BookedDifference {
    pub kind: Differenz,
    pub amount: Betrag,
    /// The Konto of the difference (the first line booked for it).
    pub konto: String,
}

pub(crate) async fn verknuepfen(ctx: &mut Ctx, u: &Bankumsatz, buchung: Uuid, eigene: bool) -> Result<(), Error> {
    link(ctx, u, buchung, u.betrag, eigene).await?;
    // Its Vorgang (a Bankumsatz without candidate) is settled by the link.
    let vorgaenge: Vec<(Uuid, String)> = sqlx::query_as(
        "select v.id, v.zustand from bankumsatz_vorgang bv join vorgang v on v.id = bv.vorgang_id
         join rueckfrage r on r.vorgang_id = v.id and r.art = 'bankumsatz_ohne_beleg' where bv.umsatz_id = $1",
    )
    .bind(u.umsatz_id)
    .fetch_all(ctx.db())
    .await?;
    for (v, z) in vorgaenge {
        if z != "gebucht" && z != "erledigt_ohne_buchung" {
            eingang::erledigen(ctx, v, "zugeordnet", None).await?;
        } else {
            // A booked case keeps its Buchung; the question of its line ends with the link (kb
            // banking/zahlungsabgleich-und-offene-posten.md: a matched line is settled).
            sqlx::query(
                "update rueckfrage set zustand = 'zurueckgezogen', beantwortet_am = $2
                  where vorgang_id = $1 and art = 'bankumsatz_ohne_beleg' and zustand = 'offen'",
            )
            .bind(v)
            .bind(ctx.now)
            .execute(ctx.db())
            .await?;
        }
    }
    Ok(())
}

/// A row of the Abgleich: `betrag` is what the Buchung moves on the Bankkonto (zero: a payment at a
/// provider its payout carries).
async fn link(ctx: &mut Ctx, u: &Bankumsatz, buchung: Uuid, betrag: Betrag, eigene: bool) -> Result<(), Error> {
    sqlx::query(
        "insert into zuordnung (mandant_id, id, umsatz_id, buchung_id, betrag, eigene_buchung, angelegt_am)
         values ($1, $2, $3, $4, $5, $6, $7)",
    )
    .bind(ctx.target.id())
    .bind(Uuid::new_v4())
    .bind(u.umsatz_id)
    .bind(buchung)
    .bind(betrag)
    .bind(eigene)
    .bind(ctx.now)
    .execute(ctx.db())
    .await?;
    Ok(())
}

fn voll_zugeordnet() -> Error {
    konflikt(
        "this Bankumsatz is linked in full already",
        "Dieser Bankumsatz ist schon vollständig zugeordnet.",
    )
    .next("Undo the link first (bank_transaction.unassign).")
    .next_de("Zuordnung lösen")
}

/// The fee the bank or a provider kept, as the Kategorie bankgebuehren books it.
async fn gebuehr_zeilen(ctx: &mut Ctx, tag: NaiveDate, betrag: Betrag) -> Result<Vec<journal::Line>, Error> {
    let b = betrieb(ctx, None).await?;
    let plan = journal::plan(ctx, b, tag, true).await?;
    let (_, kats) = regeln::kategorien(ctx, tag).await?;
    let k = kats
        .iter()
        .find(|k| k.schluessel == "bankgebuehren")
        .ok_or_else(|| not_found("Kategorie", "Die Kategorie bankgebuehren"))?;
    let key = k.steuerschluessel.values().next().cloned().unwrap_or_default();
    Ok(journal::ableiten(
        &plan,
        &Basis {
            konto: plan.konto_der_regel(&k.konto)?,
            seite: Seite::Soll,
            betrag,
            ist_brutto: true,
            steuer: None,
            schluessel: key,
            vorsteuer_abziehbar: false,
            kostenstelle_id: None,
        },
        &Tage {
            leistung: Some(tag),
            ..Default::default()
        },
    )?
    .zeilen)
}

/// Links a Bankumsatz to Offene Posten: posts the payment Buchung (or, opposite to the Posten,
/// the return of a payment).
async fn an_posten(
    ctx: &mut Ctx,
    l: &Lage,
    u: &Bankumsatz,
    ids: &[Uuid],
    differenz: Option<Differenz>,
    (customer_paid_on, receipt_day): (Option<NaiveDate>, Option<NaiveDate>),
) -> Result<Zugeordnet, Error> {
    if ids.is_empty() {
        return Err(validation(
            "name at least one Offener Posten",
            "Nenne mindestens einen Offenen Posten.",
        ));
    }
    // The payout of a payment provider: under Istversteuerung the contract decides the day of receipt.
    let anbieter = crate::zahlungsdienstleister::der_auszahlung(ctx, u.umsatz_id).await?;
    let mut gebuehr_betrag = None;
    let mut posten = Vec::new();
    for id in ids {
        posten.push(zahlung::einer(ctx, *id).await?);
    }
    let art = posten[0].art;
    if posten.iter().any(|p| p.art != art) {
        return Err(validation(
            "one Bankumsatz pays either Forderungen or Verbindlichkeiten",
            "Ein Bankumsatz begleicht entweder Forderungen oder Verbindlichkeiten.",
        ));
    }
    let betrag = u.betrag.abs();
    let passend = art.eingang() == (u.betrag > Betrag::ZERO);
    // An Anzahlung is received alone, within what was requested (crate::anzahlung).
    if art == Art::Anzahlung && (posten.len() > 1 || !passend || betrag > posten[0].rest) {
        return Err(validation(
            "a Bankumsatz pays one Anzahlungsrechnung, at most its remainder",
            "Ein Bankumsatz begleicht eine Anzahlungsrechnung, höchstens ihren Rest.",
        )
        .next("Link the excess to the Schlussrechnung once issued, or record the payment by hand.")
        .next_de("Den Mehrbetrag nach dem Ausstellen der Schlussrechnung dieser zuordnen, oder die Zahlung von Hand erfassen."));
    }
    let (konto, _) = l.konto(u.bankkonto_id);
    // A Posten booked from a foreign currency settled at another euro amount: the difference is an
    // exchange difference of the payment and is booked (kb umsatzsteuer/waehrungsumrechnung.md,
    // "Kursdifferenz bei der Zahlung"); the tax of the Rechnung does not change.
    let differenz = match (differenz, posten.as_slice()) {
        (None, [p])
            if passend && p.rest != betrag && crate::waehrung::der_buchung(ctx, p.buchung_id).await?.is_some() =>
        {
            Some(Differenz::Kursdifferenz)
        }
        (d, _) => d,
    };
    let offen: Betrag = posten.iter().map(|p| p.rest).sum();
    let excess = passend && betrag > offen && differenz != Some(Differenz::Kursdifferenz);
    let apart = match &anbieter {
        Some(a) => {
            let credit = (u.umsatz_id, u.buchungstag);
            crate::zahlungsdienstleister::apart(ctx, a, credit, customer_paid_on, receipt_day, ids, excess).await?
        }
        None => None,
    };
    let tag = apart.as_ref().map_or(u.buchungstag, |(_, t)| *t);
    if apart.is_some() && (!passend || art == Art::Verbindlichkeit || differenz == Some(Differenz::Skonto)) {
        return Err(validation(
            "a payout with its day pays Forderungen; a Skonto is recorded with the payment",
            "Eine Auszahlung mit ihrem Tag begleicht Forderungen; ein Skonto erfasst du mit der Zahlung.",
        )
        .next("Record the payment on its day (payment.record, weg payment_provider), then link the payout to it (provider_payments).")
        .next_de("Erfasse die Zahlung mit ihrem Tag und ordne ihr die Auszahlung zu."));
    }
    if let [p] = posten.as_slice()
        && p.ausfall.is_some()
        && passend
        && apart.is_none()
    {
        let (id, _) = crate::ausfall::nachzahlung(
            ctx,
            p,
            betrag,
            u.buchungstag,
            Weg::Bank,
            &konto,
            Some(u.bankkonto_id),
            vec![u.beleg_id],
        )
        .await?;
        verknuepfen(ctx, u, id, true).await?;
        return Ok(Zugeordnet {
            umsatz_id: u.umsatz_id,
            buchung_id: id,
            posten: zahlung::staende(ctx, &[p.posten_id]).await?,
            difference: None,
        });
    }
    let mut extra = vec![];
    let teile: Vec<(OffenerPosten, Betrag)> = if !passend {
        let [p] = posten.as_slice() else {
            return Err(validation(
                "a returned payment returns one payment of one Posten",
                "Eine Rückbuchung betrifft eine Zahlung eines Postens.",
            ));
        };
        if !p.zahlungen.iter().any(|z| !z.storniert && z.betrag >= betrag) {
            return Err(validation(
                format!(
                    "a {} for a {} needs a payment of it to return; Posten {} has none of {betrag}",
                    if u.betrag > Betrag::ZERO { "credit" } else { "debit" },
                    art.as_str(),
                    p.nummer
                ),
                format!(
                    "Ein{} für eine {} setzt eine Zahlung voraus, die zurückgeht; der Posten {} hat keine über {}.",
                    if u.betrag > Betrag::ZERO {
                        "e Gutschrift"
                    } else {
                        "e Belastung"
                    },
                    if art == Art::Forderung {
                        "Forderung"
                    } else {
                        "Verbindlichkeit"
                    },
                    p.nummer,
                    DE.eur(betrag)
                ),
            ));
        }
        // A refund in a later year than the payment it returns: which year's Gesamtumsatz of a
        // Kleinunternehmer it reduces is open (kb umsatzsteuer/kleinunternehmer-19-ustg.md,
        // catalog ustva-ku-015); not booked on its own.
        if art == Art::Forderung
            && crate::regeln::status(ctx, u.buchungstag).await?.kleinunternehmer
            && !p
                .zahlungen
                .iter()
                .any(|z| !z.storniert && z.betrag > Betrag::ZERO && z.datum.year() == u.buchungstag.year())
        {
            return Err(validation(
                "a refund in another year than the payment it returns is not booked by this product for a Kleinunternehmer",
                "Eine Rückzahlung in einem anderen Jahr als die Zahlung, die sie zurückgibt, bucht dieses Produkt für einen Kleinunternehmer nicht.",
            )
            .next("That depends on your case. Decuma does not decide it. Book the refund by hand (buchung.post), in the year whose Gesamtumsatz it reduces.")
            .next_de("Das hängt von deinem Fall ab. Decuma entscheidet das nicht. Buche die Rückzahlung von Hand, in dem Jahr, dessen Gesamtumsatz sie mindert."));
        }
        vec![(p.clone(), -betrag)]
    } else {
        if let Some(p) = posten.iter().find(|p| p.rest <= Betrag::ZERO) {
            return Err(zahlung::schon_ausgeglichen(p));
        }
        let gesamt: Betrag = posten.iter().map(|p| p.rest).sum();
        let mut rest = betrag;
        let n = posten.len();
        let mut t = Vec::new();
        for (i, p) in posten.iter().enumerate() {
            let x = if i + 1 == n {
                if matches!(
                    differenz,
                    Some(Differenz::Bankgebuehr | Differenz::Kursdifferenz | Differenz::Skonto)
                ) {
                    p.rest
                } else {
                    rest
                }
            } else {
                p.rest.min(rest)
            };
            rest -= x.min(rest);
            t.push((p.clone(), x));
        }
        let diff = gesamt - betrag;
        match differenz {
            Some(Differenz::Skonto) => {
                let [p] = posten.as_slice() else {
                    return Err(validation(
                        "a Skonto applies to one Posten",
                        "Ein Skonto gilt für einen Posten.",
                    ));
                };
                extra = crate::skonto::pruefen_und_zeilen(ctx, p, betrag, u.buchungstag).await?;
            }

            _ if !diff.is_zero()
                && posten.len() == 1
                && crate::skonto::ausserhalb(ctx, &posten[0], betrag, u.buchungstag).await? => {}
            Some(Differenz::Kursdifferenz) => {
                if diff.is_zero() {
                    return Err(validation("there is no difference", "Es gibt keine Differenz."));
                }
                for p in &posten {
                    if crate::waehrung::der_buchung(ctx, p.buchung_id).await?.is_none() {
                        return Err(validation(
                            format!("kursdifferenz applies to a Posten booked from a foreign currency; Posten {} is in euro", p.nummer),
                            format!("Eine Kursdifferenz gibt es nur bei einem Posten aus fremder Währung; der Posten {} ist in Euro.", p.nummer),
                        )
                        .next("Is the invoice in a foreign currency, add it first (buchung.add_currency); is it in euro, choose bankgebuehr for a surplus the bank charged, else rest_offen.")
                        .next_de("Lautet die Rechnung auf eine fremde Währung, ergänze sie zuerst an der Buchung; lautet sie auf Euro, wähle für einen Mehrbetrag der Bank Bankgebühr, sonst Rest bleibt offen."));
                    }
                }
                // Less came in, or more went out, than the Posten: a loss; else a gain.
                let verlust = (u.betrag > Betrag::ZERO) == (diff > Betrag::ZERO);
                extra = vec![journal::Line {
                    // kb accounting/konten-je-funktion-skr03-skr04.md: the difference at payment
                    // (6880 and 4840 are for the valuation at the balance-sheet date).
                    konto: crate::zahlung::regel_konto(ctx, u.buchungstag, if verlust { "6881" } else { "4847" })
                        .await?,
                    seite: if verlust { Seite::Soll } else { Seite::Haben },
                    betrag: diff.abs(),
                    steuerschluessel: None,
                    steuerschluessel_ab: None,
                    rolle: None,
                    meldedatum: None,
                    bei_zahlung: false,
                    leistung_meldedatum: None,
                    kostenstelle_id: None,
                }];
            }
            Some(Differenz::Bankgebuehr) => {
                // A fee shortens a credit or lengthens a debit (kb banking/zahlungsabgleich-und-offene-posten.md:
                // the bank's charge is an own expense).
                let gebuehr = if u.betrag > Betrag::ZERO { diff } else { -diff };
                if gebuehr <= Betrag::ZERO {
                    return Err(validation(
                        "bankgebuehr applies to a credit shorter, or a debit longer, than the remainder",
                        "Bankgebühr gilt für eine Gutschrift, die kleiner, oder eine Belastung, die größer ist als der Rest.",
                    )
                    .next("Choose rest_offen, or link the excess as an overpayment.")
                    .next_de("Wähle Rest bleibt offen, oder ordne den Mehrbetrag als Überzahlung zu."));
                }
                gebuehr_betrag = Some(gebuehr);
                extra = gebuehr_zeilen(ctx, u.buchungstag, gebuehr).await?;
            }
            _ if !diff.is_zero() => {
                let (en, de) = if diff > Betrag::ZERO {
                    // Up to the Kleindifferenz parameter the waiver of the rest is offered; it is
                    // never booked by itself (open_item.write_off_remainder).
                    let angebot = crate::ausfall::kleindifferenz_grenze(ctx, u.buchungstag).await?;
                    let (klein_en, klein_de) =
                        if posten.len() == 1 && crate::ausgaben::rest_erlassen_anbieten(diff, angebot) {
                            (
                                ", or Rest erlassen (open_item.write_off_remainder) when the rest is waived for good",
                                ", oder Rest erlassen, wenn auf den Rest endgültig verzichtet wird",
                            )
                        } else {
                            ("", "")
                        };
                    (
                        format!(
                            "The Bankumsatz is {diff} less than the remainder; the rest stays open. Answers: rest_offen, or bankgebuehr when the bank kept a fee{klein_en}."
                        ),
                        format!(
                            "Der Bankumsatz ist {} kleiner als der Rest; der Rest bleibt offen. Antworten: Rest bleibt offen, oder Bankgebühr, wenn die Bank ein Entgelt einbehielt{klein_de}.",
                            DE.eur(diff)
                        ),
                    )
                } else {
                    (
                        format!(
                            "The Bankumsatz is {} more than the remainder; the excess stays as a credit on the Posten with a Rückfrage.",
                            -diff
                        ),
                        format!(
                            "Der Bankumsatz ist {} größer als der Rest; der Mehrbetrag bleibt als Guthaben am Posten, mit einer Rückfrage.",
                            DE.eur(-diff)
                        ),
                    )
                };
                ctx.warn("amount_differs", &en, &de);
            }
            _ => {}
        }
        t
    };
    let difference = match (differenz, extra.first()) {
        (Some(kind @ (Differenz::Kursdifferenz | Differenz::Bankgebuehr | Differenz::Skonto)), Some(z)) => {
            Some(BookedDifference {
                kind,
                amount: (teile.iter().map(|(_, b)| *b).sum::<Betrag>() - betrag).abs(),
                konto: z.konto.clone(),
            })
        }
        _ => None,
    };
    let teil: Vec<Teil> = teile.iter().map(|(p, b)| Teil { posten: p, betrag: *b }).collect();
    let text = format!("{} {}", u.name.clone().unwrap_or_default(), u.verwendungszweck)
        .trim()
        .to_string();
    let buchung_id = match (&anbieter, &apart) {
        // The payments on their day at the provider, then the payout on the day of the credit.
        (Some(a), Some((transit, tag))) => {
            let g = zahlung::buchen(
                ctx,
                &teil,
                *tag,
                Weg::PaymentProvider,
                transit,
                None,
                vec![],
                vec![u.beleg_id],
                text,
            )
            .await?;
            let gesamt = teile.iter().map(|(_, b)| *b).sum();
            let id = crate::zahlungsdienstleister::book_payout(ctx, a, u, &konto, gesamt, extra).await?;
            verknuepfen(ctx, u, id, true).await?;
            crate::zahlungsdienstleister::basis(ctx, a, u.umsatz_id, customer_paid_on, receipt_day).await?;
            link(ctx, u, g.buchung_id, Betrag::ZERO, true).await?;
            id
        }
        _ => {
            let g = zahlung::buchen(
                ctx,
                &teil,
                u.buchungstag,
                Weg::Bank,
                &konto,
                Some(u.bankkonto_id),
                extra,
                vec![u.beleg_id],
                text,
            )
            .await?;
            if !passend && art == Art::Verbindlichkeit {
                for (p, _) in &teile {
                    crate::gutschrift::reduce_after_return(ctx, p.posten_id, u.buchungstag).await?;
                }
            }
            verknuepfen(ctx, u, g.buchung_id, true).await?;
            g.buchung_id
        }
    };
    if let (Some(a), Some(f)) = (&anbieter, gebuehr_betrag) {
        crate::zahlungsdienstleister::gebuehr_fragen(ctx, a, u.umsatz_id, u.buchungstag, f).await?;
    }
    if let ([(p, _)], true) = (teile.as_slice(), passend) {
        crate::ausfall::rest_offen_melden(ctx, p.posten_id, tag).await?;
    }
    let ueber = passend && teile.last().is_some_and(|(p, b)| *b > p.rest);
    if ueber {
        let b = betrieb(ctx, None).await?;
        let v = eingang::vorgang_anlegen(ctx, b).await?;
        let mehr = teile
            .iter()
            .map(|(p, b)| *b - p.rest)
            .filter(|d| *d > Betrag::ZERO)
            .sum::<Betrag>();
        let mut sperrt = false;
        let mut steuer_gezahlt = false;
        for (p, _) in teile.iter().filter(|(p, b)| *b > p.rest) {
            sperrt |= zahlung::ueberzahlung_sperrt_posten(ctx, p).await?;
            steuer_gezahlt |= zahlung::tax_shown_overpaid(ctx, p).await?;
        }
        if steuer_gezahlt {
            // The excess may be the German tax shown: open as an overpayment to the issuer, the
            // period of the payment blocked until the person says whether it is refunded.
            eingang::rueckfrage_anlegen(
                ctx,
                v,
                "ueberzahlung",
                &["wird_erstattet", NOT_REFUNDED],
                json!({
                    "umsatz_id": u.umsatz_id,
                    "betrag": mehr.to_string(),
                    "sperrt": true,
                    TAX_SHOWN_PAID: true,
                    "zeile": format!("Überzahlung {} vom {}", DE.eur(mehr), DE.tag(u.buchungstag)),
                    "frage_de": format!("{} mehr als offen, wohl die ausgewiesene deutsche Steuer: Erstattet der Aussteller sie, oder berichtigt er die Rechnung ohne deutsche Steuer?", DE.eur(mehr)),
                    "frage_en": format!("{mehr} more than open, likely the German tax shown: does the issuer refund it or correct the invoice without German tax?"),
                    "antwort_texte_de": { "wird_erstattet": "Wird erstattet oder berichtigt", NOT_REFUNDED: "Wird nicht erstattet" },
                    "antwort_texte_en": { "wird_erstattet": "Refunded or corrected", NOT_REFUNDED: "Not refunded" },
                }),
            )
            .await?;
        } else {
            eingang::rueckfrage_anlegen(
            ctx,
            v,
            "ueberzahlung",
            &["wird_erstattet", "wird_verrechnet"],
            json!({
                "umsatz_id": u.umsatz_id,
                "betrag": mehr.to_string(),
                // The excess of own tax is computed; only another line blocks the Meldung.
                "sperrt": sperrt,
                "zeile": format!("Überzahlung {} vom {}", DE.eur(mehr), DE.tag(u.buchungstag)),
                "frage_de": format!("{} mehr als offen: Wird der Mehrbetrag erstattet oder verrechnet?", DE.eur(mehr)),
                "frage_en": format!("{mehr} more than open: is the excess paid back or set off?"),
            }),
        )
        .await?;
        }
        sqlx::query("insert into bankumsatz_vorgang (mandant_id, umsatz_id, vorgang_id) values ($1, $2, $3)")
            .bind(ctx.target.id())
            .bind(u.umsatz_id)
            .bind(v)
            .execute(ctx.db())
            .await?;
    }
    let ids: Vec<Uuid> = teile.iter().map(|(p, _)| p.posten_id).collect();
    let mut st = zahlung::staende(ctx, &ids).await?;
    for (s, (_, b)) in st.iter_mut().zip(&teile) {
        s.betrag = *b;
    }
    Ok(Zugeordnet {
        umsatz_id: u.umsatz_id,
        buchung_id,
        posten: st,
        difference,
    })
}

/// The overpayment question when the excess may be the German tax shown on a reverse-charge invoice.
pub const TAX_SHOWN_PAID: &str = "tax_shown_paid";
pub const NOT_REFUNDED: &str = "nicht_erstattet";

/// The Bankumsätze not linked yet (for another Command's candidates, a tax payment).
pub async fn offene(ctx: &mut Ctx) -> Result<Vec<Bankumsatz>, Error> {
    let l = lage(ctx).await?;
    Ok(l.umsaetze
        .iter()
        .filter(|u| l.zugeordnet(u.umsatz_id).is_zero())
        .cloned()
        .collect())
}

/// Links a Bankumsatz to a payment Buchung on the Konto of its Bankkonto that another Command
/// posted (a tax payment): nothing is booked again. A line or a Buchung linked already is refused.
pub async fn an_buchung(ctx: &mut Ctx, umsatz_id: Uuid, buchung_id: Uuid) -> Result<Bankumsatz, Error> {
    let l = lage(ctx).await?;
    let u = l.umsatz(umsatz_id)?.clone();
    if !l.zugeordnet(u.umsatz_id).is_zero() {
        return Err(voll_zugeordnet());
    }
    let f = l.frei.iter().find(|f| f.buchung_id == buchung_id).ok_or_else(|| {
        konflikt(
            "a Bankumsatz is linked to this payment already",
            "Dieser Zahlung ist schon ein Bankumsatz zugeordnet.",
        )
        .next("Undo that link first (bank_transaction.unassign).")
        .next_de("Zuordnung lösen")
    })?;
    let (konto, _) = l.konto(u.bankkonto_id);
    if f.betrag != u.betrag || f.konto != konto {
        return Err(validation(
            format!(
                "the payment {} on Konto {} is not the Bankumsatz {} on Konto {konto}",
                f.betrag, f.konto, u.betrag
            ),
            format!(
                "Die Zahlung {} auf Konto {} ist nicht der Bankumsatz {} auf Konto {konto}.",
                decuma_commands::Sprache::De.eur(f.betrag),
                f.konto,
                decuma_commands::Sprache::De.eur(u.betrag)
            ),
        ));
    }
    verknuepfen(ctx, &u, buchung_id, false).await?;
    Ok(u)
}

/// The Posten a payment Buchung pays (a Buchung paid at once: itself).
async fn bezahlt_mit(ctx: &mut Ctx, zahlung: Uuid) -> Result<Vec<Uuid>, Error> {
    let paid: Vec<Uuid> = sqlx::query_scalar("select distinct posten_id from zahlung where buchung_id = $1")
        .bind(zahlung)
        .fetch_all(ctx.db())
        .await?;
    Ok(if paid.is_empty() { vec![zahlung] } else { paid })
}

pub(crate) async fn zuordnen(ctx: &mut Ctx, p: ZuordnenPayload) -> Result<Zugeordnet, Error> {
    betrieb(ctx, None).await?;
    let l = lage(ctx).await?;
    let u = l.umsatz(p.umsatz_id)?.clone();
    if !l.offen(&u) {
        return Err(voll_zugeordnet());
    }
    if !l.zugeordnet(u.umsatz_id).is_zero() {
        return Err(validation(
            "this Bankumsatz is linked in part; undo that link first",
            "Dieser Bankumsatz ist teilweise zugeordnet; löse diese Zuordnung zuerst.",
        ));
    }
    let n = [
        p.posten.is_some(),
        p.zahlung_buchung_id.is_some(),
        p.umbuchung_umsatz_id.is_some(),
        p.erfassung.is_some(),
        p.fixkosten_lauf_id.is_some(),
        p.provider_payments.is_some(),
    ]
    .iter()
    .filter(|x| **x)
    .count();
    if n != 1 {
        return Err(validation(
            "give exactly one of posten, zahlung_buchung_id, umbuchung_umsatz_id, erfassung, fixkosten_lauf_id, provider_payments",
            "Gib genau eines an: posten, zahlung_buchung_id, umbuchung_umsatz_id, erfassung, fixkosten_lauf_id, provider_payments.",
        ));
    }
    let (konto, _) = l.konto(u.bankkonto_id);
    let tage = (p.customer_paid_on, p.receipt_day);
    let anbieter = crate::zahlungsdienstleister::der_auszahlung(ctx, u.umsatz_id).await?;
    if anbieter.is_none() && (tage != (None, None) || p.provider_payments.is_some()) {
        return Err(validation(
            "customer_paid_on, receipt_day and provider_payments are for a payout of a payment provider",
            "Der Tag der Zahlung beim Anbieter gehört zu einer Auszahlung eines Zahlungsdienstleisters.",
        )
        .next("Mark the credit as a payout first (bank_transaction.mark_payout).")
        .next_de("Markiere die Gutschrift zuerst als Auszahlung."));
    }
    if let (Some(a), true) = (&anbieter, p.erfassung.is_some() || p.zahlung_buchung_id.is_some()) {
        let paid = match p.zahlung_buchung_id {
            Some(b) => bezahlt_mit(ctx, b).await?,
            None => vec![],
        };
        crate::zahlungsdienstleister::refuse_credit_day(ctx, a, u.buchungstag, &paid).await?;
    }
    if let Some(ids) = &p.posten {
        return an_posten(ctx, &l, &u, ids, p.differenz, tage).await;
    }
    if let (Some(ids), Some(a)) = (&p.provider_payments, &anbieter) {
        let gesamt = crate::zahlungsdienstleister::recorded_payments(ctx, a, (u.umsatz_id, u.buchungstag), ids).await?;
        let gebuehr = gesamt - u.betrag;
        let extra = match p.differenz {
            _ if gebuehr.is_zero() => vec![],
            Some(Differenz::Bankgebuehr) if gebuehr > Betrag::ZERO => {
                gebuehr_zeilen(ctx, u.buchungstag, gebuehr).await?
            }
            _ => {
                return Err(validation(
                    format!("the payments are {gesamt}, the payout {}", u.betrag),
                    format!(
                        "Die Zahlungen ergeben {}, die Auszahlung {}.",
                        DE.eur(gesamt),
                        DE.eur(u.betrag)
                    ),
                )
                .next("Name every payment the payout carries; difference bankgebuehr takes the fee the provider kept.")
                .next_de(
                    "Nenne jede Zahlung der Auszahlung; was der Anbieter einbehielt, ist die Differenz Bankgebühr.",
                ));
            }
        };
        let difference = extra.first().map(|z| BookedDifference {
            kind: Differenz::Bankgebuehr,
            amount: gebuehr,
            konto: z.konto.clone(),
        });
        let id = crate::zahlungsdienstleister::book_payout(ctx, a, &u, &konto, gesamt, extra).await?;
        verknuepfen(ctx, &u, id, true).await?;
        crate::zahlungsdienstleister::basis(ctx, a, u.umsatz_id, None, None).await?;
        for b in ids {
            link(ctx, &u, *b, Betrag::ZERO, false).await?;
        }
        if gebuehr > Betrag::ZERO {
            crate::zahlungsdienstleister::gebuehr_fragen(ctx, a, u.umsatz_id, u.buchungstag, gebuehr).await?;
        }
        return Ok(Zugeordnet {
            umsatz_id: u.umsatz_id,
            buchung_id: id,
            posten: vec![],
            difference,
        });
    }
    if let Some(lauf) = p.fixkosten_lauf_id {
        let id = mit_fixkosten(ctx, &u, konto, lauf, false).await?;
        return Ok(Zugeordnet {
            umsatz_id: u.umsatz_id,
            buchung_id: id,
            posten: vec![],
            difference: None,
        });
    }
    if let Some(b) = p.zahlung_buchung_id {
        let f = l.frei.iter().find(|f| f.buchung_id == b).ok_or_else(|| {
            validation(
                "this Buchung moves no money on a Bankkonto that a Bankumsatz could be (or one is linked to it already)",
                "Diese Buchung ist keine Bankzahlung, die zu einem Bankumsatz passt (oder ihr ist schon einer zugeordnet).",
            )
        })?;
        if f.betrag != u.betrag || f.konto != konto {
            return Err(validation(
                format!(
                    "the payment {} on Konto {} is not the Bankumsatz {} on Konto {konto}",
                    f.betrag, f.konto, u.betrag
                ),
                format!(
                    "Die Zahlung {} auf Konto {} ist nicht der Bankumsatz {} auf Konto {konto}.",
                    DE.eur(f.betrag),
                    f.konto,
                    DE.eur(u.betrag)
                ),
            ));
        }
        verknuepfen(ctx, &u, b, false).await?;
        ctx.warn(
            "payment_already_recorded",
            &format!("The payment was recorded before (Buchung {}); the Bankumsatz is linked to it, nothing is booked again.", f.nummer),
            &format!("Die Zahlung war schon erfasst (Buchung {}); der Bankumsatz ist ihr zugeordnet, nichts wird doppelt gebucht.", f.nummer),
        );
        let posten: Vec<Uuid> =
            sqlx::query_scalar("select posten_id from zahlung where buchung_id = $1 and posten_id <> buchung_id")
                .bind(b)
                .fetch_all(ctx.db())
                .await?;
        return Ok(Zugeordnet {
            umsatz_id: u.umsatz_id,
            buchung_id: b,
            posten: zahlung::staende(ctx, &posten).await?,
            difference: None,
        });
    }
    if let Some(v) = p.umbuchung_umsatz_id {
        let w = l.umsatz(v)?.clone();
        if !l.kandidaten(&u).iter().any(|k| k.umsatz_id == Some(v)) {
            return Err(validation(
                "the other Bankumsatz is no transfer to this one: an open line on another own Bankkonto with the opposite amount, at most 5 days apart, naming one of the two accounts",
                "Der andere Bankumsatz ist keine Umbuchung zu diesem: ein offener Umsatz auf einem anderen eigenen Bankkonto mit dem Gegenbetrag, höchstens 5 Tage entfernt, der eines der beiden Konten nennt.",
            ));
        }
        let (konto_w, _) = l.konto(w.bankkonto_id);
        let b = betrieb(ctx, None).await?;
        let plan = journal::plan(ctx, b, u.buchungstag, true).await?;
        let (soll, haben) = if u.betrag > Betrag::ZERO {
            (konto.clone(), konto_w)
        } else {
            (konto_w, konto.clone())
        };
        let z = |k: String, s: Seite| journal::Line {
            konto: k,
            seite: s,
            betrag: u.betrag.abs(),
            steuerschluessel: None,
            steuerschluessel_ab: None,
            rolle: None,
            meldedatum: None,
            bei_zahlung: false,
            leistung_meldedatum: None,
            kostenstelle_id: None,
        };
        let (id, _) = journal::buchen(
            ctx,
            &plan,
            Neu {
                betrieb: b,
                datum: u.buchungstag.min(w.buchungstag),
                text: "Umbuchung zwischen eigenen Bankkonten".into(),
                zeilen: vec![z(soll, Seite::Soll), z(haben, Seite::Haben)],
                belege: vec![u.beleg_id, w.beleg_id],
                vorgang: None,
                storno_von: None,
                korrektur_von: None,
                erfassung: None,
            },
        )
        .await?;
        verknuepfen(ctx, &u, id, true).await?;
        verknuepfen(ctx, &w, id, true).await?;
        return Ok(Zugeordnet {
            umsatz_id: u.umsatz_id,
            buchung_id: id,
            posten: vec![],
            difference: None,
        });
    }
    let mut e = p.erfassung.expect("counted above");
    let fremd = e.belegdaten.waehrung.as_deref().is_some_and(|w| w != "EUR");
    let differenz = p.differenz.or(fremd.then_some(Differenz::Kursdifferenz));
    // An invoice of another day than the bank line's: the invoice on its date against the
    // Verbindlichkeit or Forderung, the payment on the day of the bank line (kb banking/
    // zahlungsabgleich-und-offene-posten.md, "Buchungssätze"); on the same day one Buchung (GoBD Rz. 49).
    let other_day = e.belegdaten.belegdatum.is_some_and(|d| d != u.buchungstag);
    if other_day && differenz.is_none() && anbieter.is_none() {
        e.bezahlt = Some(Bezahlt::NochOffen);
        let r = erfassung::erfassen(ctx, e, None, None, None)
            .await
            .map_err(|e| e.nest("erfassung"))?;
        let id = r.buchung_id.ok_or_else(|| {
            validation(
                "the capture became a Rückfrage (a duplicate?), not a Buchung; answer it first",
                "Die Erfassung wurde zur Rückfrage (eine Dublette?), nicht zur Buchung; beantworte sie zuerst.",
            )
        })?;
        let rest = zahlung::einer(ctx, id).await?.rest;
        if rest != u.betrag.abs() {
            return Err(validation(
                format!("the capture is over {rest}, the Bankumsatz {}", u.betrag),
                format!("Die Erfassung lautet über {}, der Bankumsatz über {}.", DE.eur(rest), DE.eur(u.betrag)),
            )
            .next("Correct the amounts, or send differenz: kursdifferenz (a Beleg in a foreign currency) or bankgebuehr (a fee of the bank).")
            .next_de("Korrigiere die Beträge, oder wähle als Differenz Kursdifferenz (Beleg in fremder Währung) oder Bankgebühr (Entgelt der Bank)."));
        }
        return an_posten(ctx, &l, &u, &[id], None, tage).await;
    }
    if matches!(differenz, Some(Differenz::Bankgebuehr | Differenz::Kursdifferenz)) {
        // The Beleg is booked at its own (converted) amount as noch offen, and the Bankumsatz
        // settles that Posten with the difference as answered.
        e.bezahlt = Some(Bezahlt::NochOffen);
        let r = erfassung::erfassen(ctx, e, None, None, None)
            .await
            .map_err(|e| e.nest("erfassung"))?;
        let id = r.buchung_id.ok_or_else(|| {
            validation(
                "the capture became a Rückfrage, not a Buchung; answer it first",
                "Die Erfassung wurde zur Rückfrage, nicht zur Buchung; beantworte sie zuerst.",
            )
        })?;
        return an_posten(ctx, &l, &u, &[id], differenz, tage).await;
    }
    e.bezahlt = Some(Bezahlt::Bank);
    let id = mit_erfassung(ctx, &u, e, konto).await?;
    if let Some(a) = &anbieter {
        crate::zahlungsdienstleister::refuse_credit_day(ctx, a, u.buchungstag, &[id]).await?;
    }
    Ok(Zugeordnet {
        umsatz_id: u.umsatz_id,
        buchung_id: id,
        posten: vec![],
        difference: None,
    })
}

/// Captures a Beleg (or an Eigenbeleg) with the Konto of the Bankkonto as the way and links it.
async fn mit_erfassung(ctx: &mut Ctx, u: &Bankumsatz, e: Erfassung, konto: String) -> Result<Uuid, Error> {
    let r = erfassung::erfassen(ctx, e, None, None, Some((konto.clone(), Some(u.bankkonto_id))))
        .await
        .map_err(|e| e.nest("erfassung"))?;
    let id = r.buchung_id.ok_or_else(|| {
        validation(
            "the capture became a Rückfrage (a duplicate?), not a Buchung; answer it first",
            "Die Erfassung wurde zur Rückfrage (eine Dublette?), nicht zur Buchung; beantworte sie zuerst.",
        )
    })?;
    let bank: Betrag = sqlx::query_scalar(
        "select coalesce(sum(case when seite = 'soll' then betrag else -betrag end), 0) from buchungszeile where buchung_id = $1 and konto = $2",
    )
    .bind(id)
    .bind(&konto)
    .fetch_one(ctx.db())
    .await?;
    if bank != u.betrag {
        return Err(validation(
            format!("the capture moves {bank} on the bank Konto, the Bankumsatz {}", u.betrag),
            format!("Die Erfassung bewegt {} auf dem Bankkonto, der Bankumsatz {}.", DE.eur(bank), DE.eur(u.betrag)),
        )
        .next("Correct the amounts, or send differenz: kursdifferenz (a Beleg in a foreign currency) or bankgebuehr (a fee of the bank).")
        .next_de("Korrigiere die Beträge, oder wähle als Differenz Kursdifferenz (Beleg in fremder Währung) oder Bankgebühr (Entgelt der Bank)."));
    }
    verknuepfen(ctx, u, id, true).await?;
    Ok(id)
}

/// Whether a bank line goes to or comes from the tax office: its name says Finanzamt or
/// Bundeskasse, or its text names the Mandant's Steuernummer (letters and digits compared).
pub fn tax_office_line(name: Option<&str>, text: &str, steuernummer: &str) -> bool {
    let norm = |s: &str| -> String {
        s.chars()
            .filter(|c| c.is_alphanumeric())
            .flat_map(char::to_lowercase)
            .collect()
    };
    let n = norm(name.unwrap_or_default());
    let st = norm(steuernummer);
    n.contains("finanz") || n.contains("bundeskasse") || (!st.is_empty() && norm(text).contains(&st))
}

pub struct Zuordnen;

impl Command for Zuordnen {
    const NAME: &'static str = "bank_transaction.assign";
    const DESCRIPTION: &'static str = "Match a payment of the bank statement (Zahlung, Bankumsatz) to the invoice it pays, or link it otherwise: Offene Posten (posts the payment Buchung), a payment recorded before (no second Buchung), a transfer between own Bankkonten, or a Beleg not booked yet (captured with the Bankkonto as the way).";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    const BOOKS_BELEGE: bool = true;
    const BATCH: bool = true;
    type Payload = ZuordnenPayload;
    type Output = Zugeordnet;
    /// The unambiguous candidate only, whatever it was when the list was shown.
    async fn batch_check(p: ZuordnenPayload, ctx: &mut Ctx) -> Result<decuma_commands::batch::Checked, Error> {
        if bank_match(ctx, p).await?.proposal_matches {
            return Ok(Default::default());
        }
        Err(decuma_commands::batch::excluded(
            "this is not the only match of the bank transaction",
            "das ist nicht die eindeutige Zuordnung des Bankumsatzes.",
        ))
    }
    async fn handle(p: ZuordnenPayload, ctx: &mut Ctx) -> Result<Zugeordnet, Error> {
        if p.erfassung.is_some() || p.fixkosten_lauf_id.is_some() {
            verborgene_zahlung_pruefen(ctx, p.umsatz_id).await?;
        }
        zuordnen(ctx, p).await
    }
    /// A capture from the bank line: the gross of the Belegdaten it creates.
    fn betrag(p: &ZuordnenPayload) -> Option<Betrag> {
        p.erfassung.as_ref().and_then(erfassung::capture_amount)
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PassendePayload {
    #[serde(default)]
    #[serde(rename = "bank_account_id")]
    pub bankkonto_id: Option<Uuid>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct UmsatzBuchung {
    #[serde(rename = "bank_transaction_id", alias = "umsatz_id")]
    pub umsatz_id: Uuid,
    pub buchung_id: Uuid,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Passende {
    #[serde(rename = "count")]
    pub anzahl: usize,
    #[serde(rename = "assigned")]
    pub zugeordnet: Vec<UmsatzBuchung>,
}

/// The unambiguous candidate (`passt`, at most one per Bankumsatz): what `bank_transaction.assign_matching` links.
fn einziger(k: &[Kandidat]) -> Option<&Kandidat> {
    k.iter().find(|k| k.passt)
}

/// The payload of `bank_transaction.assign` that links the Bankumsatz to the candidate.
fn auftrag(umsatz_id: Uuid, k: &Kandidat) -> ZuordnenPayload {
    ZuordnenPayload {
        umsatz_id,
        posten: k
            .posten_id
            .filter(|_| k.art == "posten" || k.art == "rueckbuchung")
            .map(|x| vec![x]),
        zahlung_buchung_id: k.buchung_id.filter(|_| k.art == "zahlung"),
        umbuchung_umsatz_id: k.umsatz_id,
        erfassung: None,
        fixkosten_lauf_id: k.lauf_id,
        differenz: None,
        customer_paid_on: None,
        receipt_day: None,
        provider_payments: None,
    }
}

/// What the deterministic Abgleich says about a proposed `bank_transaction.assign`.
#[derive(Serialize, schemars::JsonSchema)]
pub struct BankMatch {
    /// The candidates of the Bankumsatz by the rules of the Abgleich (none once it is linked).
    pub candidates: usize,
    /// The unambiguous candidate (what `bank_transaction.assign_matching` links).
    pub single_match: Option<Kandidat>,
    /// The proposal links exactly that candidate, nothing else.
    pub proposal_matches: bool,
}

/// [`BankMatch`] for a proposed `bank_transaction.assign` payload.
pub async fn bank_match(ctx: &mut Ctx, p: ZuordnenPayload) -> Result<BankMatch, Error> {
    betrieb(ctx, None).await?;
    let l = lage(ctx).await?;
    let u = l.umsatz(p.umsatz_id)?;
    // Without "Sieht Lohn" a payroll row is no candidate.
    let verborgen = decuma_mandant::richtlinie::lohn_verborgen(ctx).await?;
    let kandidaten: Vec<Kandidat> = (if l.offen(u) { l.kandidaten(u) } else { vec![] })
        .into_iter()
        .filter(|k| sichtbar(k, &verborgen))
        .collect();
    let single_match = einziger(&kandidaten).cloned();
    let proposal_matches = single_match.as_ref().is_some_and(|k| {
        let a = auftrag(u.umsatz_id, k);
        p.erfassung.is_none()
            && p.differenz.is_none()
            && p.posten.filter(|x| !x.is_empty()) == a.posten
            && p.zahlung_buchung_id == a.zahlung_buchung_id
            && p.umbuchung_umsatz_id == a.umbuchung_umsatz_id
            && p.fixkosten_lauf_id == a.fixkosten_lauf_id
            && (p.customer_paid_on, p.receipt_day, p.provider_payments) == (None, None, None)
    });
    Ok(BankMatch {
        candidates: kandidaten.len(),
        single_match,
        proposal_matches,
    })
}

pub struct PassendeZuordnen;

impl Command for PassendeZuordnen {
    const NAME: &'static str = "bank_transaction.assign_matching";
    const DESCRIPTION: &'static str = "Link every open Bankumsatz marked passt (an unambiguous candidate: its amount to the cent and a second reason, such as the name on a plausible date or the Rechnungsnummer it quotes, matched by no other open line; never the amount alone) to that candidate, in one step.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    const BOOKS_BELEGE: bool = true;
    type Payload = PassendePayload;
    type Output = Passende;
    async fn replayed(out: serde_json::Value, ctx: &mut Ctx) -> Result<serde_json::Value, Error> {
        decuma_mandant::richtlinie::ohne_lohnzeilen(ctx, out).await
    }
    async fn handle(p: PassendePayload, ctx: &mut Ctx) -> Result<Passende, Error> {
        betrieb(ctx, None).await?;
        let mut out = Vec::new();
        // Linking one can leave another with exactly one fitting candidate (api-run M6): repeat
        // until a pass links nothing. Each productive pass closes at least one open Bankumsatz.
        loop {
            let l = lage(ctx).await?;
            let verborgen = decuma_mandant::richtlinie::lohn_verborgen(ctx).await?;
            let mut auftraege = Vec::new();
            for u in l
                .umsaetze
                .iter()
                .filter(|u| p.bankkonto_id.is_none_or(|b| b == u.bankkonto_id) && l.offen(u))
            {
                if let Some(k) = einziger(&l.kandidaten(u))
                    // Payroll only with "Sieht Lohn", as bank_transaction.assign by id.
                    && !verborgen.contains_key(&u.umsatz_id)
                    && sichtbar(k, &verborgen)
                    && !out.iter().any(|x: &UmsatzBuchung| x.umsatz_id == u.umsatz_id)
                {
                    auftraege.push(auftrag(u.umsatz_id, k));
                }
            }
            let vorher = out.len();
            for a in auftraege {
                // The other side of a transfer was linked by its partner already.
                if a.umbuchung_umsatz_id.is_some() {
                    let l2 = lage(ctx).await?;
                    if !l2.offen(l2.umsatz(a.umsatz_id)?) {
                        continue;
                    }
                }
                // A payout of a payment provider whose day the credit does not carry waits for its day.
                if let Some(pr) = crate::zahlungsdienstleister::der_auszahlung(ctx, a.umsatz_id).await? {
                    let credit = l.umsatz(a.umsatz_id)?.buchungstag;
                    use crate::zahlungsdienstleister as zd;
                    let waits = match (&a.posten, a.zahlung_buchung_id) {
                        (Some(ids), _) => zd::payout_day(ctx, &pr, (a.umsatz_id, credit), None, None, ids, false)
                            .await
                            .is_err(),
                        (None, Some(b)) => {
                            let paid = bezahlt_mit(ctx, b).await?;
                            zd::refuse_credit_day(ctx, &pr, credit, &paid).await.is_err()
                        }
                        _ => zd::day_may_matter(ctx, &pr, credit).await?,
                    };
                    if waits {
                        continue;
                    }
                }
                let z = zuordnen(ctx, a).await?;
                out.push(UmsatzBuchung {
                    umsatz_id: z.umsatz_id,
                    buchung_id: z.buchung_id,
                });
            }
            if out.len() == vorher {
                break;
            }
        }
        Ok(Passende {
            anzahl: out.len(),
            zugeordnet: out,
        })
    }
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Geloest {
    #[serde(rename = "bank_transaction_id", alias = "umsatz_id")]
    pub umsatz_id: Uuid,
    pub storno_ids: Vec<Uuid>,
    pub posten: Vec<Uuid>,
}

pub struct Loesen;

impl Command for Loesen {
    const NAME: &'static str = "bank_transaction.unassign";
    const DESCRIPTION: &'static str = "Zuordnung lösen, a Korrektur: every live link of the Bankumsatz ends; a payment Buchung the link posted is reversed by a Storno and its Offene Posten reopen.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = UmsatzId;
    type Output = Geloest;
    async fn handle(p: UmsatzId, ctx: &mut Ctx) -> Result<Geloest, Error> {
        betrieb(ctx, None).await?;
        let l = lage(ctx).await?;
        l.umsatz(p.umsatz_id)?;
        let lebend: Vec<&Zuordnung> = l
            .links
            .iter()
            .filter(|z| z.lebt && z.umsatz_id == p.umsatz_id)
            .collect();
        if lebend.is_empty() {
            return Err(konflikt(
                "this Bankumsatz is linked to nothing",
                "Dieser Bankumsatz ist nichts zugeordnet.",
            )
            .next("Link it first (bank_transaction.assign).")
            .next_de("Ordne ihn zuerst zu."));
        }
        let mut storno_ids = Vec::new();
        let mut posten = Vec::new();
        for z in lebend {
            let storno = if z.eigene_buchung {
                let s = journal::stornieren(ctx, z.buchung_id).await?.storno_id;
                storno_ids.push(s);
                Some(s)
            } else {
                None
            };
            sqlx::query(
                "insert into zuordnung_loesung (mandant_id, zuordnung_id, storno_id, geloest_am) values ($1, $2, $3, $4)",
            )
            .bind(ctx.target.id())
            .bind(z.zuordnung_id)
            .bind(storno)
            .bind(ctx.now)
            .execute(ctx.db())
            .await?;
            posten.extend(z.posten.iter().copied());
        }
        Ok(Geloest {
            umsatz_id: p.umsatz_id,
            storno_ids,
            posten,
        })
    }
}

// ---------- the Rückfrage of a Bankumsatz without candidate ----------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Antwort {
    BelegFolgt,
    KeinBeleg,
    Privat,
    /// A credit refunds an earlier payment without an invoice (`refund_of`).
    RefundOfPayment,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[schemars(rename = "AbgleichKlaerenPayload")]
#[serde(deny_unknown_fields)]
pub struct KlaerenPayload {
    #[serde(rename = "bank_transaction_id", alias = "umsatz_id")]
    pub umsatz_id: Uuid,
    #[serde(rename = "answer")]
    pub antwort: Antwort,
    #[serde(default)]
    #[serde(rename = "category")]
    pub kategorie: Option<String>,
    #[serde(default)]
    pub steuersatz: Option<Betrag>,
    #[serde(default)]
    pub eigenbeleg: Option<EigenbelegEingabe>,
    /// With beleg_folgt on a debit: an own Anzahlung paid before the supplier's Anzahlungsrechnung.
    /// It is booked gross on the Anzahlung Konto of this kind; capturing the Anzahlungsrechnung into
    /// the same Vorgang later moves its tax share to the Vorsteuer.
    #[serde(default)]
    pub prepayment_for: Option<crate::anzahlung::PrepaymentFor>,
    /// With kein_beleg and a Kategorie whose tax the recipient owes (§ 13b UStG): the service was
    /// paid in advance, so the payment decides the period.
    #[serde(default)]
    pub paid_in_advance: bool,
    /// The same: the last day of the service instead; paid by the end of it, the payment decides. With
    /// beleg_folgt and a category: the day of the supply.
    #[serde(default)]
    pub supply_to: Option<NaiveDate>,
    /// With beleg_folgt and a category: where the supplier sits. Only a supplier at home can be waited for.
    #[serde(default)]
    pub supplier_seat: Option<crate::partner::Sitz>,
    /// With supply_to: the first day of the section; the same day says that the service was supplied
    /// on one day, not before the payment of that day.
    #[serde(default)]
    pub supply_from: Option<NaiveDate>,
    /// With refund_of_payment: the bank_transaction_id of the payment that is refunded.
    #[serde(default)]
    pub refund_of: Option<Uuid>,
    /// The same, when that payment was in a foreign currency the statement does not name: the
    /// refunded amount in it.
    #[serde(default)]
    pub refund_in_currency: Option<Betrag>,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "AbgleichGeklaert")]
pub struct Geklaert {
    #[serde(rename = "bank_transaction_id", alias = "umsatz_id")]
    pub umsatz_id: Uuid,
    #[serde(rename = "question_id")]
    pub rueckfrage_id: Uuid,
    pub buchung_id: Option<Uuid>,
    pub beleg_id: Option<Uuid>,
}

pub struct Klaeren;

impl Command for Klaeren {
    const NAME: &'static str = "bank_transaction.clarify";
    const DESCRIPTION: &'static str = "Book a bank payment or fee that has no Beleg (Kontoführung, bank charges), or say its Beleg follows or that it is private: the answer to the question (Rückfrage) of a Bankumsatz without candidate, by bank_transaction_id. kein_beleg: no document exists; the product writes the Eigenbeleg and books the Bankumsatz on the Kategorie given (category.list), no Vorsteuer; where the recipient owes the tax, with paid_in_advance or supply_to. refund_of_payment: a credit refunds an earlier payment without an invoice (refund_of); it reduces the same Kennzahlen in the period of the refund. beleg_folgt: the Beleg is linked later (with prepayment_for on a debit, an own Anzahlung paid before the supplier's Anzahlungsrechnung, booked gross on the Anzahlung Konto until that invoice is captured into the same case; or with category, supplier_seat, supply_to and eigenbeleg, the expense of a supplier at home, booked gross without Vorsteuer now; capturing the invoice into the same case moves its tax to the Vorsteuer in the period of the invoice). privat: a Privateinlage of a natürliche Person.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    const BOOKS_BELEGE: bool = true;
    type Payload = KlaerenPayload;
    type Output = Geklaert;
    async fn handle(p: KlaerenPayload, ctx: &mut Ctx) -> Result<Geklaert, Error> {
        betrieb(ctx, None).await?;
        let l = lage(ctx).await?;
        let u = l.umsatz(p.umsatz_id)?.clone();
        let r: Option<(Uuid, Uuid)> = sqlx::query_as(
            "select r.id, r.vorgang_id from bankumsatz_vorgang bv join rueckfrage r on r.vorgang_id = bv.vorgang_id
             where bv.umsatz_id = $1 and r.art = 'bankumsatz_ohne_beleg' and r.zustand = 'offen'",
        )
        .bind(u.umsatz_id)
        .fetch_optional(ctx.db())
        .await?;
        let (rid, vorgang) = r.ok_or_else(|| {
            konflikt(
                "this Bankumsatz has no open Rückfrage",
                "Dieser Bankumsatz hat keine offene Rückfrage.",
            )
            .next("Link it with bank_transaction.assign.")
            .next_de("Ordne ihn einer Buchung oder einem offenen Posten zu.")
        })?;
        if !l.offen(&u) {
            return Err(voll_zugeordnet());
        }
        verborgene_zahlung_pruefen(ctx, u.umsatz_id).await?;
        let code = match p.antwort {
            Antwort::BelegFolgt => "beleg_folgt",
            Antwort::KeinBeleg => "kein_beleg",
            Antwort::Privat => "privat",
            Antwort::RefundOfPayment => "refund_of_payment",
        };
        sqlx::query("update rueckfrage set zustand = 'beantwortet', antwort = $2, beantwortet_am = $3 where id = $1")
            .bind(rid)
            .bind(code)
            .bind(ctx.now)
            .execute(ctx.db())
            .await?;
        let (konto, _) = l.konto(u.bankkonto_id);
        let eb = || {
            p.eigenbeleg.clone().ok_or_else(|| {
                validation(
                    "an Eigenbeleg needs rationale, empfaenger and zweck",
                    "Ein Eigenbeleg braucht rationale, empfaenger und zweck.",
                )
                .next("Send eigenbeleg with all three fields.")
                .next_de("Schick eigenbeleg mit allen drei Feldern.")
            })
        };
        let buchung_id = match p.antwort {
            Antwort::BelegFolgt => {
                let id = match p.prepayment_for {
                    Some(pf) => Some(crate::anzahlung::vorab_buchen(ctx, &u, &konto, vorgang, pf).await?),
                    None => match &p.kategorie {
                        Some(kategorie) => {
                            let f = crate::anzahlung::Follows {
                                kategorie,
                                seat: p.supplier_seat,
                                supply_to: p.supply_to,
                                eigenbeleg: eb()?,
                            };
                            Some(crate::anzahlung::folgt_buchen(ctx, &u, &konto, vorgang, f).await?)
                        }
                        None => None,
                    },
                };
                // The Vorgang waits for the Beleg, also with the Anzahlung booked.
                eingang::zustand_setzen(ctx, vorgang, "neu").await?;
                id
            }
            Antwort::KeinBeleg => {
                let anbieter = crate::zahlungsdienstleister::der_auszahlung(ctx, u.umsatz_id).await?;
                if let Some(a) = &anbieter {
                    crate::zahlungsdienstleister::refuse_credit_day(ctx, a, u.buchungstag, &[]).await?;
                }
                let kategorie = p.kategorie.clone().ok_or_else(|| {
                    validation("kein_beleg needs a kategorie", "Kein Beleg braucht eine Kategorie.")
                        .next("Choose a Kategorie from category.list.")
                        .next_de("Wähle eine Kategorie aus der Liste.")
                })?;
                let (_, kats) = regeln::kategorien(ctx, u.buchungstag).await?;
                let k = kats.iter().find(|k| k.schluessel == kategorie);
                if k.is_some_and(|k| (k.richtung == "ausgabe") != (u.betrag < Betrag::ZERO)) {
                    return Err(validation(
                        format!(
                            "Kategorie {kategorie} does not fit a {} of the bank",
                            if u.betrag < Betrag::ZERO { "debit" } else { "credit" }
                        ),
                        format!(
                            "Die Kategorie {kategorie} passt nicht zu einer {} der Bank.",
                            if u.betrag < Betrag::ZERO {
                                "Belastung"
                            } else {
                                "Gutschrift"
                            }
                        ),
                    ));
                }
                let before = p
                    .supply_to
                    .map(|to| crate::supply_date::paid_before_supply(p.supply_from, to, u.buchungstag));
                let ku = regeln::status(ctx, u.buchungstag).await?.kleinunternehmer;
                if before == Some(crate::supply_date::PaidBefore::LastDayOpen) && ku {
                    return Err(validation(
                        "paid on the last day of the service: was it a section or supplied on this one day? It decides the period, and you do not deduct the tax you owe",
                        "Am letzten Tag der Leistung bezahlt: War es ein Zeitraum oder eine Leistung an diesem einen Tag? Davon hängt der Zeitraum ab, und du ziehst die geschuldete Steuer nicht ab.",
                    )
                    .next("Give supply_from: the first day of the section, or the same day for a service of one day.")
                    .next_de("Gib auch den ersten Tag an (bei einer Leistung an einem Tag denselben)."));
                }
                let paid_in_advance =
                    p.paid_in_advance || before.is_some_and(|b| b != crate::supply_date::PaidBefore::No);
                if !paid_in_advance && p.supply_to.is_none() {
                    let (_, keys) = regeln::schluessel(ctx, u.buchungstag).await?;
                    let owed = k.into_iter().flat_map(|k| k.steuerschluessel.values()).any(|s| {
                        keys.iter().any(|r| {
                            &r.schluessel == s
                                && r.anzahlung_bei_zahlung
                                && r.richtung == "eingang"
                                && r.steuer_schuldet.as_deref() == Some("empfaenger")
                        })
                    });
                    if owed {
                        return Err(validation(
                            "you owe the tax of this service (§ 13b UStG); without an invoice its period depends on whether it was paid in advance",
                            "Die Steuer für diese Leistung schuldest du (§ 13b UStG); ohne Rechnung hängt der Zeitraum davon ab, ob sie im Voraus bezahlt wurde.",
                        )
                        .next("Confirm paid_in_advance (retry_payload), or give supply_to, the last day of the service.")
                        .next_de("Bestätige, dass im Voraus bezahlt wurde, oder gib den letzten Tag der Leistung an.")
                        .retry(json!({ "paid_in_advance": true })));
                    }
                }
                let e = Erfassung {
                    auf_berichtigung_warten: false,
                    berichtigung_zugang: None,
                    prepayment_for: None,
                    prepayments: None,
                    deducted_on_invoice: None,
                    e_rechnung_weg: None,
                    self_billing_tax: None,
                    input_tax_share: None,
                    not_paid_before: false,
                    beleg_id: None,
                    eigenbeleg: Some(eb()?),
                    vorgang_id: Some(vorgang),
                    betrieb_id: None,
                    belegdaten: BelegdatenEingabe {
                        belegdatum: Some(u.buchungstag),
                        leistungsdatum: p.supply_to.or(Some(u.buchungstag)),
                        zeilen: vec![ZeileErfassung {
                            kategorie: Some(kategorie),
                            brutto: Some(u.betrag.abs()),
                            steuersatz: p.steuersatz,
                            ..Default::default()
                        }],
                        ..Default::default()
                    },
                    erstattung: false,
                    refunded_on: None,
                    bezahlt: Some(Bezahlt::Bank),
                    text: None,
                    geschaeftspartner_id: None,
                    bewirtung: None,
                    gift: None,
                    typical_work_clothing: None,
                    gesellschafter_id: None,
                    erstattet: None,
                    prepaid_period: None,
                    paid_in_advance,
                };
                let id = mit_erfassung(ctx, &u, e, konto).await?;
                if let Some(a) = &anbieter {
                    crate::zahlungsdienstleister::refuse_credit_day(ctx, a, u.buchungstag, &[id]).await?;
                }
                Some(id)
            }
            Antwort::RefundOfPayment => {
                Some(crate::refund::book(ctx, &l, &u, &konto, p.refund_of, p.refund_in_currency).await?)
            }
            Antwort::Privat => {
                let art: String = sqlx::query_scalar("select mandantenart from mandant")
                    .fetch_one(ctx.db())
                    .await?;
                if art != "natuerliche_person" || u.betrag < Betrag::ZERO {
                    return Err(validation(
                        "Decuma books private money only as a Privateinlage of a natürliche Person; for a company, private money in its account is a Forderung against the Gesellschafter or a verdeckte Gewinnausschüttung, depending on the case, and a Privatentnahme is not booked here",
                        "Privates Geld bucht Decuma nur als Privateinlage einer natürlichen Person; bei einer Gesellschaft ist privates Geld auf ihrem Konto je nach Fall eine Forderung gegen den Gesellschafter oder eine verdeckte Gewinnausschüttung, und eine Privatentnahme wird hier nicht gebucht.",
                    )
                    .next("That depends on your case. Decuma does not decide it. Until you book it by hand (buchung.post), the Bankumsatz stays open.")
                    .next_de("Das hängt von deinem Fall ab. Decuma entscheidet das nicht. Bis du es von Hand buchst, bleibt der Bankumsatz offen."));
                }
                let einlage = zahlung::rollen_konto(ctx, u.buchungstag, "privateinlage").await?;
                let z = |k: &str, s| ZeileEingabe {
                    konto: k.into(),
                    seite: s,
                    betrag: u.betrag,
                    steuerschluessel: None,
                    betrag_ist: Default::default(),
                    steuer: None,
                    vorsteuer_abziehbar: None,
                    beleg_id: None,
                    kostenstelle_id: None,
                };
                let g = journal::manuell(
                    ctx,
                    ManuelleBuchung {
                        betrieb_id: None,
                        datum: u.buchungstag,
                        text: "Privateinlage".into(),
                        zeilen: vec![z(&konto, Seite::Soll), z(&einlage, Seite::Haben)],
                        belege: vec![],
                        eigenbeleg: Some(eb()?),
                        leistungsdatum: None,
                        rechnung_erhalten_am: None,
                        vorgang_id: Some(vorgang),
                        nachschuss_beschluss: None,
                    },
                    None,
                )
                .await?;
                verknuepfen(ctx, &u, g.buchung_id, true).await?;
                Some(g.buchung_id)
            }
        };
        let beleg_id = match buchung_id {
            Some(b) => {
                sqlx::query_scalar("select beleg_id from buchung_beleg where buchung_id = $1 limit 1")
                    .bind(b)
                    .fetch_optional(ctx.db())
                    .await?
            }
            None => None,
        };
        Ok(Geklaert {
            umsatz_id: u.umsatz_id,
            rueckfrage_id: rid,
            buchung_id,
            beleg_id,
        })
    }
}

#[cfg(test)]
mod capture_amount {
    /// A Command that captures a Beleg (from a bank line, in the Kassenbuch) counts the capture's gross
    /// in euro against the delegation limit, as `buchung.record` does; another currency or a line
    /// without an amount: not known (the limit counts it as major).
    #[test]
    fn a_capture_counts_its_gross_on_every_route() {
        let erfassung = |currency: &str, rows: serde_json::Value| {
            serde_json::json!({ "eigenbeleg": { "rationale": "x", "empfaenger": "y", "zweck": "z" },
                "belegdaten": { "belegart": "rechnung", "currency": currency, "rows": rows } })
        };
        let rows = serde_json::json!([{ "category": "fremdleistung", "brutto": "357.00" }]);
        let routes = |e: serde_json::Value| {
            let id = decuma_core::Uuid::nil();
            [
                (
                    decuma_commands::entry::<super::Zuordnen>(),
                    serde_json::json!({ "bank_transaction_id": id, "erfassung": e }),
                ),
                (
                    decuma_commands::entry::<crate::kasse::Eintragen>(),
                    serde_json::json!({ "kasse_id": id, "kind": "betriebsausgabe", "date": "2026-06-01", "erfassung": e }),
                ),
            ]
        };
        for (entry, p) in routes(erfassung("EUR", rows.clone())) {
            assert_eq!((entry.betrag)(&p), Some("357.00".parse().unwrap()), "{}", entry.name);
        }
        for (entry, p) in routes(erfassung("USD", rows)) {
            assert_eq!((entry.betrag)(&p), None, "{}", entry.name);
        }
        let without = serde_json::json!([{ "category": "fremdleistung" }]);
        for (entry, p) in routes(erfassung("EUR", without)) {
            assert_eq!((entry.betrag)(&p), None, "{}", entry.name);
        }
    }
}
