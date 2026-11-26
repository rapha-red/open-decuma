# ADR 0048: English public names

Status: accepted (2026-11-26). Refines the vocabulary rule of `CLAUDE.md`. Pre-alpha: no compatibility layer, old names are not accepted.

## Context

Command names, fields, event types, codes, env vars and CLI flags were German throughout (`ereignis.holen`, `begruendung`, `pro_seite`, `DECUMA_ABLAGE`). Developers and agents who build on the API, the SDKs, MCP and the CLI read English; the domain itself is German law.

## Decision

- **The public surface is English**: Command and query names (`area.verb`, verb first, singular areas: `invoice.create`, `event.list`, `access.tools`, `command.check`), MCP tool names (the same with `_`), event types (`case.ready`, `buchung.posted`), the request envelope (`rationale`, `warnings`), list fields (`rows`, `total`, `page`, `per_page`), generic payload fields (dates `*_at`/`*_on`, `valid_from`, `amount`, `kind`, `state`, `reason`, ids of renamed concepts such as `case_id`, `rule_id`, `invoice_id`), warning codes, the webhook body (`type`, `data`) and header `Decuma-Signature`, `/v1/files`, `/v1/inbox/{mandant}`, CLI builtins (`download`, `setup-link`, `reset-access`, `check-rule-data`) and flags (`--rationale`, `--out`, `--storage`, `--to`), generic `DECUMA_*` env vars (`DECUMA_STORAGE`, `DECUMA_TIME_ZONE`, `DECUMA_SECRET_KEY`, `DECUMA_READING_*`, `DECUMA_DECISION_*`, `DECUMA_RULE_DATA_REPLACE`), the approval classes `bulk_correction` and `submission`, the SDK cores (`sign_in`, `rows`, `upload`, `file`, `verify_webhook`, `language`).
- **German stays for terms of German law, tax and bookkeeping** without a precise English equivalent, and when in doubt: Mandant, Beleg, Buchung, Storno, Voranmeldung, Kennzahl, Kontenrahmen, Steuerschlüssel, Bescheid, Frist, Einspruch, Antrag, Betrieb, Konto, Gesellschafter, Jahresabschluss, Festschreibung, Kleinunternehmer, Abschlussbuchung, every tax name and form name (`zusammenfassende_meldung`, `lohnsteuer_anmeldung`, `ebilanz`, `euer`). A payload field is renamed only when every word of it is a generic technical word; a field with a domain word keeps its name (`beleg_id`, `kennzahl`, `belegdatum`).
- **Concepts Decuma invented are English**: Vorgang `case`, Eingang `inbox`, Rückfrage `question`, Vorschlag `proposal`, Freigabe `release`, Regel `rule`, Meldung `filing`, Übermittlung `transmission`, Einreichung `submission`, Freigaberichtlinie `approval_policy`.
- **Mechanism**: `scripts/rename/map.json` is the single source; `scripts/rename/apply.py` applies it (dotted names, env vars, codes, and field names through `#[serde(rename)]` on derived types plus JSON key positions); OpenAPI, SDK types and the app client are regenerated. Rust identifiers, DB tables and columns, rule-data keys, enum values other than the approval classes, OpenAPI type names, actor kinds and the hashed formats (Command-Log entry, Meldungsstand) are unchanged; they may follow later.
- **Persisted names**: migrations are edited in place (pre-alpha, the production database is recreated).
- **Texts are not names**: German UI texts and German `detail`/`next_step` texts stay German; a text that quotes a name quotes the new one.
