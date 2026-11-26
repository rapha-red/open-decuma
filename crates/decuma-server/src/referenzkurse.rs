//! The feed of the euro reference rates (Books 7; kb umsatzsteuer/waehrungsumrechnung.md, "Bankkonto
//! in fremder Währung", Regel Nr. 3): `serve` fetches the ECB's XML from a configurable address into
//! the table `referenzkurs`, which a Bankkonto in another currency and the conversion at the Stichtag
//! read. Offline, or switched off, nothing is fetched: a day without a rate asks the person for it
//! (`reference_rate.record`).

use chrono::{DateTime, Utc};
use sqlx::PgPool;

/// The ECB's file of the last 90 days: one fetch also fills the days the server was down.
pub const EZB: &str = "https://www.ecb.europa.eu/stats/eurofxref/eurofxref-hist-90d.xml";

/// The address to fetch from: `DECUMA_EXCHANGE_RATES_URL`, `off` (or empty) for none; unset, the
/// ECB's for `serve` and none for `dev` (no outside call from a development or test instance).
pub fn adresse(var: Option<String>, serve: bool) -> Option<String> {
    match var.as_deref().map(str::trim) {
        Some("" | "off") => None,
        Some(u) => Some(u.to_string()),
        None => serve.then(|| EZB.to_string()),
    }
}

/// Fetches the rates once and keeps the days not stored yet. Returns the rates added.
pub async fn abrufen(db: &PgPool, url: &str, jetzt: DateTime<Utc>) -> anyhow::Result<u64> {
    let res = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(30))
        .build()?
        .get(url)
        .send()
        .await?
        .error_for_status()?;
    let kurse = decuma_buchhaltung::waehrung::ezb_xml(&res.text().await?).map_err(anyhow::Error::msg)?;
    let mut neu = 0;
    for (tag, waehrung, kurs) in kurse {
        neu += sqlx::query(
            "insert into referenzkurs (tag, waehrung, kurs, quelle_url, abgerufen_am) values ($1, $2, $3, $4, $5)
             on conflict do nothing",
        )
        .bind(tag)
        .bind(waehrung)
        .bind(kurs)
        .bind(url)
        .bind(jetzt)
        .execute(db)
        .await?
        .rows_affected();
    }
    Ok(neu)
}

/// The job of `serve`: a fetch at the start and every six hours (the ECB publishes around 16:00
/// CET on its working days). A failure is logged and waits for the next round.
pub fn job(app: crate::App, url: String) -> decuma_commands::BoxFuture<'static, ()> {
    Box::pin(async move {
        let mut t = tokio::time::interval(std::time::Duration::from_secs(6 * 3600));
        loop {
            t.tick().await;
            match abrufen(&app.exec.pool, &url, app.exec.clock.now()).await {
                Ok(n) => tracing::info!(neu = n, "reference rates fetched"),
                Err(e) => {
                    tracing::warn!(error = %e, %url, "reference rates not fetched; a day without a rate asks for it")
                }
            }
        }
    })
}
