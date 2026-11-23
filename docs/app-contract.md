# App contract

What the web app (`app/`) uses of the instance: every Command, query and route, with payload and result. The app is a client of the REST API and nothing else. The OpenAPI document (`openapi/openapi.json`, served at `/v1/openapi.json`) is the authority for the exact schemas; this page names what the app relies on. ADR 0023 records the choices behind it.

## Transport

- `POST /v1/commands/{name}` and `POST /v1/queries/{name}`, body `{"payload": {...}}` (`begruendung` optional).
- Every request of the app carries `X-Decuma-Client: web`. The session cookie is accepted only together with this header, so a foreign page cannot trigger a Command (a request without it is `not_authenticated`).
- `Accept-Language: de` or `en`: the language the app shows. It chooses the language of `detail`, `next_step`, warning `text`, readiness texts and outgoing mail. Without it the Account's stored `sprache` applies, then English.
- `Decuma-Mandant: <uuid>` on every Mandant-scoped call (marked "Mandant" below).
- Session: a successful `sitzung.anmelden` with `X-Decuma-Client: web` sets the cookie `decuma_sitzung` (HttpOnly, SameSite=Strict, Path=/, Secure except under `decuma dev`, Max-Age until the session expires) and leaves `token` out of the body. `sitzung.abmelden`, `sitzung.alle_beenden`, `account.loeschen` and `account.passwort_zuruecksetzen` clear it.
- A refusal is `application/problem+json`: `{type, title, status, code, detail, next_step}`. Codes and statuses: `validation` 422, `not_authenticated` 401, `not_allowed` and `needs_human` 403, `unknown_command` and `not_found` 404, `idempotency_conflict` and `conflict` 409, `internal` 500. The app renders `detail` and `next_step` as they arrive.
- A successful Command may carry `warnungen: [{code, text}]` in its result object.

## Routes besides the registry

| Route | Use |
|---|---|
| `GET /` and static files | the embedded app (`app/dist`); `Content-Security-Policy: default-src 'self'; img-src 'self' data:; style-src 'self' 'unsafe-inline'; frame-ancestors 'none'; base-uri 'none'`; files under `assets/` are cached as immutable, everything else `no-cache`; without a build of the app `/` is a one-line placeholder |
| `GET /health` | `{status, time}` |
| `GET /v1/openapi.json` | the OpenAPI document of this instance |
| `GET /v1/dateien/{ref}` | download of a file reference (`download_url` of `mandant.exportieren`). Same credentials and headers as a Mandant query (`X-Decuma-Client: web`, the cookie, `Decuma-Mandant`); the app fetches it and saves the blob. Bound to the session or key that asked for it; expires at `gueltig_bis`. |
| `GET /dev/post` | `decuma dev` only: the mail sink, `[{an, betreff, text, link}]`, oldest first |
| `PUT /dev/clock` | `decuma dev` only: `{time}` moves the instance clock |

## List queries

`mandant.liste`, `api_schluessel.liste` and `sitzung.liste` take one parameter schema (`Listenabfrage`) and answer one shape (`Liste`):

- Payload, every field optional: `text` (substring, case-insensitive, over the list's text columns), `von` and `bis` (dates `YYYY-MM-DD`, inclusive, over the list's date column), `filter` (`{column: [values]}`, the list's categorical columns), `sortierung` (`column` ascending or `-column` descending), `seite` (from 1, default 1), `pro_seite` (default 50, at most 500), `format` (`json` default, or `csv`).
- Result: `{zeilen: [...], gesamt, alle, seite, pro_seite, csv}`: `zeilen` is the page, `gesamt` the number of rows after the filters, `alle` before them ("n von m"), `csv` with `format: "csv"` every filtered row in the sorted order as CSV text (null otherwise). A technical list refuses `csv` with `validation`.

| List | text | date | categorical | sortable | CSV |
|---|---|---|---|---|---|
| `mandant.liste` | `anzeigename` | `erstellt_am` | `mandantenart` | `anzeigename`, `mandantenart`, `erstellt_am` | yes |
| `api_schluessel.liste` | `bezeichnung` | `erstellt_am` | `status` (`aktiv`, `widerrufen`, `abgelaufen`) | `bezeichnung`, `erstellt_am`, `gueltig_bis` | no |
| `sitzung.liste` | `adresse` | `erstellt_am` | | `erstellt_am`, `laeuft_ab_am` | no |

## Commands and queries

Scope "public" needs no credentials; "Account" needs the session; "Mandant" needs the session and `Decuma-Mandant`.

### Installation (public)

| Name | Payload | Result |
|---|---|---|
| `installation.flags` (query) | `{}` | `[{name, description, on}]`; the open layer declares `eric` |
| `installation.links` (query) | `{}` | `{agb, datenschutz, impressum}`, each a URL or null (unset: hide it) |

### Registration, confirmation, sign-in (public)

| Name | Payload | Result and refusals |
|---|---|---|
| `account.registrieren` | `{email, passwort, anzeigename?}` | `{account_id}`; sends the confirmation mail. `validation`: password rule (at least 12 characters and one character that is neither letter nor digit; `detail` names what is missing); `conflict`: address in use |
| `account.email_bestaetigung_anfordern` | `{email}` | `{ok: true}` whether or not the address exists; throttled silently |
| `account.email_bestaetigen` | `{token}` | `{ok: true}`. `conflict` with `next_step` "neuen Link anfordern": used, expired or unknown link |
| `account.passwort_vergessen` | `{email}` | `{ok: true}` whether or not the address exists; throttled silently |
| `account.passwort_zuruecksetzen` | `{token, neues_passwort}` | `{ok: true}`; ends every session of the Account and confirms the address. `conflict` as above; `validation`: password rule |
| `sitzung.anmelden` | `{email, passwort, code?}` | `{account_id, sitzung_id, laeuft_ab_am}` (plus `token` without the web header). `not_authenticated` "E-Mail oder Passwort stimmt nicht."; `validation` when the second factor is on and `code` is missing (show `#/anmelden/code`); `not_authenticated` for a wrong code; `not_allowed` when throttled. `code` takes the 6-digit code or a recovery code |

Links in the mails: `<public url>/#/registrieren/bestaetigen?token=...` and `<public url>/#/anmelden/passwort/neu?token=...`.

### Account (session)

| Name | Payload | Result and refusals |
|---|---|---|
| `account.lesen` (query) | `{}` | `{account_id, email, anzeigename, sprache, email_bestaetigt, zweiter_faktor_aktiv}`; `sprache` is `de`, `en` or null (not chosen: the browser decides) |
| `account.daten_setzen` | `{anzeigename?, sprache?}` | as `account.lesen` |
| `account.passwort_aendern` | `{passwort, neues_passwort}` | `{ok}`. `not_allowed`: wrong current password |
| `account.zweiter_faktor.einrichten` | `{passwort}` | `{geheimnis, otpauth_url}` |
| `account.zweiter_faktor.bestaetigen` | `{code}` | `{ok}`. `validation`: code does not match |
| `account.wiederherstellungscodes_erzeugen` | `{passwort}` | `{codes: [8 strings]}`, shown once; new codes invalidate the old. `conflict` while the second factor is off |
| `account.zweiter_faktor.ausschalten` | `{passwort}` | `{ok}`; removes the recovery codes. `not_allowed`: wrong password |
| `sitzung.liste` (query) | `Listenabfrage` | `Liste` of `{sitzung_id, erstellt_am, laeuft_ab_am, adresse, diese}` |
| `sitzung.beenden` | `{sitzung_id}` | `{sitzung_id}` |
| `sitzung.abmelden` | `{}` | `{sitzung_id}`; clears the cookie |
| `sitzung.alle_beenden` | `{}` | `{beendet}` (number of sessions); every session including this one; clears the cookie |
| `account.loeschen` | `{passwort}` | `{tombstone, mandanten}`; warning `kein_export` when a Mandant has no export of today; clears the cookie. `not_allowed`: wrong password |
| `mandant.anlegen` | `{anzeigename, mandantenart, personen?, betrieb?}` | `{mandant_id, betrieb_id, personen}`. `not_allowed` with `next_step` "E-Mail-Adresse bestätigen; Link erneut senden" while the address is unconfirmed |
| `mandant.liste` (query) | `Listenabfrage` | `Liste` of `{mandant_id, anzeigename, mandantenart, erstellt_am}` |

`mandantenart`: `juristische_person`, `personengesellschaft`, `natuerliche_person` (one or two `personen: [{vorname, nachname}]`).

### Mandant (session and `Decuma-Mandant`)

| Name | Payload | Result and refusals |
|---|---|---|
| `mandant.lesen` (query) | `{}` | `{mandant_id, anzeigename, mandantenart, steuernummer, ust_idnr, finanzamt, registergericht, registernummer, personen, betriebe}` |
| `mandant.bereitschaft` (query) | `{}` | `[{meldung: "umsatzsteuer_voranmeldung", bereit, fehlend: [{feld, text}], naechster_schritt}]`; `feld` is `steuernummer`, `finanzamt`, `besteuerungsart` or `voranmeldungszeitraum`, in that order; `naechster_schritt` is one sentence (also when nothing is missing) |
| `stammdaten.setzen` | `{anzeigename?, steuernummer?, ust_idnr?, finanzamt?, registergericht?, registernummer?}` | the payload |
| `stammdaten.ab_setzen` | `{gueltig_ab, besteuerungsart?, voranmeldungszeitraum?, kleinunternehmer?, wirtschaftsjahr_beginn_monat?}` | the payload; warning `gilt_ab_in_der_vergangenheit` when a field that has a value already is changed from a date before today. `conflict`: a value from that date exists |
| `stammdaten.gueltig` (query) | `{datum}` | `{datum, besteuerungsart, voranmeldungszeitraum, kleinunternehmer, wirtschaftsjahr_beginn_monat}` |
| `stammdaten.verlauf` (query) | `{}` | `[{feld, gueltig_ab, wert, erfasst_am}]`, newest `gueltig_ab` first per field: the earlier values below a sheet |
| `person.anlegen` | `{vorname, nachname}` | `{id}` |
| `betrieb.anlegen` | `{bezeichnung, person_id}` | `{id}` |
| `api_schluessel.anlegen` | `{bezeichnung, freigabeklassen, gueltig_bis?}` | `{id, token}`; `token` shown once |
| `api_schluessel.liste` (query) | `Listenabfrage` | `Liste` of `{id, bezeichnung, freigabeklassen, gueltig_bis, widerrufen_am, erstellt_am, status}` |
| `api_schluessel.widerrufen` | `{id}` | `{id}` |
| `mandant.exportieren` | `{}` | `{download_url, gueltig_bis}`; `download_url` is a path (`/v1/dateien/<ref>`) valid for 10 minutes for this session. The ZIP: `manifest.json` (SHA-256 per file), `tabellen/<table>.csv` and `.json` for every Mandant table, `verlauf/command_log.jsonl` (the chain), `belege/<sha256>` |
| `mandant.loeschen` | `{passwort}` | `{mandant_id, tombstone}`; warning `kein_export` without an export of today. `not_allowed`: wrong password |

`freigabeklassen`: `ledger_write`, `filing`, `money`, `external_communication`. `besteuerungsart`: `soll`, `ist`. `voranmeldungszeitraum`: `monat`, `quartal`, `befreit`.

After `mandant.loeschen` of the last Mandant the Account stays (`mandant.liste` is empty: onboarding). After `account.loeschen` every session of the Account is gone.

A revoked or expired API-Schlüssel is `not_authenticated` with `next_step` "neuen Schlüssel erstellen".
