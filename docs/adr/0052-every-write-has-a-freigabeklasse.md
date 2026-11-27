# ADR 0052: Every write Command has a Freigabeklasse; administration is one

Status: accepted (2026-11-27). Amends ADR 0047 (a key with classes ran every Command without a class) and ADR 0020.

## Context

A key with only the class `filing` changed the master data and the IBAN of a Bankkonto: every Command without a Freigabeklasse (master data, Betriebe, Bankkonten, settings, Regeln, webhooks) ran for any key with at least one class. A payment redirected by a changed IBAN is the classic fraud path; least privilege has to hold per class.

## Decision

- **Every write has a class.** A Command of the Mandant that a program can run has a Freigabeklasse. Without one only: exports (`NUR_LESEND`, reading), and the Commands of persons or the installation (`HUMAN_INHABER_ONLY`, `FUER_TEAM`, `RUN_BY` other than `Anyone`), each with its reason at the constant. Guard: `every_write_command_has_a_freigabeklasse_or_is_for_persons` walks the registry.
- **A key runs only the Commands of its classes.** `Richtlinie::decide` refuses a key a Command without a class (`not_allowed`, "only a person runs this Command") and a Command of a class it lacks; `visible` lists only those it can run. Guard: `a_key_runs_only_the_commands_of_its_freigabeklassen` (every class x every Command, at the policy where every surface arrives).
- **New class `administration`** ("Verwaltung"): master data and Rechtsform, Betriebe, persons, Bankkonten and bank profiles (the bank details), inbox and payroll settings, the configuration of an Einkommensteuererklärung, Regeln, automations, webhooks and the inbound channels (inbound webhook, e-mail address: ADR 0030 had scoped them to ledger_write), the Fristen job. It keeps the behaviour these Commands had for everyone but keys: a team member needs Verwalten, a Regel or the Agent asks, and it has no row of the Freigaberichtlinie (`approval_policy.set` refuses one). Bank details are not a stricter class of their own: no key without `administration` reaches them, and a key holding it is a deliberate grant.
- **Work on the records is `ledger_write`**: category proposals, Bescheide and Hinweise, inputs of filings and returns (`filing.set_input`, `input.*`, `tax_return.create`/`.set_section`), the Organkreis answer, the check of the Voranmeldungszeitraum, payroll records (employee, ELStAM, Krankenkasse, Kirchensteuer rate, checklist), and the Prüfvermerk (a Berater's right decides for a person, by name). For a team member these now need the books right instead of Verwalten.
- **Preparing an Einreichung is `submission`** (`antrag.prepare`, `einspruch.prepare`, `formation.prepare_fragebogen`, `submission.prepare`, `.update`, `.record_answer`): a key of that class runs the whole Einreichung; preparing has no row of the Freigaberichtlinie (a key with the class runs it, a Regel never, the Agent asks). For a team member preparing stays Verwalten; the release and "eingereicht am" need the Freigabe right as before.

| Class | Commands formerly without class |
|---|---|
| administration | automation.pause/.resume, bank_account.create/.update/.close, bank_profile.create/.update, betrieb.create/.set_activity/.set_buchfuehrungspflicht_notice, email_inbound.create_address/.set_sender, inbox.set_settings, inbox_webhook.create, legal_form.set, master_data.set/.set_from, person.create, private.set_master_record/.remove_master_record, rule.create/.update/.activate/.pause/.stage_rollback, webhook.create/.update/.activate/.pause/.delete/.rotate_secret, payroll.set_settings, tax_return.configure, notification.check_fristen |
| ledger_write | bank_transaction.propose_category, case.propose_category, bescheid.record/.confirm, notice.record/.adopt/.dismiss/.create_from_beleg, filing.set_input, input.set/.remove, tax_return.create/.set_section, organkreis.answer, voranmeldungszeitraum.check, employee.create/.update/.record_departure, elstam.record, krankenkasse.create, payroll.confirm_kirchensteuer_rate/.record_checklist_step, pruefvermerk.record |
| submission | antrag.prepare, einspruch.prepare, formation.prepare_fragebogen, submission.prepare/.update/.record_answer |
| none (persons) | access.update_profession, api_key.create/.revoke, confirmation.accept/.reject, notification.mark_read, oauth.consent, release.request (`FUER_TEAM`); confirmation.stage (installation) |

## Consequences

Existing keys keep their classes and lose the Commands without a class; a harness that administers needs a key (or an OAuth scope) with `administration`. Nothing is migrated (no keys of users exist yet).

Considered: master data and bank details under `ledger_write` (a bookkeeping key would change the IBAN); a separate class for bank details (no use without administration).
