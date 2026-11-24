# ADR 0016: Foundation stack, database roles and local instances

Status: accepted (2026-11-23). Settles the technical choices the earlier ADRs leave open for the foundation.

**Libraries.** axum on tokio for HTTP, sqlx with plain SQL (no compile-time query checking, so a build needs no database), chrono for time, rust_decimal for money (`decuma_core::Betrag`), uuid v4 for ids, clap for the command line, tracing for logs. Typed ids (`MandantId`, `AccountId`) wrap a UUID.

**Clock.** Domain code receives a `decuma_core::Clock`. The workspace `clippy.toml` forbids `chrono::Utc::now`, `chrono::Local::now` and `std::time::SystemTime::now`; the one system clock in `decuma-server` carries an explicit allow, and CI runs clippy with warnings as errors. `decuma dev` uses a clock that stands still at `--clock` (default: the start time) until it is moved with `PUT /dev/clock`, so tests are deterministic. The one exception, in `decuma dev` only: a second-factor code is also accepted at the real time (service `TotpEchtzeit`), since an authenticator app shows the code of the real time while the instance time stands still; `serve` checks codes against its clock alone.

**Roles.** Three roles per PostgreSQL cluster: `decuma_owner` owns the schema and runs `decuma migrate`; `decuma_app` is the login of the server, owns nothing, is no superuser and has no `BYPASSRLS`; `decuma_deletion` cannot log in and owns only the deletion function. `decuma_owner` is a member of `decuma_deletion` so that a migration can hand it the function. The roles are created once per cluster by a superuser (`decuma_store::bootstrap_roles`, which `decuma dev` calls with the role names as passwords). An operator creates them with real passwords:

```sql
create role decuma_owner login password '...';
create role decuma_app login nosuperuser nobypassrls password '...';
create role decuma_deletion nologin nosuperuser nobypassrls;
grant decuma_deletion to decuma_owner;
create database decuma owner decuma_owner;
```

**Settings.** A transaction acts for a Mandant through `set_config('decuma.mandant_id', id, true)` and for an Account through `decuma.account_id`; the policies call `decuma_current_mandant()` and `decuma_current_account()`, which are NULL when unset, so no row matches.

**Table helpers.** Every Mandant table has the column `mandant_id` (the `mandant` table uses it as primary key) and is set up by `select decuma_mandant_table('t')`; Account-scoped tables have `account_id` and use `decuma_account_table`; insert-only tables add `decuma_insert_only`, a trigger that refuses update, delete and truncate unless the current role is `decuma_deletion`. A table carrying `mandant_id` counts as a Mandant table. `crates/decuma-store/tables.toml` lists global tables, insert-only tables and tables the seed leaves empty, each with a reason; the isolation suite (`decuma_store::isolation`) checks the whole catalogue against it and probes every scoped table with a seeded row.

**Deletion.** `decuma_delete(scope, id, actor, at)`, `SECURITY DEFINER` owned by `decuma_deletion`, deletes every row carrying the Mandant's or Account's id from every table that has the column, children before parents along the foreign keys, and writes a tombstone. It refuses an id other than the one set for the transaction. Foreign keys between scoped tables therefore must not cascade: a cascade runs as the table owner and the trigger would refuse it.

**Migrations.** Plain SQL files in `crates/decuma-store/migrations/`, embedded in the binary and applied by `decuma migrate` (sqlx migrator, bookkeeping in `_sqlx_migrations`).

**Pre-release rule data (2026-11-24).** A loaded Regelwerk version never changes, and `serve` refuses to start when a built-in version differs from the one loaded. Before the first release, rule data of 2026 were still edited in place, so a pre-release installation can meet that refusal on upgrade. The operator switch `DECUMA_REGELWERK_ERSETZEN=1` on `decuma migrate` (owner role) replaces each such version in one transaction (the insert-only trigger of `regelwerk_version` is disabled and enabled again inside it) and prints every replaced version as a warning. It refuses, and changes nothing, when any Freigabe of a Meldung was given since the version was loaded: a Freigabe does not record every version its values rest on, so the time is the safe bound. After the release, a correction is a new version with its own `gueltig_ab`; the switch stays for installations upgrading from a pre-release.

**Configuration.** Everything from the environment: `DECUMA_DATABASE_URL` (app role, `serve`), `DECUMA_LISTEN`, `DECUMA_OWNER_DATABASE_URL` (`migrate`), `DECUMA_DEV_POSTGRES_URL` (a superuser of a local PostgreSQL, for `dev` and the tests). The binary keeps no state outside PostgreSQL and object storage.

**Local instance.** `decuma dev` creates a database `decuma_dev_<random>` on the local PostgreSQL, migrates it, optionally loads a seed (`--seed muster-gmbh`, from `tests/fixtures/seeds/`), serves on a free port, prints `address` and `database`, and drops the database on exit unless `--keep` is given. Dev-only routes (`/dev/...`) are added only by `decuma dev`.

Considered: diesel or an ORM (generated schema, against the plain SQL of the architecture); a schema per instance instead of a database (roles and functions are per database anyway, and dropping a database is one statement); a session flag to allow deletes (any connection could set it).
