//! Bankumsätze from the bank port (ADR 0051): the provider's statement of a Bankkonto goes the way
//! of `bank_transaction.deliver` (kept as a Beleg, known lines skipped, continuity checked), so a
//! bank connection adds no rule of its own. Without a provider the Commands refuse with the way by
//! file or delivery.

use chrono::NaiveDate;
use decuma_commands::{Code, Command, Ctx, Error, Freigabeklasse, Kind};
use decuma_core::Uuid;
use decuma_ports::bank::{Bank, BankBalance, BankStatement, BankTransaction};
use serde::{Deserialize, Serialize};

use crate::bank::{BankumsaetzeEinliefern, DeliverySource, Import, Lieferung, UmsatzEingabe, bankkonto};
use crate::bankformat::Saldo;
use crate::eingang::Leer;
use crate::validation;

fn port(ctx: &Ctx) -> Result<Bank, Error> {
    ctx.services.get::<Bank>().map(|b| (*b).clone()).map_err(|_| {
        Error::new(Code::NotAllowed, "this installation has no bank connection")
            .de("Diese Installation hat keine Bankverbindung.")
            .next("Import a statement file (bank_file.import) or deliver the lines (bank_transaction.deliver).")
            .next_de("Lade einen Kontoauszug als Datei hoch.")
    })
}

fn gescheitert(e: String) -> Error {
    Error::new(Code::Conflict, format!("the bank connection did not answer: {e}"))
        .de("Die Bankverbindung hat nicht geantwortet.")
        .next("Try again later, or import the statement file (bank_file.import).")
        .next_de("Versuch es später noch einmal oder lade den Kontoauszug als Datei hoch.")
}

/// One account of the bank connection.
#[derive(Serialize, schemars::JsonSchema)]
pub struct BankConnectionAccount {
    pub iban: String,
    pub name: Option<String>,
    pub currency: String,
}

pub struct BankConnectionAccounts;

impl Command for BankConnectionAccounts {
    const NAME: &'static str = "bank_connection.accounts";
    const DESCRIPTION: &'static str = "List the accounts the bank connection of this installation offers; add one as Bankkonto with bank_account.create, then fetch its lines with bank_transaction.fetch.";
    const KIND: Kind = Kind::Query;
    type Payload = Leer;
    type Output = Vec<BankConnectionAccount>;
    async fn handle(_: Leer, ctx: &mut Ctx) -> Result<Vec<BankConnectionAccount>, Error> {
        let a = port(ctx)?.0.accounts().await.map_err(gescheitert)?;
        Ok(a.into_iter()
            .map(|a| BankConnectionAccount {
                iban: a.iban,
                name: a.name,
                currency: a.currency,
            })
            .collect())
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Fetch {
    pub bank_account_id: Uuid,
    /// First booking day, inclusive.
    pub first_day: NaiveDate,
    /// Last booking day, inclusive.
    pub last_day: NaiveDate,
}

pub struct BankTransactionFetch;

impl Command for BankTransactionFetch {
    const NAME: &'static str = "bank_transaction.fetch";
    const DESCRIPTION: &'static str = "Fetch the booked lines of a Bankkonto for a range of days from the bank connection; checked and kept like bank_transaction.deliver (known lines skipped, continuity). Send an Idempotency-Key.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    /// As bank_transaction.deliver, which it runs.
    const BOOKS_BELEGE: bool = true;
    type Payload = Fetch;
    type Output = Import;
    async fn replayed(out: serde_json::Value, ctx: &mut Ctx) -> Result<serde_json::Value, Error> {
        decuma_mandant::richtlinie::ohne_lohnzeilen(ctx, out).await
    }
    async fn handle(p: Fetch, ctx: &mut Ctx) -> Result<Import, Error> {
        if p.first_day > p.last_day {
            return Err(validation(
                "first_day is after last_day",
                "Der erste Tag liegt nach dem letzten.",
            ));
        }
        let bank = port(ctx)?;
        let k = bankkonto(ctx, p.bank_account_id).await?;
        let s: BankStatement = bank
            .0
            .statement(&k.iban, p.first_day, p.last_day)
            .await
            .map_err(gescheitert)?;
        if s.currency != "EUR" {
            return Err(validation(
                format!(
                    "the bank connection answers in {}; only EUR accounts are read in this version",
                    s.currency
                ),
                format!(
                    "Die Bankverbindung liefert Beträge in {}; eingelesen werden in dieser Version nur Konten in EUR.",
                    s.currency
                ),
            )
            .next("Import the lines in EUR by file, or leave this account out.")
            .next_de("Lade die Umsätze in EUR als Datei hoch oder lass dieses Konto weg."));
        }
        let l = lieferung(
            p.bank_account_id,
            Some((s.opening_balance, s.closing_balance)),
            s.transactions,
            None,
        );
        BankumsaetzeEinliefern::handle(l, ctx).await
    }
}

/// A statement of a port as the delivery of `bank_transaction.deliver`.
pub(crate) fn lieferung(
    bankkonto_id: Uuid,
    balances: Option<(BankBalance, BankBalance)>,
    transactions: Vec<BankTransaction>,
    bookkeeping_start: Option<NaiveDate>,
) -> Lieferung {
    let saldo = |b: BankBalance| Saldo {
        betrag: b.amount,
        datum: b.date,
    };
    let (anfangssaldo, endsaldo) = balances.map(|(o, c)| (saldo(o), saldo(c))).unzip();
    Lieferung {
        bankkonto_id,
        anfangssaldo,
        endsaldo,
        umsaetze: transactions
            .into_iter()
            .map(|u| UmsatzEingabe {
                buchungstag: u.booking_date,
                valuta: u.value_date,
                betrag: u.amount,
                name: u.name,
                iban: u.iban,
                verwendungszweck: u.reference_text,
                bankreferenz: u.bank_reference,
                ende_zu_ende_referenz: u.end_to_end_reference,
                return_reason: u.return_reason,
            })
            .collect(),
        source: DeliverySource::Fetch,
        bookkeeping_start,
    }
}
