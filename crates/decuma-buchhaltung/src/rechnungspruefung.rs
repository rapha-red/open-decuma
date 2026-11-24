//! The check of an incoming invoice before Vorsteuer is taken from it (Books 4, #124, ADR 0031;
//! kb umsatzsteuer/rechnungsanforderungen-vorsteuer.md, sections "Rechtsgrundlagen" and
//! "Kleinbetragsrechnung und Fahrausweis"): § 14 Abs. 4 Satz 1 UStG above 250 euro, § 33 Satz 1
//! UStDV up to it. A missing datum is a warning naming it; whether Vorsteuer is taken is the
//! person's decision (the product books none on its own: a Vorschlag waits for "Passt, buchen").

use decuma_commands::{Command, Ctx, Error, Kind};
use decuma_core::{Betrag, Uuid};
use serde::{Deserialize, Serialize};

use crate::eingang::{Belegart, Felder};

/// The limit of a small-amount invoice: gross total at most 250 euro (§ 33 Satz 1 UStDV, "nicht
/// übersteigt": 250.00 is one, 250.01 is not).
pub const KLEINBETRAG: Betrag = Betrag::from_parts(25000, 0, 0, false, 2);

/// One requirement and whether the Belegdaten state it.
#[derive(Clone, Debug, PartialEq, Serialize, schemars::JsonSchema)]
pub struct Pruefung {
    pub code: &'static str,
    pub ok: bool,
    pub norm: &'static str,
    /// The datum in words, for the warning.
    pub angabe: &'static str,
}

/// The result for one invoice.
#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct Ergebnis {
    pub kleinbetrag: bool,
    pub pruefungen: Vec<Pruefung>,
}

impl Ergebnis {
    pub fn fehlend(&self) -> Vec<&Pruefung> {
        self.pruefungen.iter().filter(|p| !p.ok).collect()
    }
}

fn da(f: &Option<crate::eingang::Feld<String>>) -> bool {
    f.as_ref().is_some_and(|x| !x.wert.trim().is_empty())
}

/// The requirements of the Belegdaten `f` of an invoice of `brutto` euro in total.
pub fn pruefen(f: &Felder, brutto: Betrag) -> Ergebnis {
    let klein = brutto <= KLEINBETRAG;
    let mut p = vec![];
    let mut pr = |code, ok, norm, angabe| p.push(Pruefung { code, ok, norm, angabe });
    if klein {
        pr(
            "name_anschrift_leistender",
            da(&f.aussteller) && da(&f.aussteller_anschrift),
            "§ 33 Satz 1 Nr. 1 UStDV",
            "Name und Anschrift des leistenden Unternehmers",
        );
        pr(
            "ausstellungsdatum",
            f.belegdatum.is_some(),
            "§ 33 Satz 1 Nr. 2 UStDV",
            "Ausstellungsdatum",
        );
        pr(
            "menge_art",
            da(&f.leistung),
            "§ 33 Satz 1 Nr. 3 UStDV",
            "Menge und Art der Leistung",
        );
        pr(
            "entgelt_und_steuer",
            !f.zeilen.is_empty()
                && f.zeilen
                    .iter()
                    .all(|z| z.steuersatz.is_some() && (z.brutto.is_some() || z.netto.is_some())),
            "§ 33 Satz 1 Nr. 4 UStDV",
            "Entgelt und Steuerbetrag in einer Summe und der Steuersatz",
        );
    } else {
        pr(
            "name_anschrift_leistender",
            da(&f.aussteller) && da(&f.aussteller_anschrift),
            "§ 14 Abs. 4 Satz 1 Nr. 1 UStG",
            "Name und Anschrift des leistenden Unternehmers",
        );
        pr(
            "name_anschrift_empfaenger",
            da(&f.empfaenger) && da(&f.empfaenger_anschrift),
            "§ 14 Abs. 4 Satz 1 Nr. 1 UStG",
            "Name und Anschrift des Leistungsempfängers",
        );
        pr(
            "steuernummer_leistender",
            da(&f.aussteller_steuernummer),
            "§ 14 Abs. 4 Satz 1 Nr. 2 UStG",
            "Steuernummer oder USt-IdNr. des leistenden Unternehmers",
        );
        pr(
            "ausstellungsdatum",
            f.belegdatum.is_some(),
            "§ 14 Abs. 4 Satz 1 Nr. 3 UStG",
            "Ausstellungsdatum",
        );
        pr(
            "rechnungsnummer",
            da(&f.rechnungsnummer),
            "§ 14 Abs. 4 Satz 1 Nr. 4 UStG",
            "Rechnungsnummer",
        );
        pr(
            "menge_art",
            da(&f.leistung),
            "§ 14 Abs. 4 Satz 1 Nr. 5 UStG",
            "Menge und Art der Leistung",
        );
        pr(
            "leistungszeitpunkt",
            f.leistungsdatum.is_some(),
            "§ 14 Abs. 4 Satz 1 Nr. 6 UStG",
            "Zeitpunkt der Leistung",
        );
        pr(
            "entgelt",
            !f.zeilen.is_empty() && f.zeilen.iter().all(|z| z.netto.is_some()),
            "§ 14 Abs. 4 Satz 1 Nr. 7 UStG",
            "nach Steuersätzen aufgeschlüsseltes Entgelt",
        );
        pr(
            "steuersatz_und_betrag",
            !f.zeilen.is_empty() && f.zeilen.iter().all(|z| z.steuersatz.is_some() && z.steuer.is_some()),
            "§ 14 Abs. 4 Satz 1 Nr. 8 UStG",
            "Steuersatz und Steuerbetrag",
        );
    }
    Ergebnis {
        kleinbetrag: klein,
        pruefungen: p,
    }
}

/// Whether the Belegdaten state invoice data at all (a capture of Books 1 states none; such a
/// capture is not judged, ADR 0031 open point 1).
pub fn angaben_erfasst(f: &Felder) -> bool {
    da(&f.aussteller_anschrift) || da(&f.empfaenger) || da(&f.aussteller_steuernummer) || da(&f.leistung)
}

/// The warning text of the missing data.
pub fn warnung(e: &Ergebnis) -> Option<(String, String)> {
    let f = e.fehlend();
    if f.is_empty() {
        return None;
    }
    let de: Vec<String> = f.iter().map(|p| format!("{} ({})", p.angabe, p.norm)).collect();
    Some((
        format!(
            "The invoice lacks: {}. Vorsteuer is taken only as you decide: request a corrected invoice, or book without Vorsteuer.",
            de.join("; ")
        ),
        format!(
            "Auf der Rechnung fehlt: {}. Ob du Vorsteuer abziehst, entscheidest du: korrigierte Rechnung anfordern oder ohne Vorsteuer buchen.",
            de.join("; ")
        ),
    ))
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BelegPayload {
    pub beleg_id: Uuid,
}

/// `rechnungspruefung.lesen`: the check of the current Belegdaten of a Beleg.
pub struct Lesen;

impl Command for Lesen {
    const NAME: &'static str = "rechnungspruefung.lesen";
    const DESCRIPTION: &'static str = "The check of the invoice requirements for the Vorsteuer (§ 14 Abs. 4 UStG, small-amount invoice § 33 UStDV) on the current Belegdaten of a Beleg: each requirement, met or missing.";
    const KIND: Kind = Kind::Query;
    type Payload = BelegPayload;
    type Output = Ergebnis;
    async fn handle(p: BelegPayload, ctx: &mut Ctx) -> Result<Ergebnis, Error> {
        let f: Option<serde_json::Value> = sqlx::query_scalar(
            "select felder from belegdaten where beleg_id = $1 order by erfasst_am desc, id desc limit 1",
        )
        .bind(p.beleg_id)
        .fetch_optional(ctx.db())
        .await?;
        let f: Felder = f
            .map(serde_json::from_value)
            .transpose()
            .map_err(crate::internal)?
            .ok_or_else(|| crate::not_found("Belegdaten", "Belegdaten zu diesem Beleg"))?;
        let brutto = f.brutto.as_ref().map(|b| b.wert).unwrap_or_else(|| {
            f.zeilen
                .iter()
                .map(|z| {
                    z.brutto.as_ref().map(|b| b.wert).unwrap_or_else(|| {
                        z.netto.as_ref().map_or(Betrag::ZERO, |n| n.wert)
                            + z.steuer.as_ref().map_or(Betrag::ZERO, |s| s.wert)
                    })
                })
                .sum()
        });
        Ok(pruefen(&f, brutto))
    }
}

/// Belegarten that are no invoice: no Vorsteuer from them (§ 14 Abs. 1 Satz 1 UStG).
pub fn keine_rechnung(b: Option<Belegart>) -> bool {
    matches!(b, Some(Belegart::Sonstiges | Belegart::Kontoauszug))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::eingang::{Feld, ZeileFelder, Zustand};

    fn s(x: &str) -> Option<Feld<String>> {
        Some(Feld {
            wert: x.into(),
            zustand: Zustand::Gelesen,
        })
    }
    fn b(x: &str) -> Option<Feld<Betrag>> {
        Some(Feld {
            wert: x.parse().unwrap(),
            zustand: Zustand::Gelesen,
        })
    }
    fn voll() -> Felder {
        Felder {
            aussteller: s("Muster Technik GmbH"),
            aussteller_anschrift: s("Musterweg 1, 12345 Musterstadt"),
            aussteller_steuernummer: s("Muster-Steuernummer"),
            empfaenger: s("Muster GmbH"),
            empfaenger_anschrift: s("Beispielstraße 2, 12345 Musterstadt"),
            belegdatum: Some(Feld {
                wert: "2026-10-01".parse().unwrap(),
                zustand: Zustand::Gelesen,
            }),
            leistungsdatum: Some(Feld {
                wert: "2026-10-01".parse().unwrap(),
                zustand: Zustand::Gelesen,
            }),
            rechnungsnummer: s("R-1"),
            leistung: s("1 Notebook"),
            zeilen: vec![ZeileFelder {
                netto: b("1200.00"),
                steuersatz: b("19"),
                steuer: b("228.00"),
                ..Default::default()
            }],
            ..Default::default()
        }
    }

    /// Catalog rechnungen/eingangsrechnung re-eingang-001, -002, -003, -004, -006.
    #[test]
    fn prueft_pflichtangaben_und_kleinbetrag() {
        let b1428: Betrag = "1428.00".parse().unwrap();
        assert!(pruefen(&voll(), b1428).fehlend().is_empty(), "re-eingang-001");
        for (code, f) in [
            (
                "name_anschrift_empfaenger",
                Felder {
                    empfaenger: None,
                    ..voll()
                },
            ),
            (
                "steuernummer_leistender",
                Felder {
                    aussteller_steuernummer: None,
                    ..voll()
                },
            ),
            (
                "leistungszeitpunkt",
                Felder {
                    leistungsdatum: None,
                    ..voll()
                },
            ),
        ] {
            let e = pruefen(&f, b1428);
            assert_eq!(
                e.fehlend().iter().map(|p| p.code).collect::<Vec<_>>(),
                [code],
                "re-eingang-002"
            );
        }
        let mut ohne_steuer = voll();
        ohne_steuer.zeilen[0].steuer = None;
        assert_eq!(
            pruefen(&ohne_steuer, b1428).fehlend()[0].norm,
            "§ 14 Abs. 4 Satz 1 Nr. 8 UStG",
            "re-eingang-002 nr 4"
        );
        let bon = Felder {
            aussteller: s("Muster Markt"),
            aussteller_anschrift: s("Marktplatz 1, 12345 Musterstadt"),
            belegdatum: voll().belegdatum,
            leistung: s("Büromaterial"),
            zeilen: vec![ZeileFelder {
                brutto: b("250.00"),
                steuersatz: b("19"),
                ..Default::default()
            }],
            ..Default::default()
        };
        let e = pruefen(&bon, "250.00".parse().unwrap());
        assert!(e.kleinbetrag && e.fehlend().is_empty(), "re-eingang-003");
        let e = pruefen(&bon, "250.01".parse().unwrap());
        assert!(!e.kleinbetrag && e.fehlend().len() >= 4, "re-eingang-004");
        let ohne_satz = Felder {
            zeilen: vec![ZeileFelder {
                brutto: b("59.50"),
                ..Default::default()
            }],
            ..bon
        };
        assert_eq!(
            pruefen(&ohne_satz, "59.50".parse().unwrap()).fehlend()[0].code,
            "entgelt_und_steuer",
            "re-eingang-006"
        );
    }
}
