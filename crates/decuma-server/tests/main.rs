//! The server tests as one binary (one link of decuma-server instead of one per file). One file:
//! `cargo nextest run -p decuma-server -E 'test(/^books::/)'`; `cargo test -p decuma-server --test server books::`.

mod ask;
mod bank;
mod books;
mod books2;
mod books3;
mod books4;
mod common;
mod filing;
mod filing2;
mod foundation;
mod jahresabschluss;
mod jahreserklaerung;
mod lohn;
mod mcp_http;
mod privat;
mod ratenbegrenzung;
mod refusals;
mod reports;
mod setup;
mod startup;
mod surfaces;
mod szenarien;
mod umstieg;
mod verwaltung;
mod work1;
mod wortwahl;
mod zugang;
