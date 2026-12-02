//! The bank port (ADR 0051): the accounts a bank connection offers and a statement of one account
//! for a range of days, as typed records. A statement goes through the path of
//! `bank_transaction.deliver` (known lines, balance continuity, kept as a Beleg); the port never
//! books. Providers: the fake of `decuma dev` and the tests, and the generic HTTP provider
//! ([`HttpBank`]) for a service the operator runs. No bank protocol is built in.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::NaiveDate;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

use crate::BoxFuture;

/// One account the bank connection offers.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BankAccountInfo {
    pub iban: String,
    #[serde(default)]
    pub name: Option<String>,
    /// ISO 4217; the import reads EUR accounts only.
    pub currency: String,
}

/// A balance on a day, as the bank states it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BankBalance {
    pub date: NaiveDate,
    pub amount: Decimal,
}

/// One booked line of a statement.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct BankTransaction {
    pub booking_date: NaiveDate,
    #[serde(default)]
    pub value_date: Option<NaiveDate>,
    /// Credit positive, debit negative, at most two decimals.
    pub amount: Decimal,
    /// Name of the other side.
    #[serde(default)]
    pub name: Option<String>,
    /// IBAN of the other side.
    #[serde(default)]
    pub iban: Option<String>,
    #[serde(default)]
    pub reference_text: Option<String>,
    #[serde(default)]
    pub bank_reference: Option<String>,
    #[serde(default)]
    pub end_to_end_reference: Option<String>,
    /// A returned payment: the reason the bank gives (such as a SEPA reason code).
    #[serde(default)]
    pub return_reason: Option<String>,
}

/// The booked lines of one account between two balances.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BankStatement {
    /// ISO 4217 of every amount.
    pub currency: String,
    pub opening_balance: BankBalance,
    pub closing_balance: BankBalance,
    pub transactions: Vec<BankTransaction>,
}

/// The bank port. `Err` is a provider that did not answer or refused, in its own words.
pub trait BankData: Send + Sync {
    fn accounts<'a>(&'a self) -> BoxFuture<'a, Result<Vec<BankAccountInfo>, String>>;
    /// The booked lines of the account `iban` from `from` to `to` (both inclusive), with the
    /// balance before the first and after the last day.
    fn statement<'a>(
        &'a self,
        iban: &'a str,
        from: NaiveDate,
        to: NaiveDate,
    ) -> BoxFuture<'a, Result<BankStatement, String>>;
}

/// The bank port of the installation, as a service of the command layer.
#[derive(Clone)]
pub struct Bank(pub Arc<dyn BankData>);

/// The fake of `decuma dev` and the tests: offers the accounts set and answers each IBAN with the
/// statement set for it (whatever the range), else refuses (`PUT /dev/bank`).
#[derive(Default)]
pub struct BankFake {
    accounts: Mutex<Vec<BankAccountInfo>>,
    statements: Mutex<HashMap<String, BankStatement>>,
}

impl BankFake {
    pub fn set(&self, account: BankAccountInfo, statement: Option<BankStatement>) {
        if let Some(s) = statement {
            self.statements
                .lock()
                .expect("fake lock")
                .insert(account.iban.clone(), s);
        }
        let mut a = self.accounts.lock().expect("fake lock");
        a.retain(|x| x.iban != account.iban);
        a.push(account);
    }
}

impl BankData for BankFake {
    fn accounts<'a>(&'a self) -> BoxFuture<'a, Result<Vec<BankAccountInfo>, String>> {
        let a = self.accounts.lock().expect("fake lock").clone();
        Box::pin(async move { Ok(a) })
    }
    fn statement<'a>(
        &'a self,
        iban: &'a str,
        _: NaiveDate,
        _: NaiveDate,
    ) -> BoxFuture<'a, Result<BankStatement, String>> {
        let s = self.statements.lock().expect("fake lock").get(iban).cloned();
        Box::pin(async move { s.ok_or_else(|| format!("no statement for {iban} (fake)")) })
    }
}

/// The generic HTTP provider: a service the operator runs in front of their bank (https://decuma.de/en/docs/developers/ports-hooks).
/// `GET {url}/accounts` answers `{accounts: [BankAccountInfo]}`; `GET
/// {url}/accounts/{iban}/statement?from=YYYY-MM-DD&to=YYYY-MM-DD` answers a `BankStatement`.
/// Configured by `DECUMA_BANK_URL` and `DECUMA_BANK_API_KEY` (optional, sent as bearer token).
pub struct HttpBank {
    url: String,
    key: Option<String>,
    http: reqwest::Client,
}

impl HttpBank {
    pub fn from_vars(var: impl Fn(&str) -> Option<String>) -> Result<Self, String> {
        let url = var("DECUMA_BANK_URL").ok_or("DECUMA_BANK_URL is required")?;
        match reqwest::Url::parse(&url) {
            Ok(u) if matches!(u.scheme(), "http" | "https") => {}
            _ => return Err(format!("DECUMA_BANK_URL: {url:?} is no http(s) address")),
        }
        Ok(Self {
            url: url.trim_end_matches('/').to_string(),
            key: var("DECUMA_BANK_API_KEY"),
            http: reqwest::Client::new(),
        })
    }

    async fn get<T: serde::de::DeserializeOwned>(&self, path: &str) -> Result<T, String> {
        let mut r = self
            .http
            .get(format!("{}{path}", self.url))
            .timeout(Duration::from_secs(60));
        if let Some(k) = &self.key {
            r = r.bearer_auth(k);
        }
        let r = r.send().await.map_err(|e| format!("bank service unreachable: {e}"))?;
        let status = r.status();
        if !status.is_success() {
            return Err(format!("bank service answered {status}"));
        }
        r.json()
            .await
            .map_err(|e| format!("bank service answered no valid record: {e}"))
    }
}

impl BankData for HttpBank {
    fn accounts<'a>(&'a self) -> BoxFuture<'a, Result<Vec<BankAccountInfo>, String>> {
        #[derive(Deserialize)]
        struct Accounts {
            accounts: Vec<BankAccountInfo>,
        }
        Box::pin(async move { Ok(self.get::<Accounts>("/accounts").await?.accounts) })
    }
    fn statement<'a>(
        &'a self,
        iban: &'a str,
        from: NaiveDate,
        to: NaiveDate,
    ) -> BoxFuture<'a, Result<BankStatement, String>> {
        Box::pin(async move {
            // An IBAN is letters and digits only: nothing to escape in the path.
            if !iban.chars().all(|c| c.is_ascii_alphanumeric()) {
                return Err(format!("{iban:?} is no IBAN"));
            }
            self.get(&format!("/accounts/{iban}/statement?from={from}&to={to}"))
                .await
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// A local service answering each request by its path (`None`: 503); hands back the request heads.
    async fn service(
        answer: fn(&str) -> Option<serde_json::Value>,
        requests: usize,
    ) -> (String, tokio::task::JoinHandle<Vec<String>>) {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/bank/", l.local_addr().unwrap());
        let h = tokio::spawn(async move {
            let mut heads = vec![];
            for _ in 0..requests {
                let (mut s, _) = l.accept().await.unwrap();
                let mut buf = Vec::new();
                while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
                    let mut b = [0u8; 4096];
                    let n = s.read(&mut b).await.unwrap();
                    buf.extend_from_slice(&b[..n]);
                }
                let head = String::from_utf8_lossy(&buf).to_lowercase();
                let path = head.split(' ').nth(1).unwrap_or_default().to_string();
                let (status, text) = match answer(&path) {
                    Some(v) => ("200 OK", v.to_string()),
                    None => ("503 Service Unavailable", "{}".to_string()),
                };
                let r = format!(
                    "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{text}",
                    text.len()
                );
                s.write_all(r.as_bytes()).await.unwrap();
                heads.push(head);
            }
            heads
        });
        (url, h)
    }

    /// An obviously invented IBAN (check digits 00), built at runtime.
    fn iban() -> String {
        format!("DE{}{:018}", "00", 1)
    }

    #[tokio::test]
    async fn the_http_provider_reads_accounts_and_a_statement_and_names_a_failing_service() {
        let (url, h) = service(
            |path| match path {
                "/bank/accounts" => Some(json!({ "accounts": [{ "iban": iban(), "currency": "EUR", "extra": 1 }] })),
                p if p.starts_with("/bank/accounts/de00") => Some(json!({
                    "currency": "EUR",
                    "opening_balance": { "date": "2026-01-15", "amount": "100.00" },
                    "closing_balance": { "date": "2026-01-16", "amount": "80.50" },
                    "transactions": [{ "booking_date": "2026-01-16", "amount": "-19.50", "reference_text": "Gebühr" }],
                })),
                _ => None,
            },
            3,
        )
        .await;
        let var = move |k: &str| match k {
            "DECUMA_BANK_URL" => Some(url.clone()),
            "DECUMA_BANK_API_KEY" => Some("geheim".into()),
            _ => None,
        };
        let p = HttpBank::from_vars(var).unwrap();
        let a = p.accounts().await.unwrap();
        assert_eq!((a[0].iban.as_str(), a[0].name.as_deref()), (iban().as_str(), None));
        let d = |s: &str| s.parse::<NaiveDate>().unwrap();
        let s = p.statement(&a[0].iban, d("2026-01-16"), d("2026-01-16")).await.unwrap();
        assert_eq!(s.transactions[0].amount, Decimal::new(-1950, 2));
        assert_eq!(s.closing_balance.amount, Decimal::new(8050, 2));
        let e = p.statement("DE99", d("2026-01-16"), d("2026-01-16")).await.unwrap_err();
        assert!(e.contains("503"), "{e}");
        let heads = h.await.unwrap();
        assert!(
            heads.iter().all(|h| h.contains("authorization: bearer geheim")),
            "{heads:?}"
        );
        assert!(heads[1].contains("from=2026-01-16&to=2026-01-16"), "{}", heads[1]);
        assert!(HttpBank::from_vars(|_| None).is_err(), "URL required");
        assert!(HttpBank::from_vars(|_| Some("ftp://x".into())).is_err());
    }
}
