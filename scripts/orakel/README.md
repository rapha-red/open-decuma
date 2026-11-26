# Oracles: external validators run locally

`e-rechnung-pruefen.sh <file.xml|file.pdf> [...]` checks e-invoice files with the official open validators and prints one line per file: `OK <file>` or `ABGELEHNT <file>: <rule ids>`. Exit 0: all accepted; 1: at least one rejected; 2: setup error (download, checksum, neither `java` nor `docker`).

| Input | Tool (Apache-2.0) | Proves | Does not prove |
|---|---|---|---|
| `*.xml` | KoSIT validator 1.6.3 with the XRechnung validator configuration 2026-08-31 (XRechnung 3.0.2) | XML Schema of UBL 2.1 or CII, the Schematron rules of EN 16931, and the XRechnung rules for a file that declares XRechnung | The tax treatment; acceptance by the buyer's system |
| `*.pdf` | Mustang CLI 2.26.0 (with veraPDF) | PDF/A-3 and the embedded invoice XML against its profile | That the visible page matches the XML |

The verdict of KoSIT is the `<rep:accept>` or `<rep:reject>` inside `<rep:assessment>` of its report; each `<rep:message level="error" code="...">` names a rule. Mustang's verdict is the last `<summary status="valid|invalid"/>`.

The artefacts are downloaded once into `${XDG_CACHE_HOME:-$HOME/.cache}/decuma-orakel` and their pinned SHA-256 is verified on every run; nothing is installed. Without `java` on the PATH the tools run in a throwaway container (`--rm`, `--network none`) of `eclipse-temurin:21-jre-alpine`, pinned by digest; the pull uses an empty `DOCKER_CONFIG`. Pass all files of a run in one call: the first file costs 15 to 30 seconds (JVM start, rule compilation), each further XML about half a second.

The case suite calls it for its format cases of the formats `xrechnung` and `zugferd` when `DECUMA_ORAKEL=1` is set (the local gate sets it when `java` or `docker` is available), else it prints them as skipped. To bump a version: change version, URL and checksum together at the top of the script, then run it on one accepted and one rejected file.

Not here, by design: the official ELSTER library. Its validation without sending and the test transmission are a release gate on a machine with the library and the publisher's credentials; nothing of it enters this repository or an image.

`sepa-pruefen.py <file.xml> [...]` validates SEPA credit transfer files (pain.001.001.09) against the schema of the Deutsche Kreditwirtschaft `pain.001.001.09_GBIC_5.xsd`, fetched from its page "Ergänzende Dokumente" into the cache and pinned by SHA-256; the case suite runs it for the cases `bank-pain001-*` with `DECUMA_ORAKEL=1`, using the interpreter in `DECUMA_ORAKEL_PYTHON` (a virtual environment with `xmlschema`). The schema does not check the character set, slashes in identifiers, control sums or IBAN check digits: the writer checks those itself.

`pap-pruefen.py <Lohnsteuer2026.xml> < inputs.jsonl > outputs.jsonl` is an independent interpreter of the official BMF pseudocode of the Programmablaufplan (Java `BigDecimal` semantics): one JSON object of PAP inputs per line in, the PAP outputs per line out, to compare with `crates/decuma-lohn` (`pap2026::berechnen`). It reads only the public XML (BMF Lohn- und Einkommensteuerrechner, "XML-Pseudocodes"), fetched by hand; the XML is not committed and the script calls no BMF interface. Run with `python3 -I`. Recorded run: `docs/verification.md`, section "Payroll".

`ebilanz-pruefen.sh` checks the frame first (an XBRL instance referencing the GCD entry schema 6.9 and one fiscal entry schema of 6.9; rules `kein-xbrl-instanz`, `einstiegsschema`), because Arelle loads any well-formed XML without a finding; then Arelle with the Calculation Linkbase. Its format cases (`tests/cases/jahresabschluss/format.toml`, files in `tests/fixtures/ebilanz/`) hold one accepted instance and one rejection per rule, so an oracle that accepts or rejects everything fails them. A verdict (about 25 s of Arelle per file) is cached in `~/.cache/decuma-orakel/ebilanz-verdicts` under the hash of the file, the Arelle version, the taxonomy package and the script, so any changed input re-runs; each call ends with `cache: N cached, M validated` and the case runner prints the sum as `oracle cache:`. `DECUMA_ORAKEL_FRISCH=1` validates every file again (before a release).
