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
| `GET /` and static files | the embedded app (`app/dist`); `Content-Security-Policy: default-src 'self'; img-src 'self' data: blob:; frame-src 'self' blob:; style-src 'self' 'unsafe-inline'; frame-ancestors 'none'; base-uri 'none'`; files under `assets/` are cached as immutable, everything else `no-cache`; without a build of the app `/` is a one-line placeholder |
| `GET /health` | `{status, time}` |
| `GET /v1/openapi.json` | the OpenAPI document of this instance |
| `GET /v1/dateien/{ref}` | download of a file reference (`download_url` of `mandant.exportieren`). Same credentials and headers as a Mandant query (`X-Decuma-Client: web`, the cookie, `Decuma-Mandant`); the app fetches it and saves the blob. Bound to the session or key that asked for it; expires at `gueltig_bis`. |
| `POST /v1/dateien` and `GET /v1/dateien/{hash}` | upload and download of a Beleg's file (section Books 1) |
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

## Books 1

Eingang, Belege, capture, Journal, Kontenplan, Steuerschlüssel and Kategorien (issue #113, ADR 0024). Every name below is Mandant-scoped unless marked "public". Amounts are decimal strings (`"119.00"`), dates `YYYY-MM-DD` (days in the installation's time zone), ids UUIDs. Every Command and query of the Journal, the capture and the Vorgang refuses a Mandant without a Betrieb (a "Privat" Mandant) with `not_allowed`; such a Mandant uses only `datei.ablegen`, `beleg.einliefern`, `beleg.lesen`, `belege.liste`, `belege.zip_exportieren` and the file routes. `betrieb_id` is optional everywhere: without it the Mandant's only Betrieb is meant; with several Betriebe it is required (`validation`).

### Files: upload and download

| Route or name | Payload or body | Result and refusals |
|---|---|---|
| `POST /v1/dateien` (route) | the raw bytes of one file; `Content-Type` its media type; same credentials and headers as a Mandant Command | `{hash, groesse, medientyp}`: the file stored unchanged in the Belegablage (the route runs `datei.ablegen`, so it is logged). `validation` for a type that is not accepted or does not match the content (`detail` names the accepted types) and for a file over the limit (`detail` names the limit); nothing is stored |
| `datei.ablegen` | `{medientyp, inhalt}` (`inhalt` base64; for CLI, MCP and agents) | as the route. `inhalt` is not written to the Command-Log; the hash in the result is |
| `GET /v1/dateien/{hash}` (route) | `hash` = SHA-256 hex of a stored file of the Mandant | the original bytes with their media type; the hash is verified on the way out (`internal` on a mismatch, nothing served); `not_found` for a hash the Mandant does not have |
| `belege.zip_exportieren` | `{}` | `{download_url, gueltig_bis}` like `mandant.exportieren`: a ZIP of the original files of every Beleg (`<beleg nummer>/<seite>-<hash>`), the "Originaldateien (ZIP)" of the export menu |

Accepted: `application/pdf`, `image/jpeg`, `image/png`, `image/webp`, `image/heic`; 25 MB per file; 20 pages per Beleg. Configuration: `DECUMA_BELEG_TYPEN` (comma-separated), `DECUMA_BELEG_MAX_MB`, `DECUMA_BELEG_MAX_SEITEN`.

### Eingang, Beleg, Vorgang

`beleg.einliefern` turns stored files into one Beleg; the scanning view calls it once per Beleg after "Fertig" ("Als getrennte Belege": one call per file).

| Name | Payload | Result and refusals |
|---|---|---|
| `beleg.einliefern` (idempotent) | `{seiten: [hash, ...], kanal?: "app" \| "api", betrieb_id?}`; `seiten` in page order, 1 to 20 | `{einlieferung_id, beleg_id, vorgang_id, dublette_von, zustand, belegdaten}`. With the duplicates setting `ablehnen` and the same pages in the same order already there, `beleg_id` and `vorgang_id` are the existing ones; with `zulassen` a new Beleg is created and `dublette_von` names the earlier one. Warning `dublette` (names the existing Beleg) in both cases. `belegdaten` is the reading of the OCR port (null without a provider). `zustand` of the Vorgang: `neu` (unread), `gelesen`, `vorgeschlagen`, `rueckfrage` (content duplicate). `vorgang_id` and `zustand` are null for a Mandant without Betrieb. The same `Idempotency-Key` returns the first result without a new Einlieferung. `validation`: unknown hash, no pages, more than 20 |
| `eingang.einstellungen` (query) | `{}` | `{dubletten: "ablehnen" \| "zulassen"}` (default `ablehnen`) |
| `eingang.einstellungen_setzen` | `{dubletten}` | as the query |
| `eingang.liste` (query) | `Listenabfrage` | `Liste` of `Vorgangszeile`; text `zeile`; date `erstellt_am`; categorical `zustand`; sortable `erstellt_am`, `betrag`, `zustand`; CSV yes |
| `eingang.zaehler` (query) | `{}` | `{offen, rueckfragen}`: Vorgänge neither `gebucht` nor `erledigt_ohne_buchung`, and of those the ones with an open Rückfrage (the count in the navigation, amber when `rueckfragen > 0`) |
| `vorgang.lesen` (query) | `{vorgang_id}` | `Vorgang` |
| `beleg.lesen` (query) | `{beleg_id}` | `Beleg` |
| `belege.liste` (query) | `Listenabfrage` | `Liste` of `Belegzeile`; text `aussteller`, `rechnungsnummer`, `nummer`; date `eingang_am`; categorical `status` (`gebucht`, `ohne_buchung`, `erledigt`, `abgelegt`) and `belegart`; sortable `eingang_am`, `belegdatum`, `brutto`, `nummer`; CSV yes. The tab "Ohne Buchung" is `filter: {status: ["ohne_buchung"]}` |
| `belegdaten.korrigieren` | `{beleg_id, belegdaten: BelegdatenEingabe, korrektur_buchen?: bool}`; Begründung in the envelope (`begruendung`) | `{belegdaten_id, storno_id, buchung_id}`: a new Belegdaten record (the earlier stays readable). On a gebuchter Vorgang it is refused with `conflict` (the Korrektur must be confirmed) unless `korrektur_buchen: true`; then it also posts the Storno and the new Buchung from the corrected values with the Kategorien and "Wie bezahlt?" of the booked capture (`storno_id`, `buchung_id` set, else null) |
| `vorgang.ohne_buchung_erledigen` | `{vorgang_id, grund, notiz?}`; `grund`: `kein_geschaeftsvorfall`, `privat`, `doppelt`, `kein_beleg`, `sonstiges` (`notiz` required with `sonstiges`) | `{vorgang_id, zustand: "erledigt_ohne_buchung"}` ("Nicht relevant", "Ohne Buchung erledigen"). `validation` without `grund`; `conflict` on a gebuchter Vorgang (korrigieren first) |
| `beleg.zuordnen` | `{beleg_id, buchung_id}` | `{beleg_id, buchung_id}`: the Beleg becomes further evidence of the Buchung ("Zu einer Buchung hinzufügen"); its own Vorgang is closed `erledigt_ohne_buchung` with grund `weiterer_beleg`. No second Buchung |
| `beleg.zusammenfuehren` | `{beleg_ids: [a, b, ...]}` (2 or more, in page order) | `{beleg_id, vorgang_id}`: a new Beleg with the pages of all, naming those it replaces (`ersetzt`); both stay, their Vorgänge are closed with grund `zusammengefuehrt`. `conflict` when one is booked |
| `rueckfrage.beantworten` | `{rueckfrage_id, antwort}`; `antwort` one of the Rückfrage's `antworten[].code` | `{rueckfrage_id, vorgang_id, zustand, buchung_id}`. For "Ist das derselbe Beleg?": `derselbe` closes the Vorgang `erledigt_ohne_buchung` (grund `doppelt`); `nicht_derselbe` returns it to `vorgeschlagen` and books at once when the Vorschlag is complete (`buchung_id` set; the toast "Rückgängig" is `buchung.stornieren`), else to `gelesen` or `neu`. `conflict` when the Rückfrage is not `offen` |
| `rueckfrage.zurueckziehen` | `{rueckfrage_id}` | `{rueckfrage_id, vorgang_id, zustand: "zurueckgezogen"}` |

Shapes:

- `Feld<T>` = `{wert: T, zustand: "gelesen" | "bitte_pruefen"}`.
- `Belegdaten` (one record) = `{id, beleg_id, quelle: "person" | "port" | "struktur", erfasst_von (Actor), erfasst_am, begruendung, ersetzt (id of the record it corrects, or null), felder}`, with `felder` = `{belegart?: Feld<Belegart>, aussteller?: Feld<string>, belegdatum?: Feld<date>, leistungsdatum?: Feld<date>, rechnungsnummer?: Feld<string>, brutto?: Feld<decimal>, zeilen?: [{kategorie?: Feld<string>, netto?: Feld<decimal>, steuersatz?: Feld<decimal>, steuer?: Feld<decimal>, brutto?: Feld<decimal>}]}`. A field absent from `felder` was not read.
- `BelegdatenEingabe` (what a person or caller types) = `{belegart?, aussteller?, belegdatum?, leistungsdatum?, rechnungsnummer?, rechnung_erhalten_am?, brutto?, zeilen?: [{kategorie?, netto?, steuersatz?, steuer?, brutto?}]}` with plain values; stored with `zustand: "gelesen"`. `rechnung_erhalten_am` (the day the invoice reached the Unternehmer) is kept with the capture, not in the record; a Vorsteuer key needs it when Belegdatum and Eingang in Decuma lie in different months.
- `Belegart`: `rechnung`, `kleinbetragsrechnung`, `fahrausweis`, `vertrag`, `sonstiges`; an Eigenbeleg has `eigenbeleg`.
- `Beleg` = `{beleg_id, nummer, identitaet, eingang_am, seiten: [{hash, medientyp, groesse}], eigenbeleg: Eigenbeleg | null, dublette_von, ersetzt: [beleg_id], vorgang_id, belegdaten: Belegdaten | null (the current record), verlauf: [Belegdaten] (newest first), buchungen: [buchung_id]}`; `identitaet` is the SHA-256 over the ordered page hashes.
- `Eigenbeleg` = `{nummer, datum, betrag, empfaenger, zweck, aussteller, begruendung}`, written by the product; `aussteller` names the Actor.
- `Vorgang` = `{vorgang_id, zustand, erstellt_am, erstellt_von (Actor), belege: [Beleg] (its own and the further Belege of its Buchungen), vorschlag: Vorschlag | null, rueckfragen: [Rueckfrage], buchungen: [{buchung_id, nummer, storno_id}], gebucht_von (Actor or null), gebucht_am, erledigt: {grund, notiz} | null (`grund` also `weiterer_beleg` and `zusammengefuehrt`), naechster_schritt: {code, text}}`; `naechster_schritt.code`: `erfassen` (neu), `pruefen` (gelesen), `buchen` (vorgeschlagen), `beantworten` (rueckfrage), `korrigieren` (gebucht), `keiner`.
- `Vorschlag` = `{satz, erfassung: Erfassung}`: `satz` is the sentence; "Passt, buchen" sends `erfassung` (with the person's changes and "Wie bezahlt?") to `buchung.erfassen`. Konto and Steuerschlüssel of each line follow from its Kategorie (`kategorie.liste`) for the Profi-Ansicht.
- `Rueckfrage` = `{rueckfrage_id, art, frage, antworten: [{code, text}], zustand: "offen" | "beantwortet" | "zurueckgezogen", antwort, andere_beleg_id}`; `art` `dublette_inhalt` ("Ist das derselbe Beleg?"; `andere_beleg_id` is the other document for the side-by-side view).
- `Vorgangszeile` = `{vorgang_id, zustand, zeile, betrag, naechster_schritt, erstellt_am, rueckfrage_offen, beleg_ids, erstellt_von}`; `zeile` is one line (Aussteller and Belegdatum, or "Beleg vom <Eingang>").
- `Belegzeile` = `{beleg_id, nummer, eingang_am, belegart, aussteller, belegdatum, rechnungsnummer, brutto, status, warum_offen, naechste_schritte: [code], vorgang_id, buchung_ids}` ("Buchen": `buchung.erfassen`; "Zu einer Buchung hinzufügen": `beleg.zuordnen`; "Nicht relevant": `vorgang.ohne_buchung_erledigen`); `warum_offen` for `ohne_buchung`: `noch_nicht_erfasst`, `rueckfrage_offen`, `vorschlag_wartet`; `naechste_schritte` codes `buchen`, `zuordnen`, `nicht_relevant`.

### Capture and Journal

| Name | Payload | Result and refusals |
|---|---|---|
| `buchung.erfassen` (idempotent) | `Erfassung` | `{buchung_id, nummer, vorgang_id, beleg_id, belegdaten_id, rueckfrage_id}`: the Vorgang (created if absent), the Belegdaten record and the Buchung. A duplicate by content is not booked: `buchung_id` and `nummer` are null and `rueckfrage_id` names the Rückfrage "Ist das derselbe Beleg?" (the capture waits as the Vorschlag). Warnings `betrag_weicht_vom_beleg_ab`, `betraege_unstimmig`, `gegenkonto_fehlt`, `zeitraum_bereits_gemeldet`, `meldezeitraum_nicht_belegt`. Refusals below |
| `buchung.buchen` (idempotent) | `ManuelleBuchung` | `{buchung_id, nummer}`: the manual Buchung of the Profi-Ansicht (the form is the Entwurf; it becomes a Buchung by this Command) |
| `buchung.stornieren` (idempotent) | `{buchung_id}` (Begründung in the envelope) | `{storno_id, nummer, vorgang_id, vorgang_zustand}`: the full reversal as a Buchung of its own; its Vorgang returns to the state before the Buchung ("Rückgängig"). `conflict` for a second Storno (`detail` names the Storno's number) and for reversing a Storno |
| `buchung.korrigieren` (idempotent) | `{buchung_id, neu: {buchung: ManuelleBuchung} \| {erfassung: Erfassung}}` | `{storno_id, buchung_id}`: Storno and replacement in one transaction; when the replacement is refused nothing is written |
| `buchung.lesen` (query) | `{buchung_id}` | `Buchung` |
| `journal.liste` (query) | `Listenabfrage` | `Liste` of `Buchung` (each row also carries `konto`, the list of its Konten, and `suchtext`) plus `{soll, haben, saldo}` over every filtered row (the footer; with `filter.konto` the sums of those Konten's lines). Text over `text`, amounts, Beleg numbers and Rechnungsnummern; date `datum`; categorical `konto` (any line), `betrieb_id`, `art` (`buchung`, `storno`); sortable `nummer`, `datum`; CSV yes (one row per Buchungszeile) |
| `kontenplan.lesen` (query) | `{betrieb_id?, bis?}` | `{kontenrahmen: {kennung, gueltig_ab, quelle_url, abgerufen_am, verifikation}, klassen: [{klasse, bezeichnung, saldo, konten: [Konto]}]}`; balances up to `bis` (default today), Soll minus Haben |
| `konto.blatt` (query) | `{konto, betrieb_id?, von?, bis?}` | `{konto: Konto, anfangssaldo, zeilen: [{buchung_id, nummer, datum, text, gegenkonten, soll, haben, saldo, beleg_ids}], endsaldo}`: the account sheet with the running balance |
| `konto.anlegen` | `{betrieb_id?, nummer, art, bezeichnung}` | `Konto`. `conflict`: the number is a Konto of the Kontenrahmen or exists; `validation`: not four digits, or outside the Kontenklasse of its `art` |
| `steuerschluessel.gueltig` (query, public) | `{datum}` | `{version, eintraege: [Steuerschluessel]}`: the keys valid on the day, with label and source |
| `kategorie.liste` (query, public) | `{datum, richtung?: "ausgabe" \| "einnahme"}` | `{version, eintraege: [Kategorie]}` |

Shapes:

- `Erfassung` = `{beleg_id?, eigenbeleg?: {begruendung, empfaenger, zweck}, vorgang_id?, betrieb_id?, belegdaten: BelegdatenEingabe, erstattung?: bool, bezahlt?: "noch_offen" | "bank" | "bar" | "privat_ausgelegt", text?}`. Exactly one of `beleg_id` (a document) and `eigenbeleg` (manual entry without a document; the product writes the Eigenbeleg with number, date, amount, recipient, purpose, author and Begründung). `belegdaten.belegdatum` is required. Every `zeilen[]` needs `kategorie`, one of `netto` and `brutto`, and `steuersatz` where the Kategorie has more than one Steuerschlüssel; `steuer` is computed to the cent (kaufmännisch gerundet) per invoice and rate: lines of the Beleg with the same key share the tax of their sum (Abschnitt 14.5 Abs. 20 UStAE). A typed `steuer` must equal that amount on own turnover and on tax the recipient owes; for Vorsteuer a lower typed amount is taken as stated, a higher one refused. A line may carry `steuerschluessel` (Profi-Ansicht) to override the Kategorie's key. `erstattung: true` books the opposite sign, for keys without a Meldezeitraum only (the period of a refund is the day of the repayment, which the capture does not record). Without `bezahlt` the Buchung goes against Verbindlichkeiten (ausgabe) or Forderungen (einnahme) with the warning `gegenkonto_fehlt`.
- `ManuelleBuchung` = `{betrieb_id?, datum, text, zeilen: [{konto, seite: "soll" | "haben", betrag, steuerschluessel?, betrag_ist?: "netto" | "brutto", steuer?, vorsteuer_abziehbar?: bool}], belege?: [beleg_id], eigenbeleg?: {begruendung, empfaenger, zweck}, leistungsdatum?, rechnung_erhalten_am?, vorgang_id?}`. A line with a `steuerschluessel` is a base line: the handler adds the tax lines (Umsatzsteuer, Vorsteuer, both for reverse charge and Erwerb unless `vorsteuer_abziehbar: false`); the caller never names a tax Konto. Soll must equal Haben after that.
- `Buchung` = `{buchung_id, betrieb_id, nummer, datum, text, art: "buchung" | "storno", storno_von, storniert_durch, korrektur_von, korrigiert_durch, zeilen: [Buchungszeile], belege: [{beleg_id, nummer, rechnungsnummer}], vorgang_id, erstellt_am, actor, begruendung, soll, haben}`; `actor` and `begruendung` come from the Command-Log.
- `Buchungszeile` = `{pos, konto, konto_bezeichnung, seite, betrag, steuerschluessel, steuerschluessel_version, rolle: "basis" | "steuer" | "vorsteuer" | "nicht_abziehbar" | null, meldedatum}`; `meldedatum` is the day that decides the Meldezeitraum, by the rule of the key from the Belegdaten (never the Buchung date).
- `Konto` = `{nummer, bezeichnung, klasse, art: "aktiv" | "passiv" | "eigenkapital" | "ertrag" | "aufwand" | "steuer", posten, norm, steuerschluessel, eigenes, nummer_geprueft, quelle_url, abgerufen_am, saldo}`; `nummer_geprueft` false: only the range of the number is documented.
- `Steuerschluessel` = `{schluessel, bezeichnung, richtung: "ausgang" | "eingang", satz, behandlung, steuer_schuldet: "leistender" | "empfaenger" | null, konto_steuer, konto_vorsteuer, vorsteuer: bool, erklaerung_auch_kleinunternehmer, hinweis, meldezeitraum: "leistung" | "leistung_und_rechnung" | "rechnung_spaetestens_folgemonat" | "keine" | "nicht_belegt", anzahlung_bei_zahlung: bool, zusammenfassende_meldung: bool, eigenbeleg_zulaessig: bool, norm, quelle_url, abgerufen_am}`.
- `Kategorie` = `{schluessel, satz, richtung, konto, steuerschluessel: {"<satz>": schluessel}, kb, quelle_url, abgerufen_am}`; `satz` is the sentence the user sees; `konto` and `steuerschluessel` only in the Profi-Ansicht.

Refusals (`detail` and `next_step` in German and English):

| Case | Code | `next_step` |
|---|---|---|
| Soll unequal Haben (`detail` names the difference and the side that is short) | `validation` | the side to correct |
| A Buchung without `belege` or `eigenbeleg` | `validation` | "Beleg angeben oder Eigenbeleg mit Begründung erstellen" |
| A Steuerschlüssel the kind of Beleg does not allow (a Vorsteuer key on an Eigenbeleg) | `validation` | lists the allowed keys |
| An Eigenbeleg without `begruendung` | `validation` | |
| A second Storno of a Buchung | `conflict` | names the Storno |
| A Journal, capture or Vorgang Command for a Mandant without a Betrieb | `not_allowed` | |
| A Kategorie or Steuerschlüssel not valid on the day; a Kategorie with several rates and no `steuersatz` | `validation` | lists what is valid |
| A date that decides the Meldezeitraum is missing (also `rechnung_erhalten_am`, see `BelegdatenEingabe`); an Eigenbeleg is no invoice and never supplies the Leistungsdatum | `validation` | the field to enter |
| A typed tax that does not fit the rate (see `Erfassung`) | `validation` | leave it out or correct it |
| A key the Umsatzsteuer status of the day excludes: a Kleinunternehmer uses only keys without Vorsteuer and the § 13b and Erwerb keys (booked without deduction); Istversteuerung refuses own turnover with tax | `validation` | |
| `erstattung` with a key that has a Meldezeitraum; paid (`bank`, `bar`, `privat_ausgelegt`) before a Leistungsdatum after today (Anzahlung) | `validation` | |

Warnings (`warnungen`, never blocking; the app shows each beside its field): `betrag_weicht_vom_beleg_ab` (an amount differs from the Belegdaten read by the port; `text` names the field and both values), `betraege_unstimmig` (net, tax and gross do not fit each other or the rate), `gegenkonto_fehlt`, `zeitraum_bereits_gemeldet` (a hook Filing 1 fills; not raised yet), `meldezeitraum_nicht_belegt` (a key whose reporting period no source settles; the line carries no `meldedatum`), `dublette`.

### Readiness

`mandant.bereitschaft` gains `abzugeben` and `grund`: `[{meldung, abzugeben, grund, bereit, fehlend, naechster_schritt}]`. `abzugeben: false`, with `grund` (one sentence, also in `naechster_schritt`) and an empty `fehlend`, for a Mandant without a Betrieb (no Unternehmer, § 2 Abs. 1 UStG) and for a Kleinunternehmer (§ 19 Abs. 1 Satz 2 UStG), unless the Journal holds tax under § 13b Abs. 5 UStG or for an innergemeinschaftlicher Erwerb (§ 18 Abs. 4a UStG; then `abzugeben: true` and `grund` says so).

### Dev only

| Route | Use |
|---|---|
| `PUT /dev/lesung/{hash}` | `DECUMA_LESUNG=fake decuma dev`: the answer of the OCR fake for a Beleg whose first page has this hash, `{felder}` in the shape of `Belegdaten.felder` |
| `GET /dev/lesung` | the readings the fake gave, oldest first: `[{hash, felder}]` |

## Books 2: bank import

Bankkonten, mapping profiles, the import of bank statement files and the delivery of Bankumsätze through the API (issue #115, first block; ADR 0027). Mandant-scoped; every name refuses a Mandant without a Betrieb with `not_allowed`. Amounts are decimal strings with sign where they are Bankumsätze (`"-200.00"` is a debit), dates `YYYY-MM-DD`.

### Bankkonto and mapping profile

| Name | Payload | Result and refusals |
|---|---|---|
| `bankkonto.anlegen` | `{betrieb_id?, name, iban, konto?, anfangssaldo, eroeffnet_am}`; `konto` a Konto of the Kontenplan of kind `aktiv` (default `1800`); `anfangssaldo` the balance at the start of `eroeffnet_am` | `Bankkonto`. `conflict`: an open Bankkonto with this IBAN exists; `validation`: IBAN not of the form two letters, two characters, 11 to 30 letters or digits; Konto unknown or not `aktiv` |
| `bankkonto.aendern` | `{bankkonto_id, name?, iban?, konto?, profil_id?, anfangssaldo?, eroeffnet_am?}` | `Bankkonto`. `conflict` for `anfangssaldo` or `eroeffnet_am` once a Bankumsatz exists, and for a closed Bankkonto |
| `bankkonto.schliessen` | `{bankkonto_id, geschlossen_am}` | `Bankkonto`. Lines booked after `geschlossen_am` are refused from then on (`conflict`). `conflict` when closed already |
| `bankkonto.liste` (query) | `{}` | `{bankkonten: [Bankkonto], wege: [{code, text}]}`; `wege` are the ways bank data arrives in this build: `datei_import` and `api`. Konto > Unternehmen > Bank shows exactly these |
| `bankprofil.liste` (query) | `{}` | `[Bankprofil]`: the example profile shipped with the build (`beispiel: true`, fixed id) first, then the Mandant's own |
| `bankprofil.anlegen` | `{name, profil: Profil}` | `Bankprofil`. "Kopieren" is `bankprofil.anlegen` with the `profil` of another one. `validation`: a column number below 1, an unknown format |
| `bankprofil.aendern` | `{profil_id, name?, profil?}` | `Bankprofil`. `conflict` for the example profile (copy it first) |

Shapes:

- `Bankkonto` = `{bankkonto_id, betrieb_id, name, iban, konto, anfangssaldo, eroeffnet_am, profil_id, geschlossen_am, saldo: Saldo}`; `saldo` is the balance after the last Bankumsatz held (`datum` its booking day; `eroeffnet_am` and `anfangssaldo` while there is none); `profil_id` the profile remembered for CSV files.
- `Saldo` = `{betrag, datum}`.
- `Bankprofil` = `{profil_id, name, beispiel, profil: Profil}`.
- `Profil` = `{trennzeichen, kodierung: "utf-8" | "iso-8859-1", kopfzeilen, fusszeilen, datumsformat: "TT.MM.JJJJ" | "JJJJ-MM-TT" | "TT.MM.JJ", dezimaltrenner: "," | ".", tausendertrenner?, spalten: {buchungstag, valuta?, betrag, saldo, name?, iban?, verwendungszweck?}, vorzeichen: {art: "im_betrag"} | {art: "kennzeichen", spalte, soll, haben}}`. Columns count from 1. `kopfzeilen` and `fusszeilen` are lines skipped at the start and the end. `saldo` is the column with the balance after each line: a CSV file names no opening and closing balance otherwise, and the continuity check needs them. Rows may run oldest or newest first.

### Import and delivery

| Name | Payload | Result and refusals |
|---|---|---|
| `bankdatei.importieren` (idempotent) | `{bankkonto_id, inhalt, profil_id?}`; `inhalt` the file, base64 (not written to the Command-Log); `profil_id` for a CSV file, remembered on the Bankkonto when the import succeeds | `Import`. The file is stored unchanged, recorded as an Einlieferung over the Kanal `datei_import` and kept as a Beleg of the kind `kontoauszug` (status `abgelegt`; the same file again reuses its Beleg). Formats: camt.053.001.08 (by its namespace), MT940 (by `:20:` and `:60F:`/`:60M:`), else CSV by the profile given or remembered |
| `bankumsaetze.einliefern` (idempotent) | `{bankkonto_id, anfangssaldo: Saldo, endsaldo: Saldo, umsaetze: [{buchungstag, valuta?, betrag, name?, iban?, verwendungszweck?, bankreferenz?}]}`; the `Idempotency-Key` header makes a repeated call return the first result | `Import` with `format: "api"`. The delivery is stored as a JSON file and kept as a Beleg like a file; every check below runs the same way |
| `bankumsatz.liste` (query) | `Listenabfrage` | `Liste` of `Bankumsatz`; text `name`, `verwendungszweck`, `iban`; date `buchungstag`; categorical `bankkonto_id`; sortable `buchungstag`, `betrag`, `position`; CSV yes |

- `Import` = `{einlieferung_id, beleg_id, bankkonto_id, format: "camt.053.001.08" | "mt940" | "csv" | "api", zeilen_neu, zeilen_bekannt, anfangssaldo: Saldo, endsaldo: Saldo, saldo: Saldo, umsatz_ids}`: `anfangssaldo` and `endsaldo` as the file states them, `saldo` the Bankkonto after the import. Warning `zeilen_bekannt` (`text` names the count) when lines were there already; they are skipped, so a second import of the same file and an overlapping file add nothing twice.
- `Bankumsatz` = `{umsatz_id, bankkonto_id, einlieferung_id, beleg_id, position, buchungstag, valuta, betrag, name, iban, verwendungszweck, bankreferenz}`: one line, insert-only; `position` the line's place in its file (1, 2, ...); `name` and `iban` of the other side. It shows that money moved, never why.

A line is known when the Bankkonto holds a line with the same booking day, amount and `verwendungszweck` at the same rank among the identical lines of that day (the first, the second, ...): the "position" of the issue, counted per day so that overlapping files match.

Refusals (`detail` and `next_step` in German and English); a refused import stores nothing, not even in part:

| Case | Code | `next_step` |
|---|---|---|
| The opening balance does not continue the balance of the lines held (for the first import: the opening balance of the Bankkonto). `detail` names both balances with their dates and says that this is a rule of the product | `conflict` | "Fehlenden Kontoauszug zuerst importieren ..." (names the days) |
| The lines held for the days of the file lead to another closing balance than the file's | `conflict` | names the days to check |
| The lines of a file do not lead from its opening to its closing balance (also between the statements of one file, and the running balance of a CSV row) | `validation` | load the file from the bank again, unchanged |
| A file in an unknown format, a camt version other than camt.053.001.08 | `validation` | names the formats accepted |
| A CSV file without a profile, or one the profile does not fit (`detail` names the row and column) | `validation` | names the profile to create or adjust (template: the example profile) |
| A file of another account (IBAN), in another currency than EUR, an entry of a camt.053 not `BOOK`, an MT940 reversal mark `RC` or `RD` | `validation` | |
| A line booked before `eroeffnet_am` | `validation` | set the opening balance earlier |
| A line booked after `geschlossen_am` of a closed Bankkonto | `conflict` | |
| An XML file with a DOCTYPE or an entity other than the five of XML: refused, never resolved or fetched | `validation` | |

Bank files are read as data only: nothing in them is executed, resolved or fetched; a text that a spreadsheet would run as a formula keeps its text and gets the apostrophe of the CSV export.
