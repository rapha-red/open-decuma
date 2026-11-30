# ADR 0055: Transmission through ERiC with the Mandant's own certificate

Status: accepted (2026-11-30). Carries out ADR 0009 for its second way; ADR 0015 (flag), 0025 and 0037 (Freigabe) are unchanged.

## Decision

1. **Worker.** `decuma-eric-worker` (own crate) is run one-shot per call: one JSON request on standard input, one JSON answer on standard output. It loads the library of `DECUMA_ERIC_HOME` at run time (`dlopen`, no build dependency). Operations: `version`, `validate` (plausibility only, no certificate, no network), `send` (plausibility, send, print). The certificate is opened from memory, the protocol PDF comes through a callback: neither touches a disk. The library's log goes to the working directory, a fresh private directory (0700) the caller makes and removes after every outcome.
2. **The sender's number** (`DECUMA_ELSTER_HERSTELLER_ID`) is put into the data set by the worker, in memory. The server, the database, hashes and tests only know the placeholder `00000`; the worker replaces the number in every text it answers.
3. **Test and live.** `send` names its mode. `test` requires exactly one Testmerker `700000004` in the transfer header, `live` requires none and the switch of the installation (`DECUMA_ERIC_MODE=live`). The worker checks both again on the text it is about to send. Default: test. `decuma dev` has only the fake.
4. **A test transmission files nothing.** It is recorded as an attempt; the Meldung stays freigegeben and its period is not festgeschrieben. A Freigabe carries at most one accepted attempt, whatever the mode, so a live transmission after a test one needs a Freigabe of its own.
5. **Certificate.** PKCS#12 and PIN are stored with the instance key `DECUMA_SECRET_KEY` (AES-256-GCM, Mandant, kind and id as associated data) in `geheimnis`; `elster_certificate` holds what may be shown (id, fingerprint, times, who, use). One per Mandant. Set and remove are for a human with the password confirmed again and the second factor; the payload fields are secret (placeholder in log and attempts). There is no read.
6. **Who may transmit.** Whoever may run `filing.transmit`; the Freigabe it needs must carry a human Actor on this way, also where an installation lets a policy release.
7. **Attempt before sending.** The intent (`eric_attempt`) is committed in a transaction of its own before the worker starts, the result (`eric_attempt_result`) in another one right after. A row without result, or with result `unknown`, means: it may have left. Nothing is sent for this Meldung again until a person resolved it (`filing.resolve_attempt`: arrived with its Transferticket, or not arrived). An accepted attempt whose Command failed afterwards is taken over by the next call without sending. One advisory lock per certificate fingerprint serialises sending, also across Mandanten; the Command's own lock serialises the Mandant.
8. **Outcome classes.** accepted; rejected (before leaving, by the plausibility check, certificate or PIN, or by the server's answer: the Freigabe stays); unknown (every other code after sending started, a crash, a timeout, an unreadable answer). The list of codes that prove "did not leave" or "refused by the server" is closed; a code not on it is unknown.
9. **Data sets.** One writer per Datenart in `decuma-meldung::elster` (UStVA, ZMDO), golden files, only from the released Meldungsstand plus name and address of the master data. ZMDO never elects the monthly filing (`anzeige`, `widerruf` false).
10. **Duties of the licence** (privacy notice before use, minimum version, logs, no beta) are data (`elster.duties`) with what is missing. The notice text is the operator's (`DECUMA_ERIC_NOTICE_URL`), never copied here; the person confirms it when storing the certificate.

## Threats

| Threat | Countermeasure | Residual |
|---|---|---|
| Certificate or PIN in log, event, export, error, argv, env | secret payload fields, stdin only, redaction test over every table | memory of server and worker during a call; not zeroed everywhere |
| Database theft | AES-GCM with a key outside the database, bound to the row | key and database stolen together |
| Restore or copy of a row to another Mandant | associated data | none known |
| Other Mandant uses the certificate | RLS, isolation suite, one per Mandant | none known |
| Agent or key uploads, removes or releases | human-only, password, second factor; human Freigabe checked again | an agent may start the transmission of what a human released |
| Double filing after crash or timeout | committed intent, closed code list, no automatic retry, human resolution | a person resolves wrongly |
| Test data filed for real | mode in the request, Testmerker checked twice, switch | operator sets live by mistake |
| XML injection through names | escaping; the worker refuses comments, CDATA, DTD | library parser |
| Malicious or broken library | own process, no database access, empty environment, rlimits, no core, not dumpable, timeout | same user id: a separate user or sandbox is the operator's |
| Wrong binary as worker or library | absolute paths from the operator's environment, never from a request | file permissions of the host |
| Flood of worker processes | two at once per server | waiting Commands hold a database connection |
| Leftover logs after the server dies | the worker empties its directory itself | both killed at once |
| Hersteller-ID leak | worker only, replaced in answers, placeholder elsewhere | visible in the worker's environment to the same user |

## Consequences

Rotation of `DECUMA_SECRET_KEY`: remove and store the certificate again (docs/self-hosting.md). Considered: the library in the server (a crash ends the server), a resident worker (secrets live longer), sending from the outbox after commit (the person would not see the answer, and at-least-once delivery is exactly the double filing to avoid), PIN asked per transmission (kept as an open option; an agent could not transmit a released Meldung).
