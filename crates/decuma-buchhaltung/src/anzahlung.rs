//! Anzahlungsrechnung and Schlussrechnung (#124, ADR 0031 point 3; kb
//! buchfuehrung/skonto-anzahlung-forderungsausfall.md, Beispiel 3 and "Folgen für die Software";
//! § 13 Abs. 1 Nr. 1 Buchst. a Satz 4, § 14 Abs. 5 UStG, Abschnitt 14.8 UStAE).
//!
//! An issued Anzahlungsrechnung posts no Buchung: it is an Offener Posten of its own (art
//! `anzahlung`, posten_id = the Rechnung). Each payment books Erhaltene Anzahlungen and the tax of
//! the share received, dated the receipt (Steuerentstehung bei Vereinnahmung). The Schlussrechnung
//! books the whole supply and, in a second Buchung, deducts what was received on the
//! Anzahlungsrechnungen it names (a `zahlung` of its Posten with weg `verrechnung`), so its period
//! carries only the rest. Sollversteuerung only: under Istversteuerung the kind is refused.

use chrono::NaiveDate;
use decuma_commands::{Ctx, Error};
use decuma_core::{Betrag, Uuid};
use serde::{Deserialize, Serialize};

use crate::erechnung::Abzug;
use crate::journal::{self, Line, Neu, Rolle, Seite};
use crate::rechnung::{Position, Roh};
use crate::{betrieb, regeln, validation};

/// The Konto of the Anzahlungen received, net of the tax, whatever the treatment (kb
/// accounting/konten-je-funktion-skr03-skr04.md, Gruppe Anzahlung: SKR04 3250, SKR03 1710, Passiva
/// C. 3.), from the Kontenrahmen supplement `<kennung>.anzahlungen` (regelwerk/).
pub(crate) const ERHALTENE_ANZAHLUNGEN: &str = "3250";

fn zeile(konto: String, seite: Seite, betrag: Betrag) -> Line {
    Line {
        konto,
        seite,
        betrag,
        steuerschluessel: None,
        steuerschluessel_ab: None,
        rolle: None,
        meldedatum: None,
        bei_zahlung: false,
        leistung_meldedatum: None,
        kostenstelle_id: None,
    }
}

/// A treatment without domestic tax that an Anzahlung may take (kb
/// buchfuehrung/anzahlung-und-schlussrechnung-sonderfaelle.md, Abschnitte 2 and 3, Regel 1):
/// steuerfrei (E), innergemeinschaftliche Lieferung (K), Ausfuhr (G), sonstige Leistung an einen
/// Unternehmer im übrigen Gemeinschaftsgebiet (AE), nicht steuerbar im Drittland (O), Kleinunternehmer.
/// Its receipt is reported in no Kennzahl; the whole amount is with the Schlussrechnung (Abschnitt 13.5
/// Abs. 4 Satz 1 UStAE; Anleitung USt 1 E 2026 zu den Zeilen 19 bis 23, 33 und 35). Not § 13b (the
/// customer owes the tax) and not "keine Angabe".
pub(crate) fn ohne_inlandssteuer(r: &regeln::SchluesselRegel) -> bool {
    r.richtung == "ausgang" && r.satz.is_none() && r.steuer_schuldet.is_none() && r.meldezeitraum != "keine"
}

/// Own taxable turnover at home: its tax arises with the receipt (§ 13 Abs. 1 Nr. 1 Buchst. a Satz 4 UStG).
fn mit_inlandssteuer(r: &regeln::SchluesselRegel) -> bool {
    r.eigene_steuer() && r.anzahlung_bei_zahlung && r.satz.is_some()
}

/// Refuses a position this kind does not take: § 13b (Kennzahl 60: in which period the supplier
/// reports the Anzahlung is open in the sources, kb Abschnitt 3 Regel 6 and Offene Punkte) and any
/// treatment that is neither taxable at home nor one of [`ohne_inlandssteuer`].
pub(crate) async fn pruefen(ctx: &mut Ctx, positionen: &[Position], tag: NaiveDate) -> Result<(), Error> {
    let (_, regeln) = regeln::schluessel(ctx, tag).await?;
    for p in positionen {
        let r = regeln.iter().find(|r| r.schluessel == p.steuerschluessel);
        if r.is_some_and(|r| r.steuer_schuldet.as_deref() == Some("empfaenger")) {
            return Err(validation(
                format!("position {}: no Anzahlungsrechnung for a supply whose tax the customer owes (§ 13b UStG)", p.pos),
                format!(
                    "Position {}: Eine Anzahlungsrechnung über eine Leistung an einen Kunden, der die Steuer schuldet, wird nicht erstellt.",
                    p.pos
                ),
            )
            .next("After the supply, issue one Rechnung over the whole Entgelt with the note that the recipient owes the tax.")
            .next_de("Stelle nach der Leistung eine Rechnung über das ganze Entgelt mit dem Hinweis auf die Steuerschuldnerschaft des Leistungsempfängers."));
        }
        if !r.is_some_and(|r| mit_inlandssteuer(r) || ohne_inlandssteuer(r)) {
            return Err(validation(
                format!(
                    "position {}: an Anzahlungsrechnung does not take this treatment ({})",
                    p.pos, p.steuerschluessel
                ),
                format!(
                    "Position {}: Diese Behandlung nimmt eine Anzahlungsrechnung nicht ({}).",
                    p.pos, p.behandlung
                ),
            )
            .next("Issue a Rechnung after the supply.")
            .next_de("Stelle nach der Leistung eine Rechnung aus."));
        }
    }
    Ok(())
}

/// The lines of a payment of `betrag` on an Anzahlungsrechnung of which `vorher` was paid before:
/// per Steuerschlüssel the share of Entgelt on Erhaltene Anzahlungen and of the tax, both Haben;
/// the share of each rate in proportion to the gross (kb Beispiel 3; a partial payment taxes only
/// what is received, Abschnitt 14.8 Abs. 5 UStAE). Taxable at home: due on `datum`, under
/// Istversteuerung as a line posted at payment (Abschnitt 13.6 Abs. 1 Satz 2 UStAE). Without domestic
/// tax: no Meldedatum, no Kennzahl (kb Abschnitte 2 and 3). A part payment on a mix of both is
/// asked (Abschnitt 13.5 Abs. 3 Satz 3 UStAE names no key for the split). The money line is the
/// caller's.
pub(crate) async fn zahlungszeilen(
    ctx: &mut Ctx,
    positionen: &[Position],
    vorher: Betrag,
    betrag: Betrag,
    datum: NaiveDate,
) -> Result<Vec<Line>, Error> {
    pruefen(ctx, positionen, datum).await?;
    let b = betrieb(ctx, None).await?;
    let plan = journal::plan(ctx, b, datum, false).await?;
    let anzahlungen = plan.konto_der_regel(ERHALTENE_ANZAHLUNGEN)?;
    let status = regeln::status(ctx, datum).await?;
    let ist = status.ist;
    // Issued as a Kleinunternehmer, received under regular taxation (or the reverse): how the
    // Anzahlung is taxed then, Decuma does not compute (kb Abschnitt 2, Regel 5). A place of supply abroad does
    // not depend on the status.
    if positionen.iter().any(|p| {
        !p.steuerschluessel.starts_with("NSTB_")
            && (p.steuerschluessel == "KLEINUNTERNEHMER") != status.kleinunternehmer
    }) {
        return Err(validation(
            "this Anzahlungsrechnung was issued under another Kleinunternehmer status than the one on the day of receipt; how the Anzahlung is taxed Decuma does not compute",
            "Diese Anzahlungsrechnung wurde mit einem anderen Kleinunternehmer-Status ausgestellt, als am Tag der Zahlung gilt; wie die Anzahlung dann zu versteuern ist, berechnet Decuma nicht.",
        )
        .next("Book this payment by hand (buchung.post) after deciding how it is taxed.")
        .next_de("Entscheide, wie die Anzahlung zu versteuern ist, und buche diese Zahlung von Hand."));
    }
    let ab = plan.schluessel_ab;
    let mut gruppen: Vec<(String, Betrag, Betrag)> = vec![];
    for p in positionen {
        match gruppen
            .iter_mut()
            .find(|g| g.0 == p.steuerschluessel && g.2 == p.steuersatz)
        {
            Some(g) => g.1 += p.netto,
            None => gruppen.push((p.steuerschluessel.clone(), p.netto, p.steuersatz)),
        }
    }
    let gruppen: Vec<(String, Betrag, Betrag, bool)> = gruppen
        .into_iter()
        .map(|(k, n, s)| {
            let mit = plan.regel(&k).is_ok_and(mit_inlandssteuer);
            (
                k,
                n,
                if mit {
                    regeln::steuer_aus_netto(n, s)
                } else {
                    Betrag::ZERO
                },
                mit,
            )
        })
        .collect();
    let brutto: Betrag = gruppen.iter().map(|g| g.1 + g.2).sum();
    if gruppen.iter().any(|g| g.3) && gruppen.iter().any(|g| !g.3) && (vorher + betrag != brutto || !vorher.is_zero()) {
        return Err(validation(
            "a part payment on an Anzahlungsrechnung with positions with and without domestic tax: which positions it pays is not settled by Decuma",
            "Eine Teilzahlung auf eine Anzahlungsrechnung mit Positionen mit und ohne inländische Steuer: Auf welche Positionen sie entfällt, legt Decuma nicht fest.",
        )
        .next("Ask the customer which positions the payment is for; issue one Anzahlungsrechnung per treatment, or book this payment by hand (buchung.post).")
        .next_de("Kläre mit dem Kunden, auf welche Positionen die Zahlung entfällt; stelle je Behandlung eine eigene Anzahlungsrechnung aus, oder buche diese Zahlung von Hand."));
    }
    let mut out = vec![];
    for (key, netto, steuer, mit) in gruppen {
        let anteil = |x: Betrag| {
            crate::zahlung::faellig(x, vorher + betrag, brutto) - crate::zahlung::faellig(x, vorher, brutto)
        };
        let (ba, st) = if mit {
            (
                crate::zahlung::faellig_basis(netto, steuer, vorher + betrag, brutto)
                    - crate::zahlung::faellig_basis(netto, steuer, vorher, brutto),
                anteil(steuer),
            )
        } else {
            (anteil(netto), Betrag::ZERO)
        };
        let mut zeilen = vec![(anzahlungen.clone(), ba, Rolle::Basis)];
        if mit {
            let konto_steuer = plan
                .regel(&key)?
                .konto_steuer
                .clone()
                .ok_or_else(|| crate::internal(format!("{key} without a tax Konto")))?;
            zeilen.push((plan.konto_der_regel(&konto_steuer)?, st, Rolle::Steuer));
        }
        for (konto, wert, rolle) in zeilen {
            if wert.is_zero() {
                continue;
            }
            out.push(Line {
                steuerschluessel: Some(key.clone()),
                steuerschluessel_ab: Some(ab),
                rolle: Some(rolle),
                meldedatum: mit.then_some(datum),
                bei_zahlung: mit && ist,
                leistung_meldedatum: (mit && ist).then_some(datum),
                ..zeile(konto, Seite::Haben, wert)
            });
        }
    }
    Ok(out)
}

/// What was received on an Anzahlungsrechnung up to `bis`, per Steuerschlüssel, version, role,
/// Konto and whether it was reported at receipt (Haben minus Soll of the keyed lines of its payment
/// Buchungen not reversed), and the day of the last receipt.
type Erhalten = (String, Option<NaiveDate>, String, String, bool, Betrag);

pub(crate) async fn erhalten(
    ctx: &mut Ctx,
    anzahlung: Uuid,
    bis: NaiveDate,
) -> Result<(Vec<Erhalten>, Option<NaiveDate>), Error> {
    const OHNE_STORNO: &str = "z.posten_id = $1 and z.art = 'anzahlung' and z.datum <= $2
        and not exists (select 1 from buchung s where s.storno_von = z.buchung_id)";
    let zeilen: Vec<Erhalten> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "select l.steuerschluessel, l.steuerschluessel_ab, l.rolle, l.konto, l.meldedatum is not null,
           sum(case when l.seite = 'haben' then l.betrag else -l.betrag end)
         from zahlung z join buchungszeile l on l.buchung_id = z.buchung_id
         where {OHNE_STORNO} and l.steuerschluessel is not null and l.rolle in ('basis', 'steuer')
         group by 1, 2, 3, 4, 5 order by 1, 3"
    )))
    .bind(anzahlung)
    .bind(bis)
    .fetch_all(ctx.db())
    .await?;
    let zuletzt: Option<NaiveDate> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "select max(z.datum) from zahlung z where {OHNE_STORNO}"
    )))
    .bind(anzahlung)
    .bind(bis)
    .fetch_one(ctx.db())
    .await?;
    Ok((zeilen.into_iter().filter(|z| !z.5.is_zero()).collect(), zuletzt))
}

/// What a Schlussrechnung says about the Anzahlungsrechnungen it names, as of `bis`.
#[derive(Clone, Debug, Default)]
pub(crate) struct Angaben {
    /// Those on which something was received before the supply (an unpaid one is not deducted:
    /// § 14 Abs. 5 Satz 2 UStG, op-anzahlung-002).
    pub deductions: Vec<Abzug>,
    /// BG-3 of each named one: number and date.
    pub preceding: Vec<(String, NaiveDate)>,
    /// BT-22 for each named one on which less than requested was received: settled by this
    /// Rechnung (kb anzahlung-und-schlussrechnung-sonderfaelle.md, Abschnitt 4, Regel 1).
    pub notes: Vec<String>,
}

pub(crate) async fn angaben(ctx: &mut Ctx, r: &Roh, bis: NaiveDate) -> Result<Angaben, Error> {
    let mut out = Angaben::default();
    for id in &r.anzahlungen {
        let a = crate::rechnung::roh(ctx, *id).await?;
        let (Some(nummer), Some(datum)) = (a.nummer.clone(), a.rechnungsdatum) else {
            continue;
        };
        out.preceding.push((nummer.clone(), datum));
        let (zeilen, zuletzt) = erhalten(ctx, *id, bis).await?;
        let summe = |rolle: &str| zeilen.iter().filter(|z| z.2 == rolle).map(|z| z.5).sum::<Betrag>();
        let (net, tax) = (summe("basis"), summe("steuer"));
        let angefordert = crate::rechnung::summen(&a.positionen).brutto;
        let d = datum.format("%d.%m.%Y");
        if zuletzt.is_none() {
            out.notes.push(format!(
                "Auf die Anzahlungsrechnung {nummer} vom {d} wurde vor der Leistung nichts gezahlt; sie ist durch diese Rechnung erledigt."
            ));
        } else if net + tax < angefordert {
            out.notes.push(format!(
                "Auf die Anzahlungsrechnung {nummer} vom {d} wurden vor der Leistung nur {} EUR von {} EUR gezahlt; sie ist durch diese Rechnung erledigt.",
                crate::rechnung::betrag_text(net + tax),
                crate::rechnung::betrag_text(angefordert)
            ));
        }
        if let Some(am) = zuletzt {
            out.deductions.push(Abzug {
                number: nummer,
                issued_on: datum,
                received_until: am,
                net,
                tax,
            });
        }
    }
    Ok(out)
}

/// The issued Anzahlungsrechnungen of a Kunde not settled by an issued Schlussrechnung, with what
/// was received on each: (id, number, received).
pub(crate) async fn offene_des_kunden(
    ctx: &mut Ctx,
    kunde: Uuid,
    ausser: Uuid,
) -> Result<Vec<(Uuid, String, Betrag)>, Error> {
    let rows: Vec<(Uuid, String, Betrag)> = sqlx::query_as(
        "select a.id, a.nummer, coalesce((select sum(z.betrag) from zahlung z where z.posten_id = a.id and z.art = 'anzahlung'
             and not exists (select 1 from buchung s where s.storno_von = z.buchung_id)), 0)
         from rechnung a
         where a.art = 'anzahlung' and a.kunde_id = $1 and a.nummer is not null
           and not exists (select 1 from rechnung s where s.storno_von = a.id and s.nummer is not null)
           and not exists (select 1 from rechnung s where s.art = 'schluss' and s.id <> $2 and s.nummer is not null
             and a.id = any(s.anzahlungen)
             and not exists (select 1 from rechnung x where x.storno_von = s.id and x.nummer is not null))
         order by a.nummer",
    )
    .bind(kunde)
    .bind(ausser)
    .fetch_all(ctx.db())
    .await?;
    Ok(rows)
}

/// The numbers of the Anzahlungsrechnungen of a Kunde with something received and not settled by
/// a Schlussrechnung (op-anzahlung-005).
pub(crate) async fn erhaltene_des_kunden(ctx: &mut Ctx, kunde: Uuid, ausser: Uuid) -> Result<Vec<String>, Error> {
    Ok(offene_des_kunden(ctx, kunde, ausser)
        .await?
        .into_iter()
        .filter(|o| o.2 > Betrag::ZERO)
        .map(|o| o.1)
        .collect())
}

/// The checks of a Schlussrechnung before it is issued (§ 14 Abs. 5 Satz 2 UStG; Abschnitt 14.8
/// Abs. 7 and 10 UStAE; kb "Folgen für die Software"): it names only open Anzahlungsrechnungen of
/// its Kunde; it leaves out none on which something was received when it names none
/// (op-anzahlung-005, otherwise § 14c Abs. 1 UStG); a receipt after the supply is no Anzahlung of
/// it; per Steuerschlüssel the deduction stays within the Schlussrechnung.
pub(crate) async fn schluss_pruefen(ctx: &mut Ctx, r: &Roh, leistung: NaiveDate, bis: NaiveDate) -> Result<(), Error> {
    let offen = offene_des_kunden(ctx, r.kunde_id, r.id).await?;
    for id in &r.anzahlungen {
        if !offen.iter().any(|o| o.0 == *id) {
            return Err(validation(
                "a Schlussrechnung names only issued Anzahlungsrechnungen of its Kunde that no other Schlussrechnung settled",
                "Eine Schlussrechnung nennt nur ausgestellte Anzahlungsrechnungen ihres Kunden, die keine andere Schlussrechnung abgerechnet hat.",
            )
            .next("Choose the Anzahlungsrechnungen again.")
            .next_de("Anzahlungsrechnungen neu auswählen"));
        }
    }
    let fehlend: Vec<&str> = offen
        .iter()
        .filter(|o| o.2 > Betrag::ZERO && r.anzahlungen.is_empty())
        .map(|o| o.1.as_str())
        .collect();
    if !fehlend.is_empty() {
        let l = fehlend.join(", ");
        return Err(validation(
            format!("Anzahlungen were received on {l}; a Schlussrechnung deducts them with their tax (§ 14 Abs. 5 Satz 2 UStG), otherwise their tax is owed twice"),
            format!("Auf {l} sind Anzahlungen eingegangen; eine Schlussrechnung zieht sie mit ihrer Steuer ab (§ 14 Abs. 5 Satz 2 UStG), sonst wird deren Steuer zusätzlich geschuldet."),
        )
        .next(format!("Name the Anzahlungsrechnungen of this order ({l}) in the Schlussrechnung, or issue a Rechnung if it is another order."))
        .next_de(format!("Nenne die Anzahlungsrechnungen dieses Auftrags ({l}) in der Schlussrechnung, oder stelle eine Rechnung aus, wenn es ein anderer Auftrag ist.")));
    }
    let mut je_schluessel: Vec<(String, Betrag, Betrag)> = vec![];
    for id in &r.anzahlungen {
        let (zeilen, zuletzt) = erhalten(ctx, *id, bis).await?;
        if zuletzt.is_some_and(|z| z > leistung) {
            return Err(validation(
                "a payment on a named Anzahlungsrechnung arrived after the supply; it is no Anzahlung of this Schlussrechnung",
                "Eine Zahlung auf eine genannte Anzahlungsrechnung ging nach der Leistung ein; sie ist keine Anzahlung dieser Schlussrechnung.",
            )
            .next("Reverse that payment and record it on the Schlussrechnung once issued.")
            .next_de("Diese Zahlung zurückbuchen und nach dem Ausstellen auf die Schlussrechnung buchen"));
        }
        // The treatment of the Anzahlung is the Schlussrechnung's (kb Abschnitt 3, Regel 4; for the
        // Kleinunternehmer Abschnitt 2, Regel 5: the limit passed or a year of regular taxation).
        if let Some((key, ..)) = zeilen
            .iter()
            .find(|z| !r.positionen.iter().any(|p| p.steuerschluessel == z.0))
        {
            let am = zuletzt.map(|d| crate::DE.tag(d)).unwrap_or_default();
            let monat = zuletzt.map(|d| d.format("%m/%Y").to_string()).unwrap_or_default();
            let ku = key == "KLEINUNTERNEHMER";
            return Err(validation(
                format!("the Anzahlung received on {am} was booked with {key}, the Schlussrechnung has another treatment; Decuma does not decide how the Anzahlung is corrected"),
                if ku {
                    format!("Die Anzahlung vom {am} ging als Kleinunternehmer ein, die Schlussrechnung ist regelbesteuert (Grenze überschritten oder ein Jahr mit Regelbesteuerung). Sie wird nicht erstellt, bis du entschieden hast, wie die Anzahlung zu versteuern ist.")
                } else {
                    format!("Die Anzahlung vom {am} wurde mit einer anderen Behandlung gebucht als die Schlussrechnung. Sie wird nicht erstellt, bis du entschieden hast, ob die Anzahlung im Zeitraum {monat} anders zu versteuern war; dann wird die Voranmeldung dieses Zeitraums berichtigt.")
                },
            )
            .next("Decide how the Anzahlung is taxed, correct its Buchung in the period of its receipt (buchung.storno and book it anew), then issue the Schlussrechnung.")
            .next_de("Entscheide, wie die Anzahlung zu versteuern ist, berichtige ihre Buchung im Zeitraum der Vereinnahmung und stelle dann die Schlussrechnung aus."));
        }
        for (key, _, rolle, _, _, wert) in zeilen {
            let i = match je_schluessel.iter().position(|x| x.0 == key) {
                Some(i) => i,
                None => {
                    je_schluessel.push((key.clone(), Betrag::ZERO, Betrag::ZERO));
                    je_schluessel.len() - 1
                }
            };
            if rolle == "basis" {
                je_schluessel[i].1 += wert;
            } else {
                je_schluessel[i].2 += wert;
            }
        }
    }
    for (key, netto, steuer) in je_schluessel {
        let gesamt: Betrag = r
            .positionen
            .iter()
            .filter(|p| p.steuerschluessel == key)
            .map(|p| p.netto)
            .sum();
        let satz = r
            .positionen
            .iter()
            .find(|p| p.steuerschluessel == key)
            .map(|p| p.steuersatz);
        let gesamt_steuer = satz.map_or(Betrag::ZERO, |s| regeln::steuer_aus_netto(gesamt, s));
        if netto > gesamt || steuer > gesamt_steuer {
            return Err(validation(
                format!("the Anzahlungen received ({netto} plus {steuer} tax at {key}) exceed the Schlussrechnung"),
                format!(
                    "Die erhaltenen Anzahlungen ({} zuzüglich {} Umsatzsteuer) übersteigen die Schlussrechnung.",
                    crate::DE.eur(netto),
                    crate::DE.eur(steuer)
                ),
            )
            .next(
                "Check the positions of the Schlussrechnung: it shows the whole supply, the Anzahlungen are deducted.",
            )
            .next_de(
                "Positionen der Schlussrechnung prüfen: Sie zeigt die ganze Leistung, die Anzahlungen werden abgezogen",
            ));
        }
    }
    Ok(())
}

/// The Verrechnung of a Schlussrechnung (kb Beispiel 3, Buchung of 31.05.2027): Erhaltene
/// Anzahlungen and the tax received, Soll and keyed on the day of the supply, against Forderungen;
/// recorded as a `zahlung` of its Posten with weg `verrechnung`. Nothing received: no Buchung.
pub(crate) async fn verrechnen(
    ctx: &mut Ctx,
    r: &Roh,
    posten: Uuid,
    beleg: Uuid,
    datum: NaiveDate,
    leistung: NaiveDate,
    nummer: &str,
) -> Result<(), Error> {
    let b = betrieb(ctx, None).await?;
    let plan = journal::plan(ctx, b, datum, true).await?;
    // Under Istversteuerung the Schlussrechnung's tax stands on „Umsatzsteuer nicht fällig“; the
    // Verrechnung lowers that Konto by the tax of the Anzahlung, already reported at receipt, and
    // reports nothing (kb anzahlung-und-schlussrechnung-sonderfaelle.md, Abschnitt 1, Regel 3 and 4).
    let ist = regeln::status(ctx, leistung).await?.ist;
    let paare = journal::nicht_faellig(&plan);
    let mut zeilen = vec![];
    for id in &r.anzahlungen {
        let (erhalten, _) = erhalten(ctx, *id, datum).await?;
        for (key, ab, rolle, mut konto, gemeldet, wert) in erhalten {
            let steuer = rolle != "basis";
            if steuer
                && ist
                && let Some((nf, _)) = paare.iter().find(|(_, u)| **u == konto)
            {
                konto = nf.clone();
            }
            zeilen.push(Line {
                steuerschluessel: Some(key),
                steuerschluessel_ab: ab,
                rolle: Some(if steuer { Rolle::Steuer } else { Rolle::Basis }),
                // Reported at receipt: taken off in the period of the supply (Soll); without domestic
                // tax nothing was reported and the Schlussrechnung carries the whole amount.
                meldedatum: (gemeldet && !ist).then_some(leistung),
                leistung_meldedatum: (gemeldet && ist && steuer).then_some(leistung),
                ..zeile(konto, Seite::Soll, wert)
            });
        }
    }
    let summe: Betrag = zeilen.iter().map(|z| z.betrag).sum();
    if summe.is_zero() {
        return Ok(());
    }
    let forderungen = plan.konto_der_rolle("forderungen")?;
    zeilen.push(zeile(forderungen.clone(), Seite::Haben, summe));
    let (buchung, _) = journal::buchen(
        ctx,
        &plan,
        Neu {
            betrieb: b,
            datum,
            text: format!("Verrechnung der Anzahlungen mit Schlussrechnung {nummer}"),
            zeilen,
            belege: vec![beleg],
            vorgang: None,
            storno_von: None,
            korrektur_von: None,
            erfassung: None,
        },
    )
    .await?;
    sqlx::query(
        "insert into zahlung (mandant_id, id, buchung_id, posten_id, art, betrag, datum, weg, konto, bankkonto_id, angelegt_am)
         values ($1, $2, $3, $4, 'forderung', $5, $6, 'verrechnung', $7, null, $8)",
    )
    .bind(ctx.target.id())
    .bind(Uuid::new_v4())
    .bind(buchung)
    .bind(posten)
    .bind(summe)
    .bind(datum)
    .bind(&forderungen)
    .bind(ctx.now)
    .execute(ctx.db())
    .await?;
    Ok(())
}

/// The Verrechnung Buchungen of a Schlussrechnung's Posten, not reversed (a Storno of the
/// Schlussrechnung reverses them too).
pub(crate) async fn verrechnungen(ctx: &mut Ctx, posten: Uuid) -> Result<Vec<Uuid>, Error> {
    Ok(sqlx::query_scalar(
        "select z.buchung_id from zahlung z where z.posten_id = $1 and z.weg = 'verrechnung'
           and not exists (select 1 from buchung s where s.storno_von = z.buchung_id)",
    )
    .bind(posten)
    .fetch_all(ctx.db())
    .await?)
}

// ---------- incoming: own Anzahlungen to a supplier (kb Abschnitt 5) ----------

/// The Rückfrage of a supplier's invoice while own Anzahlungen to the supplier are open: does one
/// belong to it (kb Abschnitt 5, Regel 4)?
pub(crate) const ZUGEHOERIG: &str = "anzahlung_zugehoerig";

// Internal: kb accounting/konten-je-funktion-skr03-skr04.md, Lesehilfe "Anzahlung, welches Konto"
/// What a supplier's Anzahlungsrechnung bills in advance; it decides the Konto the Anzahlung stands
/// on until the supply: never the expense Konto of the Kategorie.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PrepaymentFor {
    /// Waren, Roh-, Hilfs- und Betriebsstoffe (Vorräte, B.I.4).
    Goods,
    /// An immaterial asset of the Anlagevermögen, for example bought software (A.I.4).
    IntangibleAsset,
    /// Sachanlagen (A.II.4) by kind.
    Land,
    Building,
    Machinery,
    Equipment,
    /// A sonstige Leistung that becomes an expense on its supply (B.II.4).
    Service,
}

impl PrepaymentFor {
    /// The Konto in SKR04 (supplement `skr04.anzahlungen`; SKR03 through its `skr04`).
    pub fn skr04(self) -> &'static str {
        match self {
            PrepaymentFor::Goods => "1180",
            PrepaymentFor::IntangibleAsset => "0170",
            PrepaymentFor::Land => "0705",
            PrepaymentFor::Building => "0720",
            PrepaymentFor::Machinery => "0780",
            PrepaymentFor::Equipment => "0795",
            PrepaymentFor::Service => "1300",
        }
    }
}

/// An own Anzahlung to a supplier: the Buchung of its Anzahlungsrechnung, number, the Konto it
/// stands on, its net amount and the Vorsteuer per Steuerschlüssel, and what is still unpaid.
#[derive(Clone, Debug)]
pub(crate) struct Geleistet {
    pub buchung_id: Uuid,
    pub nummer: String,
    pub konto: String,
    pub netto: Betrag,
    pub vorsteuer: Vec<(String, Betrag)>,
    pub offen: Betrag,
}

impl Geleistet {
    pub fn brutto(&self) -> Betrag {
        self.netto + self.vorsteuer.iter().map(|v| v.1).sum::<Betrag>()
    }
}

/// Konto, Seite, Betrag, Rolle, Steuerschlüssel of a Buchungszeile.
type LineRow = (String, String, Betrag, Option<String>, Option<String>);

/// The own Anzahlungen to a supplier (same issuer name or Geschäftspartner) that no supplier's
/// Endrechnung has settled yet.
pub(crate) async fn geleistete(
    ctx: &mut Ctx,
    aussteller: Option<&str>,
    partner: Option<Uuid>,
    ausser: Option<Uuid>,
) -> Result<Vec<Geleistet>, Error> {
    let rows: Vec<(Uuid, Option<String>, NaiveDate)> = sqlx::query_as(
        "select b.id, b.erfassung->'belegdaten'->>'rechnungsnummer', b.datum from buchung b
         where jsonb_typeof(b.erfassung->'prepayment_for') = 'string'
           and b.storno_von is null and not exists (select 1 from buchung s where s.storno_von = b.id)
           and ((lower(trim(coalesce(b.erfassung->'belegdaten'->>'issuer', b.erfassung->'belegdaten'->>'aussteller'))) = lower(trim($1)) and trim($1) <> '')
                or b.erfassung->>'geschaeftspartner_id' = $2::text)
           and ($3::uuid is null or b.id <> $3)
           and not exists (select 1 from buchung x where x.erfassung->'prepayments' ? b.id::text
             and x.storno_von is null and not exists (select 1 from buchung s2 where s2.storno_von = x.id)
             and ($3::uuid is null or x.id <> $3))
         order by b.datum, b.nummer",
    )
    .bind(aussteller.unwrap_or_default())
    .bind(partner)
    .bind(ausser)
    .fetch_all(ctx.db())
    .await?;
    let mut out = vec![];
    for (id, nummer, datum) in rows {
        let zeilen: Vec<LineRow> = sqlx::query_as(
            "select konto, seite, betrag, rolle, steuerschluessel from buchungszeile where buchung_id = $1 order by pos",
        )
        .bind(id)
        .fetch_all(ctx.db())
        .await?;
        let konto = zeilen
            .iter()
            .find(|z| z.3.as_deref() == Some("basis") && z.1 == "soll")
            .map(|z| z.0.clone())
            .unwrap_or_default();
        let netto = zeilen
            .iter()
            .filter(|z| z.3.as_deref() == Some("basis") && z.1 == "soll")
            .map(|z| z.2)
            .sum();
        let mut vorsteuer: Vec<(String, Betrag)> = vec![];
        for z in zeilen
            .iter()
            .filter(|z| z.3.as_deref() == Some("vorsteuer") && z.1 == "soll")
        {
            let k = z.4.clone().unwrap_or_default();
            match vorsteuer.iter_mut().find(|v| v.0 == k) {
                Some(v) => v.1 += z.2,
                None => vorsteuer.push((k, z.2)),
            }
        }
        let offen = crate::zahlung::alle(ctx, ctx.heute().max(datum), Some(id))
            .await?
            .into_iter()
            .find(|p| p.posten_id == id)
            .map_or(Betrag::ZERO, |p| p.rest);
        out.push(Geleistet {
            buchung_id: id,
            nummer: nummer.unwrap_or_else(|| datum.format("%d.%m.%Y").to_string()),
            konto,
            netto,
            vorsteuer,
            offen,
        });
    }
    Ok(out)
}

/// An own Anzahlung paid before the supplier's Anzahlungsrechnung (kb anzahlung-und-
/// schlussrechnung-sonderfaelle.md, Abschnitt 5, Regel 1; catalog op-anzahlung-007): the debit is
/// booked gross on the Anzahlung Konto of `kind`, no Vorsteuer until the invoice is there. Marked in
/// `erfassung` so the capture of the invoice into the same Vorgang finds it ([`vorab`]).
pub(crate) async fn vorab_buchen(
    ctx: &mut Ctx,
    u: &crate::bank::Bankumsatz,
    bank: &str,
    vorgang: Uuid,
    kind: PrepaymentFor,
) -> Result<Uuid, Error> {
    if u.betrag >= Betrag::ZERO {
        return Err(validation(
            "prepayment_for is an own Anzahlung to a supplier: only a debit of the bank",
            "Eine eigene Anzahlung an einen Lieferanten ist nur eine Belastung der Bank.",
        ));
    }
    let b = betrieb(ctx, None).await?;
    let plan = journal::plan(ctx, b, u.buchungstag, true).await?;
    let konto = plan.konto_der_regel(kind.skr04())?;
    let betrag = -u.betrag;
    let (id, _) = journal::buchen(
        ctx,
        &plan,
        Neu {
            betrieb: b,
            datum: u.buchungstag,
            text: format!("Anzahlung {}, Rechnung folgt", u.name.clone().unwrap_or_default())
                .trim_end()
                .to_string(),
            zeilen: vec![
                zeile(konto, Seite::Soll, betrag),
                zeile(bank.into(), Seite::Haben, betrag),
            ],
            belege: vec![u.beleg_id],
            vorgang: Some(vorgang),
            storno_von: None,
            korrektur_von: None,
            erfassung: Some(serde_json::json!({ "prepayment_gross": kind })),
        },
    )
    .await?;
    crate::abgleich::verknuepfen(ctx, u, id, true).await?;
    Ok(id)
}

/// An expense paid at home whose invoice is still to come (kb buchfuehrung/belegfunktion-und-
/// aufbewahrung.md, "Ausgabe bezahlt, Rechnung folgt"; § 15 Abs. 1 Satz 1 Nr. 1 Satz 2 UStG; catalog
/// re-eingang-034): booked gross on the Konto of its Kategorie, no Vorsteuer, on an Eigenbeleg.
/// Capturing the invoice into the same Vorgang takes the gross off again ([`vorab`]).
pub(crate) const INVOICE_FOLLOWS: &str = "invoice_follows";

/// The facts of "invoice to follow" the person gives with the answer.
pub(crate) struct Follows<'a> {
    pub kategorie: &'a str,
    pub seat: Option<crate::partner::Sitz>,
    pub supply_to: Option<NaiveDate>,
    pub eigenbeleg: crate::journal::EigenbelegEingabe,
}

/// Why "invoice to follow" is not possible, or None: not where the recipient owes the tax (§ 13b UStG)
/// or for an innergemeinschaftlicher Erwerb, whose tax arises without an invoice; not for a supply that
/// is not made yet (an Anzahlung). `owed`: the Kategorie has no treatment but tax the recipient owes.
pub fn follows_refusal(
    seat: crate::partner::Sitz,
    owed: bool,
    supply_to: NaiveDate,
    paid: NaiveDate,
) -> Option<&'static str> {
    if seat != crate::partner::Sitz::Inland || owed {
        Some("recipient_owes")
    } else if supply_to > paid {
        Some("prepayment")
    } else {
        None
    }
}

pub(crate) async fn folgt_buchen(
    ctx: &mut Ctx,
    u: &crate::bank::Bankumsatz,
    bank: &str,
    vorgang: Uuid,
    f: Follows<'_>,
) -> Result<Uuid, Error> {
    let (_, kats) = regeln::kategorien(ctx, u.buchungstag).await?;
    let k = kats
        .iter()
        .find(|k| k.schluessel == f.kategorie && k.richtung == "ausgabe" && u.betrag < Betrag::ZERO)
        .ok_or_else(|| {
            validation(
                "beleg_folgt with a category books a debit of the bank on a category of expenses",
                "„Rechnung folgt“ mit Kategorie bucht eine Belastung der Bank auf eine Kategorie für Ausgaben.",
            )
            .next("Choose a Kategorie of expenses from category.list, or leave category out.")
            .next_de("Wähle eine Ausgabenkategorie, oder lass die Kategorie weg.")
        })?;
    let seat = f.seat.ok_or_else(|| {
        validation(
            "where the supplier sits decides whether the invoice can be waited for",
            "Wo der Lieferant sitzt, entscheidet, ob auf die Rechnung gewartet werden kann.",
        )
        .next("Give supplier_seat: inland, eu or drittland.")
        .next_de("Gib den Sitz des Lieferanten an: Inland, EU oder Drittland.")
    })?;
    let supply_to = f.supply_to.ok_or_else(|| {
        validation(
            "the day of the supply is missing: before it, the payment is an Anzahlung",
            "Der Tag der Leistung fehlt: Davor ist die Zahlung eine Anzahlung.",
        )
        .next("Give supply_to, the day (or last day) of the supply; if it was made when you paid, confirm the day of the payment (retry_payload).")
        .next_de("Gib den Tag der Leistung an; wurde sie bei der Zahlung erbracht, bestätige den Zahlungstag.")
        .retry(serde_json::json!({ "supply_to": u.buchungstag }))
    })?;
    let b = betrieb(ctx, None).await?;
    let plan = journal::plan(ctx, b, u.buchungstag, true).await?;
    let owed = k.steuerschluessel.values().all(|s| {
        plan.regel(s)
            .is_ok_and(|r| r.richtung == "eingang" && r.steuer_schuldet.as_deref() == Some("empfaenger"))
    });
    match follows_refusal(seat, owed, supply_to, u.buchungstag) {
        Some("prepayment") => {
            return Err(validation(
                "paid before the supply: that is an Anzahlung, not an expense yet",
                "Vor der Leistung bezahlt: Das ist eine Anzahlung, noch keine Ausgabe.",
            )
            .next("Whether the supply was made by the day of the payment decides. Made by then: answer beleg_folgt with category and supply_to that day (the expense gross now, the Vorsteuer once the invoice is there). Made later: answer beleg_folgt with prepayment_for (goods, service or an asset) instead of category (an Anzahlung, no expense yet). Not known: answer beleg_folgt without category; the Bankumsatz waits for the Beleg.")
            .next_de("Entscheidend ist, ob die Leistung bis zum Zahlungstag erbracht war. Ja: Antworte „Beleg folgt“ (beleg_folgt) mit der Kategorie und dem Zahlungstag als Leistungstag (supply_to): Ausgabe brutto jetzt, Vorsteuer mit der Rechnung. Später: Antworte „Beleg folgt“ mit der Art der Anzahlung (prepayment_for) statt der Kategorie: eine Anzahlung, noch keine Ausgabe. Unbekannt: Antworte „Beleg folgt“ ohne Kategorie; der Bankumsatz wartet auf den Beleg."));
        }
        Some(_) => {
            return Err(validation(
                "you owe the tax on this purchase; it arises without an invoice and cannot wait for it",
                "Die Steuer auf diesen Einkauf schuldest du selbst; sie entsteht auch ohne Rechnung und kann nicht auf sie warten.",
            )
            .next("Answer kein_beleg with the Kategorie of a purchase from abroad and paid_in_advance or supply_to; correct it when the invoice is there.")
            .next_de("Antworte „Kein Beleg“ mit der Kategorie für einen Einkauf aus dem Ausland und dem Leistungstag; korrigiere es, sobald die Rechnung da ist."));
        }
        None => {}
    }
    // A Kategorie whose deduction the Beleg decides (Bewirtung, gifts, cars) waits for the invoice.
    if matches!(f.kategorie, "bewirtung" | "geschenk" | "kleidung") || !k.rueckfrage_einziger_satz.is_empty() {
        return Err(validation(
            "what of this Kategorie is deductible is decided by its Beleg",
            "Was in dieser Kategorie abziehbar ist, entscheidet ihr Beleg.",
        )
        .next("Answer beleg_folgt without category: the Bankumsatz waits for the Beleg.")
        .next_de("Antworte „Beleg folgt“ ohne Kategorie: Der Bankumsatz wartet auf den Beleg."));
    }
    let betrag = -u.betrag;
    let a = journal::ableiten(
        &plan,
        &journal::Basis {
            konto: plan.konto_der_regel(&k.konto)?,
            seite: Seite::Soll,
            betrag,
            ist_brutto: true,
            steuer: None,
            schluessel: "VST_KEINE".into(),
            vorsteuer_abziehbar: false,
            kostenstelle_id: None,
        },
        &regeln::Tage {
            leistung: Some(supply_to),
            ..Default::default()
        },
    )?;
    let eigenbeleg = journal::eigenbeleg_anlegen(ctx, &f.eigenbeleg, u.buchungstag, betrag, None).await?;
    let mut zeilen = a.zeilen;
    zeilen.push(zeile(bank.into(), Seite::Haben, betrag));
    let (id, _) = journal::buchen(
        ctx,
        &plan,
        Neu {
            betrieb: b,
            datum: u.buchungstag,
            text: format!("{}, Rechnung folgt", u.name.clone().unwrap_or_default())
                .trim_start_matches(", ")
                .to_string(),
            zeilen,
            belege: vec![eigenbeleg, u.beleg_id],
            vorgang: Some(vorgang),
            storno_von: None,
            korrektur_von: None,
            erfassung: Some(
                serde_json::json!({ INVOICE_FOLLOWS: { "category": f.kategorie, "supply_to": supply_to, "payee": f.eigenbeleg.empfaenger, "bank_name": u.name } }),
            ),
        },
    )
    .await?;
    crate::abgleich::verknuepfen(ctx, u, id, true).await?;
    Ok(id)
}

/// A Buchung `b` of a payment whose invoice is to come (kb buchfuehrung/belegfunktion-und-aufbewahrung.md,
/// "Ausgabe bezahlt, Rechnung folgt", Nummer 1): booked gross as the expense (`invoice_follows`), or as a
/// geleistete Anzahlung where the supply is not made yet (`prepayment_gross`).
pub const WAITS_FOR_INVOICE: &str = "(b.erfassung ? 'invoice_follows' or b.erfassung ? 'prepayment_gross')";

/// Not settled by an invoice of its Vorgang (b: the Buchung, l: its gross line).
const UNSETTLED: &str = "b.storno_von is null and not exists (select 1 from buchung s where s.storno_von = b.id)
    and not exists (select 1 from zahlung z join buchung i on i.id = z.posten_id
      where i.vorgang_id = b.vorgang_id and z.konto = l.konto and i.id <> b.id
        and not exists (select 1 from buchung s where s.storno_von in (i.id, z.buchung_id)))";

/// An expense paid whose invoice is still to come: its Vorgang, day, gross amount and payee.
pub struct FollowsOpen {
    pub vorgang: Uuid,
    pub datum: NaiveDate,
    pub betrag: Betrag,
    pub payee: Option<String>,
    bank_name: Option<String>,
}

/// The expenses whose invoice is still to come, up to a day (kb "Ausgabe bezahlt, Rechnung folgt", 1: listed before
/// every Voranmeldung and the closing).
pub async fn follows_open(ctx: &mut Ctx, bis: NaiveDate) -> Result<Vec<FollowsOpen>, Error> {
    type Row = (Uuid, NaiveDate, Betrag, Option<String>, Option<String>);
    let rows: Vec<Row> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "select b.vorgang_id, b.datum, l.betrag, b.erfassung->'invoice_follows'->>'payee', b.erfassung->'invoice_follows'->>'bank_name'
           from buchung b join buchungszeile l on l.buchung_id = b.id and l.seite = 'soll'
          where b.erfassung ? 'invoice_follows' and b.vorgang_id is not null and b.datum <= $1 and {UNSETTLED}
          order by b.datum, b.nummer"
    )))
    .bind(bis)
    .fetch_all(ctx.db())
    .await?;
    Ok(rows
        .into_iter()
        .map(|(vorgang, datum, betrag, payee, bank_name)| FollowsOpen {
            vorgang,
            datum,
            betrag,
            payee,
            bank_name,
        })
        .collect())
}

/// The one of them an invoice captured elsewhere may belong to: the same gross amount, or the same name.
pub(crate) async fn follows_candidate(
    ctx: &mut Ctx,
    issuer: Option<&str>,
    gross: Betrag,
) -> Result<Option<FollowsOpen>, Error> {
    let plain = |s: &str| -> String {
        s.chars()
            .filter(|c| c.is_alphanumeric())
            .flat_map(char::to_lowercase)
            .collect()
    };
    let issuer = issuer.map(plain).filter(|i| !i.is_empty());
    Ok(follows_open(ctx, ctx.heute()).await?.into_iter().find(|f| {
        f.betrag == gross
            || [&f.payee, &f.bank_name]
                .into_iter()
                .flatten()
                .map(|n| plain(n))
                .any(|n| issuer.as_ref() == Some(&n))
    }))
}

/// The own Anzahlung ([`vorab_buchen`]) or the expense ([`folgt_buchen`]) booked gross in a Vorgang,
/// not reversed: its day, kind (None: the expense), Konto and amount.
pub(crate) struct Vorab {
    pub datum: NaiveDate,
    pub kind: Option<PrepaymentFor>,
    pub konto: String,
    pub betrag: Betrag,
}

pub(crate) async fn vorab(ctx: &mut Ctx, vorgang: Uuid) -> Result<Option<Vorab>, Error> {
    let r: Option<(NaiveDate, serde_json::Value, String, Betrag)> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "select b.datum, coalesce(b.erfassung->'prepayment_gross', 'null'::jsonb), l.konto, l.betrag from buchung b
           join buchungszeile l on l.buchung_id = b.id and l.seite = 'soll'
         where b.vorgang_id = $1 and {WAITS_FOR_INVOICE} and {UNSETTLED}
         limit 1",
    )))
    .bind(vorgang)
    .fetch_optional(ctx.db())
    .await?;
    r.map(|(datum, kind, konto, betrag)| {
        Ok(Vorab {
            datum,
            kind: serde_json::from_value(kind).map_err(crate::internal)?,
            konto,
            betrag,
        })
    })
    .transpose()
}

/// A supplier's Endrechnung with the own Anzahlungen it settles (kb Abschnitt 5, Regel 2 to 4;
/// § 15 Abs. 1 Satz 1 Nr. 1 Satz 3 UStG, Abschnitt 15.3 Abs. 5 UStAE): the Vorsteuer of the
/// Endrechnung is its whole tax less the Vorsteuer of the Anzahlungen (also when the invoice did not
/// deduct them, Satz 3), and their net amount leaves the Anzahlung Konto; the expense keeps the whole
/// Entgelt, the Verbindlichkeit is the rest. Each must be paid: the Vorsteuer of an Anzahlung comes
/// only from its invoice and payment.
pub(crate) fn endrechnung_verrechnen(zeilen: &mut Vec<Line>, verknuepft: &[Geleistet]) -> Result<(), Error> {
    for g in verknuepft {
        if g.offen > Betrag::ZERO {
            return Err(validation(
                format!(
                    "no payment of the Anzahlung {} is recorded; its Vorsteuer comes with its payment",
                    g.nummer
                ),
                format!(
                    "Zur Anzahlung {} ist keine Zahlung erfasst; ihre Vorsteuer zählt erst mit der Zahlung.",
                    g.nummer
                ),
            )
            .next("Record the payment of the Anzahlung (Bank or payment.record), then capture the Endrechnung.")
            .next_de("Erfasse zuerst die Zahlung der Anzahlung, dann die Endrechnung."));
        }
        for (key, vst) in &g.vorsteuer {
            let z = zeilen
                .iter_mut()
                .find(|z| {
                    z.rolle == Some(Rolle::Vorsteuer) && z.steuerschluessel.as_deref() == Some(key) && z.betrag >= *vst
                })
                .ok_or_else(|| {
                    validation(
                        format!(
                            "the Vorsteuer of the Anzahlung {} exceeds the tax of this invoice ({key})",
                            g.nummer
                        ),
                        format!(
                            "Die Vorsteuer der Anzahlung {} übersteigt die Steuer dieser Rechnung.",
                            g.nummer
                        ),
                    )
                    .next("Check which Anzahlungen belong to this invoice.")
                    .next_de("Prüfe, welche Anzahlungen zu dieser Rechnung gehören.")
                })?;
            z.betrag -= *vst;
        }
        zeilen.retain(|z| !(z.rolle == Some(Rolle::Vorsteuer) && z.betrag.is_zero()));
        if !g.netto.is_zero() {
            zeilen.push(zeile(g.konto.clone(), Seite::Haben, g.netto));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn z(konto: &str, seite: Seite, betrag: &str, rolle: Option<Rolle>, key: Option<&str>) -> Line {
        Line {
            rolle,
            steuerschluessel: key.map(Into::into),
            ..zeile(konto.into(), seite, betrag.parse().unwrap())
        }
    }

    /// op-anzahlung-016 (kb Abschnitt 5, Beispiel): Endrechnung 6,000.00 + 1,140.00, Anzahlung
    /// 2,000.00 + 380.00 deducted: Vorsteuer 760.00, 1300 leaves with 2,000.00, rest 4,760.00.
    #[test]
    fn endrechnung_takes_vorsteuer_only_on_the_rest() {
        let mut zeilen = vec![
            z("6825", Seite::Soll, "6000.00", Some(Rolle::Basis), Some("VST_19")),
            z("1406", Seite::Soll, "1140.00", Some(Rolle::Vorsteuer), Some("VST_19")),
        ];
        let g = Geleistet {
            buchung_id: Uuid::nil(),
            nummer: "LA-17".into(),
            konto: "1300".into(),
            netto: "2000.00".parse().unwrap(),
            vorsteuer: vec![("VST_19".into(), "380.00".parse().unwrap())],
            offen: Betrag::ZERO,
        };
        endrechnung_verrechnen(&mut zeilen, std::slice::from_ref(&g)).unwrap();
        assert_eq!(zeilen[1].betrag, "760.00".parse::<Betrag>().unwrap());
        assert_eq!((zeilen[2].konto.as_str(), zeilen[2].seite), ("1300", Seite::Haben));
        assert_eq!(
            journal::saldo(&zeilen),
            "4760.00".parse::<Betrag>().unwrap(),
            "the rest owed"
        );
        // op-anzahlung-018 analogue: an unpaid Anzahlung gives no Vorsteuer.
        let unbezahlt = Geleistet { offen: g.brutto(), ..g };
        assert!(endrechnung_verrechnen(&mut zeilen.clone(), &[unbezahlt]).is_err());
    }
}
