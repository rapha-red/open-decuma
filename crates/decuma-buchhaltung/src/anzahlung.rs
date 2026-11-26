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

use crate::erechnung::Abzug;
use crate::journal::{self, Neu, Rolle, Seite, Zeile};
use crate::rechnung::{Position, Roh};
use crate::{betrieb, regeln, validation};

/// The Konto of the Anzahlungen received (kb accounting/konten-je-funktion-skr03-skr04.md: SKR04
/// 3250, SKR03 1710, Passiva C. 3.). Not in the Kontenrahmen rule data, whose loaded versions never
/// change (ADR 0016): the first receipt adds it as an own Konto of the Betrieb (konto.anlegen), in
/// the range of passiva.C.3 of the Gliederung.
pub(crate) async fn konto_sichern(ctx: &mut Ctx, datum: NaiveDate) -> Result<String, Error> {
    let b = betrieb(ctx, None).await?;
    let plan = journal::plan(ctx, b, datum, false).await?;
    let nummer = if plan.version.kennung == "skr03" {
        "1710"
    } else {
        "3250"
    };
    if !plan.konten.contains_key(nummer) {
        use decuma_commands::Command as _;
        crate::journal::KontoAnlegen::handle(
            crate::journal::KontoNeu {
                betrieb_id: Some(b),
                nummer: nummer.into(),
                art: "passiv".into(),
                bezeichnung: "Erhaltene Anzahlungen auf Bestellungen".into(),
            },
            ctx,
        )
        .await?;
    }
    Ok(nummer.into())
}

fn zeile(konto: String, seite: Seite, betrag: Betrag) -> Zeile {
    Zeile {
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

/// Refuses what this kind does not take: Istversteuerung or a Kleinunternehmer on `tag`, and a
/// position whose tax does not arise with the receipt (only own taxable turnover: § 13 Abs. 1
/// Nr. 1 Buchst. a Satz 4 UStG; tax-free and § 13b supplies are not reported at receipt, kb
/// "Folgen für die Software").
pub(crate) async fn pruefen(ctx: &mut Ctx, positionen: &[Position], tag: NaiveDate) -> Result<(), Error> {
    let s = regeln::status(ctx, tag).await?;
    let weg = |e: Error| {
        e.next("Issue a Rechnung after the supply; book an Anzahlung received before it by hand (buchung.buchen).")
            .next_de("Stelle nach der Leistung eine Rechnung aus; buche eine vorher erhaltene Anzahlung von Hand.")
    };
    if s.ist || s.kleinunternehmer {
        return Err(weg(validation(
            "Decuma issues an Anzahlungsrechnung under Sollversteuerung only",
            "Eine Anzahlungsrechnung stellt Decuma nur bei Sollversteuerung aus.",
        )));
    }
    let (_, regeln) = regeln::schluessel(ctx, tag).await?;
    for p in positionen {
        let ok = regeln
            .iter()
            .find(|r| r.schluessel == p.steuerschluessel)
            .is_some_and(|r| r.eigene_steuer() && r.anzahlung_bei_zahlung && r.satz.is_some());
        if !ok {
            return Err(weg(validation(
                format!(
                    "position {}: an Anzahlungsrechnung takes taxable supplies at home only ({})",
                    p.pos, p.steuerschluessel
                ),
                format!(
                    "Position {}: Eine Anzahlungsrechnung nimmt nur im Inland steuerpflichtige Leistungen ({}).",
                    p.pos, p.behandlung
                ),
            )));
        }
    }
    Ok(())
}

/// The lines of a payment of `betrag` on an Anzahlungsrechnung of which `vorher` was paid before:
/// per Steuerschlüssel the share of Entgelt on Erhaltene Anzahlungen and of the tax, both Haben,
/// due on `datum`; the share of each rate in proportion to the gross (kb Beispiel 3; a partial
/// payment taxes only what is received, Abschnitt 14.8 Abs. 5 UStAE). The money line is the
/// caller's.
pub(crate) async fn zahlungszeilen(
    ctx: &mut Ctx,
    positionen: &[Position],
    vorher: Betrag,
    betrag: Betrag,
    datum: NaiveDate,
) -> Result<Vec<Zeile>, Error> {
    pruefen(ctx, positionen, datum).await?;
    let anzahlungen = konto_sichern(ctx, datum).await?;
    let b = betrieb(ctx, None).await?;
    let plan = journal::plan(ctx, b, datum, false).await?;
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
    let gruppen: Vec<(String, Betrag, Betrag)> = gruppen
        .into_iter()
        .map(|(k, n, s)| (k, n, regeln::steuer_aus_netto(n, s)))
        .collect();
    let brutto: Betrag = gruppen.iter().map(|g| g.1 + g.2).sum();
    let mut out = vec![];
    for (key, netto, steuer) in gruppen {
        let regel = plan.regel(&key)?;
        let st =
            crate::zahlung::faellig(steuer, vorher + betrag, brutto) - crate::zahlung::faellig(steuer, vorher, brutto);
        let ba = crate::zahlung::faellig_basis(netto, steuer, vorher + betrag, brutto)
            - crate::zahlung::faellig_basis(netto, steuer, vorher, brutto);
        let konto_steuer = regel
            .konto_steuer
            .clone()
            .ok_or_else(|| crate::internal(format!("{key} without a tax Konto")))?;
        for (konto, wert, rolle) in [
            (anzahlungen.clone(), ba, Rolle::Basis),
            (plan.konto_der_regel(&konto_steuer)?, st, Rolle::Steuer),
        ] {
            if wert.is_zero() {
                continue;
            }
            out.push(Zeile {
                steuerschluessel: Some(key.clone()),
                steuerschluessel_ab: Some(ab),
                rolle: Some(rolle),
                meldedatum: Some(datum),
                ..zeile(konto, Seite::Haben, wert)
            });
        }
    }
    Ok(out)
}

/// What was received on an Anzahlungsrechnung up to `bis`, per Steuerschlüssel, version, role and
/// Konto (Haben minus Soll of the keyed lines of its payment Buchungen not reversed), and the day
/// of the last receipt.
type Erhalten = (String, Option<NaiveDate>, String, String, Betrag);

pub(crate) async fn erhalten(
    ctx: &mut Ctx,
    anzahlung: Uuid,
    bis: NaiveDate,
) -> Result<(Vec<Erhalten>, Option<NaiveDate>), Error> {
    const OHNE_STORNO: &str = "z.posten_id = $1 and z.art = 'anzahlung' and z.datum <= $2
        and not exists (select 1 from buchung s where s.storno_von = z.buchung_id)";
    let zeilen: Vec<Erhalten> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "select l.steuerschluessel, l.steuerschluessel_ab, l.rolle, l.konto,
           sum(case when l.seite = 'haben' then l.betrag else -l.betrag end)
         from zahlung z join buchungszeile l on l.buchung_id = z.buchung_id
         where {OHNE_STORNO} and l.steuerschluessel is not null and l.rolle in ('basis', 'steuer')
         group by 1, 2, 3, 4 order by 1, 3"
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
    Ok((zeilen.into_iter().filter(|z| !z.4.is_zero()).collect(), zuletzt))
}

/// The Anzahlungen a Schlussrechnung deducts, as of `bis`: those of the Anzahlungsrechnungen it
/// names on which something was received (an unpaid one is not deducted: § 14 Abs. 5 Satz 2 UStG,
/// op-anzahlung-002).
pub(crate) async fn deductions(ctx: &mut Ctx, r: &Roh, bis: NaiveDate) -> Result<Vec<Abzug>, Error> {
    let mut out = vec![];
    for id in &r.anzahlungen {
        let a = crate::rechnung::roh(ctx, *id).await?;
        let (zeilen, zuletzt) = erhalten(ctx, *id, bis).await?;
        let (Some(nummer), Some(am)) = (a.nummer, zuletzt) else {
            continue;
        };
        let summe = |rolle: &str| zeilen.iter().filter(|z| z.2 == rolle).map(|z| z.4).sum::<Betrag>();
        out.push(Abzug {
            number: nummer,
            received_until: am,
            net: summe("basis"),
            tax: summe("steuer"),
        });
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
        for (key, _, rolle, _, wert) in zeilen {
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
    let mut zeilen = vec![];
    for id in &r.anzahlungen {
        let (erhalten, _) = erhalten(ctx, *id, datum).await?;
        for (key, ab, rolle, konto, wert) in erhalten {
            zeilen.push(Zeile {
                steuerschluessel: Some(key),
                steuerschluessel_ab: ab,
                rolle: Some(if rolle == "basis" { Rolle::Basis } else { Rolle::Steuer }),
                meldedatum: Some(leistung),
                ..zeile(konto, Seite::Soll, wert)
            });
        }
    }
    let summe: Betrag = zeilen.iter().map(|z| z.betrag).sum();
    if summe.is_zero() {
        return Ok(());
    }
    let b = betrieb(ctx, None).await?;
    let plan = journal::plan(ctx, b, datum, true).await?;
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
