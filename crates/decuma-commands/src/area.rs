//! The area of each Command and query: how an MCP client picks a part of the tool list
//! (`/mcp?areas=books,bank`, https://decuma.de/en/docs/self-hosting). An area is a size, never a right: what a caller
//! may call is the Freigaberichtlinie's alone.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Area {
    Core,
    Belege,
    Bank,
    Books,
    Reports,
    Assets,
    Sales,
    Filings,
    YearEnd,
    Payroll,
    Company,
    Administration,
}

/// The one table: the first segment of a name, or a whole name where one differs from its siblings.
const TABLE: &[(Area, &str, &[&str])] = &[
    (
        Area::Core,
        "core",
        &[
            "access.commands",
            "access.mine",
            "access.tools",
            "attention",
            "case",
            "category",
            "command",
            "confirmation",
            "file",
            "frist",
            "history",
            "inbox.count",
            "inbox.list",
            "mandant",
            "question",
            "search",
            "steuerschluessel",
        ],
    ),
    (
        Area::Belege,
        "belege",
        &[
            "beleg",
            "beleg_data",
            "incoming_invoice",
            "invoice_check",
            "invoice_receipt",
            "issuer_answer",
            "check",
        ],
    ),
    (
        Area::Bank,
        "bank",
        &[
            "bank_account",
            "bank_connection",
            "bank_file",
            "bank_import",
            "bank_profile",
            "bank_transaction",
            "cash_book",
            "cash_box",
            "cash_count",
            "payment_provider",
        ],
    ),
    (
        Area::Books,
        "books",
        &[
            "buchung",
            "business_partner",
            "chart_of_accounts",
            "cost_center",
            "datev",
            "exchange_rate",
            "journal",
            "kontenrahmen",
            "konto",
            "open_item",
            "payable",
            "recurring_expense",
            "umsatzsteuer",
            "ust_idnr",
        ],
    ),
    (Area::Reports, "reports", &["report"]),
    (
        Area::Assets,
        "assets",
        &[
            "asset",
            "car",
            "home_office",
            "loan",
            "private",
            "reference_rate",
            "sonderbereich",
            "wertabgabe",
        ],
    ),
    (
        Area::Sales,
        "sales",
        &[
            "credit_note",
            "dunning",
            "dunning_case",
            "dunning_notice",
            "invoice",
            "invoice_details",
            "kleinunternehmer",
            "payment",
            "product",
            "quote",
            "receivable",
            "recurring_invoice",
        ],
    ),
    (
        Area::Filings,
        "filings",
        &[
            "androhung",
            "antrag",
            "bescheid",
            "dauerfristverlaengerung",
            "einspruch",
            "elster",
            "ertragsteuer",
            "est",
            "euer",
            "feststellungserklaerung",
            "filing",
            "form_definition",
            "gewerbesteuererklaerung",
            "input",
            "kapitalertragsteuer_anmeldung",
            "koerperschaftsteuererklaerung",
            "notice",
            "obligation",
            "prefill",
            "pruefvermerk",
            "release",
            "sondervorauszahlung",
            "submission",
            "tax",
            "tax_office",
            "tax_payment",
            "tax_return",
            "umsatzsteuererklaerung",
            "voranmeldungszeitraum",
            "zusammenfassende_meldung",
        ],
    ),
    (
        Area::YearEnd,
        "year_end",
        &[
            "abschlussbuchung",
            "closing",
            "disclosure",
            "ebilanz",
            "eroeffnungsbilanz",
            "jahresabschluss",
            "opening_balance_sheet",
            "opening_ebilanz",
            "verfahrensdokumentation",
            "year",
        ],
    ),
    (
        Area::Payroll,
        "payroll",
        &[
            "contribution_estimate",
            "elstam",
            "employee",
            "entgeltbescheinigung",
            "krankenkasse",
            "lohnkonto",
            "lohnsteuer",
            "lohnsteuer_anmeldung",
            "lohnsteuerbescheinigung",
            "payroll",
            "payroll_document",
            "payroll_run",
            "sv_meldung",
        ],
    ),
    (
        Area::Company,
        "company",
        &[
            "betrieb",
            "distribution",
            "formation",
            "gesellschafter",
            "gesellschafterliste",
            "gesellschaftsvertrag",
            "legal_form",
            "master_data",
            "migration",
            "organkreis",
            "person",
        ],
    ),
    (
        Area::Administration,
        "administration",
        &[
            "access",
            "account",
            "advisor_firm",
            "api_key",
            "approval_policy",
            "auto_booking",
            "automation",
            "delegation",
            "email",
            "email_inbound",
            "event",
            "inbox",
            "inbox_webhook",
            "installation",
            "invitation",
            "notification",
            "oauth",
            "ownership",
            "push",
            "rule",
            "rule_data",
            "schedule",
            "session",
            "team",
            "webhook",
        ],
    ),
];

impl Area {
    pub fn name(self) -> &'static str {
        TABLE.iter().find(|(a, ..)| *a == self).map_or("", |(_, n, _)| n)
    }

    /// The area of `name` in the table.
    pub fn listed(name: &str) -> Option<Area> {
        let has = |x: &str| TABLE.iter().find(|(.., names)| names.contains(&x)).map(|(a, ..)| *a);
        has(name).or_else(|| has(name.split('.').next().unwrap_or_default()))
    }

    /// The area of a Command or query; one an embedding build adds and the table does not know is
    /// core, so a chosen set never hides it; one whose first segment the table knows is in that area.
    pub fn of(name: &str) -> Area {
        Area::listed(name).unwrap_or(Area::Core)
    }

    /// The areas of a comma list; Err with the first unknown name.
    pub fn read(list: &str) -> Result<Vec<Area>, String> {
        list.split(',')
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .map(|n| {
                TABLE
                    .iter()
                    .find(|(_, name, _)| *name == n)
                    .map(|(a, ..)| *a)
                    .ok_or_else(|| n.to_string())
            })
            .collect()
    }

    /// Every area's name, in the table's order.
    pub fn names() -> String {
        TABLE.iter().map(|(_, n, _)| *n).collect::<Vec<_>>().join(", ")
    }

    /// The names of the table, with their area (guards).
    pub fn table() -> impl Iterator<Item = (Area, &'static str)> {
        TABLE
            .iter()
            .flat_map(|(a, _, names)| names.iter().map(move |n| (*a, *n)))
    }
}
