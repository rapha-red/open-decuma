# Changelog

All notable changes to OpenDecuma are recorded here. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the project follows [Semantic Versioning](https://semver.org/spec/v2.0.0.html): the REST API under `/v1`, the CLI, the MCP tools and the SDKs change incompatibly only with a new major version.

## [Unreleased]

### Added

- MCP: every Command tool takes the optional argument `idempotency_key`, the same key as the `Idempotency-Key` header over REST (one log, same scope per Mandant, Command and caller), over `/mcp` and `decuma mcp`: a retry with the same key and payload returns the first result with the warning `dublette` and runs nothing again; the same key with another payload is refused with `idempotency_conflict`; an empty, too long or non-ASCII key with `validation`. Without the argument a call behaves as before.
- Belege from an issuer abroad without German tax whose description or a position names an event (Seminar, Messe, Kongress, Konferenz, Workshop, Ticket and the like, also in English) are asked who owes the tax, without a proposal: the organiser (admission to a fair, exhibition, congress or seminar in Germany, § 13b Abs. 6 Nr. 4 UStG, no Kennzahl), the recipient (with the Steuerschlüssel to capture), an event abroad attended on site (no Kennzahl, no § 13b UStG), or none of these (the question on the Kategorie). Without such a word nothing changes (catalog `ustva-rc-veranstaltung-001` to `-005`).
- Inbox setting `invoice_held_from_invoice_date` ("Rechnungen liegen mir in der Regel am Rechnungsdatum vor", on by default; `inbox.settings`, `inbox.set_settings`, migration 0172): a Rechnung captured after the month of its Belegdatum takes the Belegdatum as the day it reached the Unternehmer without a question, recorded as given by the setting; it is still asked where the period of the Vorsteuer with that day is transmitted, where the possible periods lie in two calendar years, or where a provable latest day decides. `invoice_receipt.pending` names the reason (`asked_because`), `inbox.settings` carries a one-time notice (`invoice_held_notice`, dismissed with `invoice_held_notice_seen`), and `beleg.get` shows the day with its period and the earlier day after a change (`receipt_day`). The day the setting gives is the Belegdatum: a Belegdatum corrected later moves it (with the Korrektur; a transmitted new period or two calendar years ask), and a Belegdatum after a proven latest day of possession or after the Eingang is never taken. The protocol of the setting (`invoice_held_log` in `inbox.settings`) holds the default at the creation of a Mandant, the default set by migration 0172 for every Mandant that existed before (author: the system), and each change with person and time; switching it off asks for the days fixed afterwards only.
- Bank picker: the banks' logos instead of initials, copied by the server (`GET /v1/bank_logo?country=&name=`, the same callers as `bank_connection.banks`; only a logo the provider lists, only over https from a public address, no redirect and no proxy, only a raster image (no SVG) up to 256 KiB, kept for a day), so the browser contacts no third party.
- `decuma_server::bank_sync_on`: the `DECUMA_BANK_SYNC` switch, for a build that runs the round of unattended bank reads in a job of its own.
- Belege: a date whose order of day and month the Beleg does not fix is worked through in both readings; where they differ, a person chooses (reading question with each reading and its period, failed check `date_reading_open` on the Voranmeldung of the earliest reading while the tax is owed by the Mandant); a program does not answer, withdraw, book past it on any path or close its case (`needs_human`).
- Kategorien of travel and lodging for 2025 and 2026: rail, local and long-distance bus, taxi, domestic and cross-border flight, rental car, Kilometergeld, Verpflegungspauschale, hotel stay, hotel parking or internet and hotel breakfast (`reise_bahn`, `reise_bus_nah`, `reise_bus_fern`, `reise_taxi`, `reise_flug_inland`, `reise_flug_ausland`, `reise_mietwagen`, `reise_kilometer_pauschale`, `reise_verpflegung_pauschale`, `hotel_uebernachtung`, `hotel_nebenleistung`, `hotel_fruehstueck`), with their Steuerschlüssel and the employees' travel Konten (SKR04 6650, 6660, 6663, 6664, 6668; SKR03 4660, 4666, 4663, 4664, 4668). The rate follows the Beleg where the law makes it depend on the distance or on what is printed: a taxi receipt, a long-distance bus ticket, a flight or a rental car asks for the rate the Beleg shows, a flight preselects no Vorsteuer, and a hotel stay at 19 % or parking at 7 % is asked about instead of corrected. Hotel breakfast is Verpflegung, never Bewirtung (food 7 % and drinks 19 % from 2026, 19 % on both in 2025). Known limitation: the rule data have no traveller, so these Kategorien book the Konten of an employee (the Geschäftsführer of a GmbH included); the own trip of a sole trader or freelancer (Konten 6672 to 6680), a hotel package item, cancellation costs, Kurtaxe, meeting room and dinner have no Kategorie yet, and the employee's reduction of the Verpflegungspauschale for meals provided is not computed. A travel or hotel line over a period counts with its last day, like other services. In the E-Bilanz the new Konten stand on the catch-all of GuV 8 (marked as such) until the mapping table gives them their own position.
- The question whether a line may be an asset names the read position above the expense limit that leaves it without a proposal ("Darin liegt die Position „…“ über 250,00 €."), and its lines carry them as `above_limit` (`{text, net}` each).

### Changed

- Sessions slide: each use extends a session to 30 days from that use (written at most once an hour), and a session ends at the latest 90 days after the sign-in (was: 14 days after the sign-in, used or not). `session.sign_in` returns `ends_at_latest`; `expires_at` is the end if the session is not used before. The browser cookie lives up to that latest end and is `SameSite=Lax` (was `Strict`); as before it counts only on requests with `X-Decuma-Client: web`.
- Switching the second factor off ends the Account's other sessions, as changing the password and switching it on do.
- Step-up: a Command that needs the second factor now needs a code shown in the same session within the last 15 minutes (`STEP_UP_VALIDITY`), not only the factor switched on; otherwise `second_factor_required` with the next step. The new `session.confirm_second_factor` takes a current code of the authenticator app or an unused recovery code and opens these Commands of the session for 15 minutes; a sign-in with the code counts as one. Wrong codes count with those at sign-in: after 10 in an hour no code is checked, at sign-in or here, from any address, until the hour has passed (`not_allowed`, the session stays); the Command is rate-limited per session like the sign-in. The app asks for the code at that moment and repeats the step.
- `bank_connection.start`, `bank_connection.complete`, `access.invite`, `access.set_permissions`, `access.revoke` and `submission.release` need the same step-up in a person's session. An API-Schlüssel keeps its own rules for them.
- Web app: when the bank sends the person back after the code has expired and the code prompt is cancelled, "Mit Code fortsetzen" completes the Bankzugang with the bank's answer kept in the page.

### Fixed

- Voranmeldung: a bank line booked gross as an expense whose invoice follows (`bank_transaction.clarify` `beleg_folgt` with a category) is no longer an unresolved Bankumsatz of the period (`open_bank_transactions`, release step `bankumsaetze_bestaetigen`); it stays listed in the notice `invoices_to_follow` until its invoice is captured, and its Vorsteuer follows with the invoice.
- Voranmeldung: the open question how the books of a Bankkonto start (kind `anfangssaldo`, opening balance not booked) no longer counts as an open case (`open_cases`, release step `vorgaenge_bestaetigen`) of a period that begins on or after the day the Bankkonto opens; the opening balance is no Umsatz. It stays open, keeps the bank reconciliation of the year-end checks open, and still holds a period with days before the opening, whose earlier movements are not in the books.
- The question whether a line may be an asset, for a capture by a program: rows whose Kategorie the program chose (which does not count) are a line per rate where each row is one the reading port, the delivered invoice data (an E-Rechnung, whoever delivered it) or a person stored, by rate and amount, so 180 € of paper at 19 % and a 120 € book at 7 % read or delivered as such are two lines under the limit and booked. Rates only the program states count no more than its Kategorie: with no such rows stored, or a row that is none of them, the rows stay one line. The refusal `needs_human` names the rows of the line, its net amount, the limit and what the Beleg is for, quoted and cut at 80 characters ("lines 1 and 2 together (300.00 euro net) of the Beleg \"…\" are above the limit of 250 euro net …").
- Questions on booked cases: every booking of a case withdraws the open questions it answers, as the capture did already: a Buchung by hand, a Beleg added to a Buchung, an issued Rechnung, an opening balance. The Kategorie is answered by the Konto booked, a missing day of the supply by the day booked; the question on the recipient (`empfaenger_weicht_ab`) no booking answers, with or without Vorsteuer (only the capture that checked the recipient closes it). Each withdrawn question carries the Buchung; its Storno opens the question again (the Buchung that booked the case, not a later payment that links its Belege). The Storno of an issued Rechnung keeps when and by whom its case was booked. New Command `question.settle_booked` (the Inhaber only, bound to the digest of the count shown) settles questions left open on cases booked earlier by the same rules; the query `question.count_booked_open` is its dry run, by kind. The Eingang shows the Inhaber an entry to this repair (`#/eingang/bereinigen`) only when it would close a question.
- Web app: some browsers did not send the session cookie from a page they had not opened by a direct navigation (a restored tab, the return from a bank), and the app showed the sign-in although the session was valid.
- Web app: only the instance's answer that the session is not valid leads to the sign-in; an error page of a proxy while the instance restarts no longer breaks the reading of the answer. A first load that fails because the instance is unreachable shows "Verbindung wird wiederhergestellt" and is tried again after 3 s, 10 s, 30 s and then every minute; any other refusal is shown instead of an empty screen.
- Reading: a Beleg read as `sonstiges` that shows a tax rate no longer gets a ready Vorsteuer proposal the capture then refuses. The invoice check runs by its amount as for a Rechnung (above 250 € each missing datum of § 14 Abs. 4 UStG warns `invoice_detail_missing.<datum>`), and the new warning and hold `not_an_invoice` says that Vorsteuer needs an invoice and to correct the kind if the document bills the supply; without a tax rate nothing changes.
- Bank return screen: a Bankzugang that was not set up shows the warnings of `bank_connection.complete` (such as the reason a wrapper of the consent port adds) above "Erneut versuchen".
- Capture quality gate: glare counts only burnt-out patches (a clipped pixel whose neighbours are clipped too), so a clean photo of bright paper with fine print is no longer refused as glare; a burnt-out spot over more than the limit (`max_glare`, unchanged at 2 % of the document) is still refused.
- The question whether a line may be an asset: on a Beleg of one rate, a read position without a printed rate counts as one of that rate, so an invoice that prints its rate only in the totals still gets the test of each position and the proposal `consumption` when every piece with the incidental costs is at most 250 € net; with several rates such a position still leaves the question without a proposal.
- Unattended bank reads: a database error while reading one Mandant's Bankzugänge is logged with the Mandant and the round goes on with the next Mandant, instead of ending the round for all.
- The question whether a line may be an asset judges the line of one Kategorie and rate, also when it was read as several rows: 220 € + 60 € of Bürobedarf at 19 % is asked (no proposal is released before the answer), with the proposal `consumption` when no position of that rate is read and each row is at most 250 € net; read positions of the rate decide over the rows.
- `port_usage` now forces its row-level security like every other table with a policy (migration 0170); the isolation suite fails on any table that enables it without forcing.
- Unattended bank reads: when ending a Bankzugang past its end fails, the next try follows a day later instead of at every round; a read a counted limit of the installation refuses waits a day as well; without a provider of the consent port only the installation's runner of the reads ends an expired Bankzugang.
- Unattended bank reads: a Bankzugang started with `bank_connection.start` whose account holder never returned from the bank no longer stays `pending`: the next round after its 30 minutes ends it as `bank_connection.complete` ends a late callback (`failed`, reason `timeout`, Event `bank_connection.ended`).
- Unattended bank reads that the installation's policy refuses are now recorded as an attempt: the next one follows a day later instead of at every round, without counting as a failure, and a Bankzugang whose consent has passed its end is still set to expired (without asking the provider).

### Changed (internal)

- German technical identifiers renamed to English (naming policy, ADR 0048): Rust names only, and the internal table `geheimnis` with the trigger function of issued invoices by migration 0171; the REST API, CLI, MCP tools, SDKs and export files are unchanged.

## [1.0.2] - 2026-12-03

### Security

- SECURITY DEFINER functions set an explicit search_path ending in pg_temp (hardening).

### Fixed

- The app offered "Bank verbinden", the bank picker and "Neu verbinden" whenever a consent provider was configured, also on a Mandant where the installation's policy refuses `bank_connection.start`. It now offers them only where `access.commands` names `bank_connection.start` for the caller on the current Mandant. Reading, "Jetzt abrufen" and "Trennen" keep their rules.
- `access.commands` (and with it MCP `tools/list` and the search) named Commands a team member's rights refuse, for example `bank_connection.start` without "Verwalten", or the Commands only the Inhaber runs; the call then failed with `not_allowed`. The open policy's `visible` now applies the same rights and the same "human Inhaber only" check as the call, for persons as it already did for API-Schlüssel, so a team member's list can be shorter than before. A Bankzugang's status line no longer says "Verbinde neu" to a person the app offers no "Neu verbinden".
- A Fachliteratur line whose items are each a complete printed book up to 250 € net, incidental costs included, no longer asks whether it is an asset; shipping within the line counts as incidental cost of every item.
- `Cargo.lock` records `decuma-sdk` 1.0.1, so a build of the release (also with `--locked`) leaves the tree unchanged.

### Added

- `decuma_server::bank_sync_job`: the unattended bank reads as a job that honours `DECUMA_BANK_SYNC`, for a build that overrides `Build::jobs`.

## [1.0.1] - 2026-12-03

### Fixed

- `decuma migrate` refused every database migrated before 1.0.0 (`VersionMismatch(120)`): 1.0.0 had changed a comment in three shipped migrations (0120, 0121, 0151). They are restored byte for byte, and a test now fails when a shipped migration changes. Upgrade from any earlier version straight to 1.0.1; skip 1.0.0 on an existing database.

## [1.0.0] - 2026-12-03

First stable release.

### Added

- Bookkeeping: Journal on SKR03 and SKR04, Belege, bank import (camt.053, MT940, CSV) and reconciliation, Kassenbuch, foreign currency, rules, Fixkosten.
- Invoices: invoices, quotes, recurring invoices, dunning, E-Rechnung with XRechnung and ZUGFeRD.
- Tax: Umsatzsteuer-Voranmeldung, Zusammenfassende Meldung, Lohnsteuer-Anmeldung and the annual returns, each computed from the Journal and released bound to the hash of the values shown.
- Year end: Jahresabschluss, E-Bilanz data, reports, DATEV export, data for the tax audit.
- Payroll: monthly payroll and prepared social insurance reports.
- Team: roles, access for Steuerberater, webhooks, approval policy.
- Developers: REST API with OpenAPI 3.1 under `/v1`, CLI, MCP server (stdio and Streamable HTTP), SDKs for Rust (`decuma-sdk`), TypeScript (`decuma-sdk`) and Python (`decuma`), installed from the repository (not published to the registries yet).
- Self-hosting: one binary with PostgreSQL, Docker Compose and a setup script (`deploy/setup.sh`).

[Unreleased]: https://github.com/rapha-red/open-decuma/compare/v1.0.0...HEAD
[1.0.0]: https://github.com/rapha-red/open-decuma/releases/tag/v1.0.0
