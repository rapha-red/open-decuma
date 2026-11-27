// SPDX-License-Identifier: Apache-2.0
//! Signs in to a local instance started with `decuma dev --seed muster-gmbh` and prints the
//! Journal totals of each Mandant.
//!
//!     DECUMA_URL=http://127.0.0.1:<port> cargo run -p decuma-sdk --example muster

use decuma_sdk::{Client, types};

#[tokio::main]
async fn main() -> Result<(), decuma_sdk::Error> {
    let url = std::env::var("DECUMA_URL").unwrap_or_else(|_| "http://127.0.0.1:8080".into());
    let anmeldung = types::AnmeldenPayload {
        email: "erika.muster@example.com".into(),
        password: "muster-passwort-2026".into(), // leakguard: allow (password of the synthetic seed)
        code: None,
    };
    let sitzung = Client::new(&url)
        .session_sign_in(&anmeldung, &Default::default())
        .await?;
    let client = Client::new(&url).token(sitzung.value.token);
    for m in client.mandant_list(&Default::default()).await?.value.rows {
        let journal = client
            .clone()
            .mandant(m.mandant_id)
            .journal_list(&Default::default())
            .await?;
        println!(
            "{}: {} Buchungen, Soll {} Haben {}",
            m.display_name, journal.total, journal.soll, journal.haben
        );
    }
    Ok(())
}
