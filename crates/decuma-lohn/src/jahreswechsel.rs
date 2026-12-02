//! The yearly update of the Lohnsteuer (#133 block 3, procedure in `https://decuma.de/en/docs/developers/app-contract`, Lohn 1): a
//! new version of the Programmablaufplan is added as a module of its own with its Prüftabellen, and
//! before it is wired in, the dry run recomputes the stored cases with the old and the new version
//! and lists every case whose result changes. A version published during a year goes the same way.

use rust_decimal::Decimal;
use serde::Serialize;

use crate::pap2026::{Ausgabe, Eingabe};

/// One output of a case that differs between the versions (cent, as the PAP returns it).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Change {
    pub case: String,
    pub output: &'static str,
    pub old: Decimal,
    pub new: Decimal,
}

/// The outputs the dry run compares: Lohnsteuer, Solidaritätszuschlag, Bemessungsgrundlage of the
/// Kirchensteuer, and the same for sonstige Bezüge.
fn outputs(a: &Ausgabe) -> [(&'static str, Decimal); 6] {
    [
        ("LSTLZZ", a.LSTLZZ),
        ("SOLZLZZ", a.SOLZLZZ),
        ("BK", a.BK),
        ("STS", a.STS),
        ("SOLZS", a.SOLZS),
        ("BKS", a.BKS),
    ]
}

/// Recomputes every case with both versions; the changes in case order. A case one version refuses
/// and the other computes is a change of output "refused" (0 for the refusing side).
pub fn dry_run<E>(
    cases: &[(String, Eingabe)],
    old: impl Fn(&Eingabe) -> Result<Ausgabe, E>,
    new: impl Fn(&Eingabe) -> Result<Ausgabe, E>,
) -> Vec<Change> {
    let mut out = Vec::new();
    for (id, e) in cases {
        match (old(e), new(e)) {
            (Ok(a), Ok(b)) => {
                for ((name, x), (_, y)) in outputs(&a).into_iter().zip(outputs(&b)) {
                    if x != y {
                        out.push(Change {
                            case: id.clone(),
                            output: name,
                            old: x,
                            new: y,
                        });
                    }
                }
            }
            (Err(_), Err(_)) => {}
            (a, _) => out.push(Change {
                case: id.clone(),
                output: "refused",
                old: Decimal::from(a.is_err() as u8),
                new: Decimal::from(a.is_ok() as u8),
            }),
        }
    }
    out
}
