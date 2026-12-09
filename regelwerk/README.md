# Regelwerk

Rule data of the build: Kontenrahmen, Steuerschlüssel, Formulardefinitionen and Fristen. Every `*.toml` file in this folder is one version of one rule set. The files are embedded in the `decuma` binary and loaded into the table `regelwerk_version` when `decuma serve` or `decuma dev` starts (crate `decuma-regelwerk`, ADR 0019).

Every entry needs its documented primary source (gesetze-im-internet.de, BMF, UStAE, AEAO, ELSTER) and arrives with the ticket that delivers the content. Books 1 (ADR 0024) delivers the Kontenrahmen (`kontenrahmen-skr04`), the Steuerschlüssel (`steuerschluessel-standard`) and the Kategorien (`kategorie-dienstleistung`); the schema of their entries is described at the top of each file and checked by `crates/decuma-buchhaltung/tests/regelwerk.rs`. Filing 1 (ADR 0026) delivers the Fristen of the Umsatzsteuer-Voranmeldung (`frist umsatzsteuer_voranmeldung`) and the statewide public holidays of 2026 and 2027 (`frist feiertage`), checked by the tests of `crates/decuma-mandant/src/fristen.rs`. Books 2 (ADR 0028) delivers the limits of the Kleinunternehmer status (`grenze kleinunternehmer`) and the Steuerschlüssel `KLEINUNTERNEHMER`. Books 3 (ADR 0029) delivers the Basiszinssatz of § 247 BGB (`zins basiszins`). Privat 1 (ADR 0037) delivers the yearly values of the Einkommensteuer (`einkommensteuer veranlagung`, 2025 complete, 2026 as far as stated as law), read by the pure engine `decuma-einkommensteuer` and checked by its case catalog. A synthetic example lives in `tests/fixtures/regelwerk/beispiel/`.

## Format

```toml
art = "frist"                  # kontenrahmen | steuerschluessel | kategorie | formulardefinition | frist | grenze | zins | e_rechnung | ustid | gliederung | bwa | einkommensteuer | lohn | kurs | storno | abschluss
kennung = "beispiel"           # identifies the rule set within its art
gueltig_ab = 2026-01-01        # required
gueltig_bis = 2026-12-31       # optional, inclusive; absent means open-ended

[quelle]                       # primary source of the whole file
url = "https://example.org/..."
abgerufen_am = 2026-01-05      # retrieval date

[verifikation]                 # Verifikationsstatus
quelle = true                  # the source was checked against the content
zweite_ableitung = false       # a second, independent derivation agrees
golden_tests = false           # golden tests cover the content

[[eintrag]]
schluessel = "..."             # required: the Konto, Kennzahl or item this entry describes
# content: the schema per art is defined by the ticket that delivers it

[[eintrag]]
schluessel = "..."
[eintrag.quelle]               # optional: replaces the file's source for this entry (url and abgerufen_am)
url = "https://example.org/..."
abgerufen_am = 2026-01-05
```

## Rules

- `decuma check-rule-data <DIR>` checks a folder and exits 1 with the findings: a file or entry without source URL or retrieval date, a file without `gueltig_ab`, overlapping ranges of the same `art` and `kennung`. The local gate (`scripts/gate.sh`) runs it on this folder.
- A loaded version (`art`, `kennung`, `gueltig_ab`) never changes. If a file changes a version that an installation has already loaded (content, `gueltig_bis`, source or Verifikationsstatus), the start fails. A correction is a new version with its own `gueltig_ab`.
- Name files `<art>-<kennung>-<gueltig_ab>.toml`.
- Temporary entry: a rule of law valid until an end not yet known (a transition "bis zu einem noch zu bestimmenden Zeitpunkt") is an entry with `gilt_bis = "bekanntmachung"` and its own source. Once the end is announced, the next Nachtrag adds `<schluessel>.ende` with the last day (`wert = "YYYY-MM-DD"`, with its source); from the day after, the entry is not read (`decuma_lohn::werte::Werte::am`). Nothing is superseded: the loaded versions stay as they are. Used by `lohn-lohnsteuer_nachtrag_1-2027-01-01.toml` (Lohnsteuer 2027 by the PAP 2026, BMF-Schreiben vom 04.12.2026).
- Nachtrag: entries added to a loaded version without changing it live in a rule set of their own, `<kennung>_nachtrag_<n>` of the same `art`, valid for the same days. Reading `<kennung>` applies every Nachtrag valid on the day, in the order of `n` (`decuma_regelwerk::nachtrag_anwenden`). A Nachtrag only adds: an entry with a new `schluessel` is added, before the entry its `vor` names where the order matters; an entry with `ergaenzt = "<schluessel>"` appends its lists (`auswahl`, `plus`) to those of the entry it names and changes no other value; an entry restating an existing `schluessel` must be byte-identical to it. Anything else is a finding that stops the start: it would change a loaded version past the guard of ADR 0016; a change is a new version. A Nachtrag never changes either; a further addition is the next Nachtrag. The one exception (ADR 0019, amendment fix26): an entry with `supersedes = true` replaces the entry of the same `schluessel` as read on the days of the Nachtrag, for an entry that is wrong for its whole range; the loaded version stays as it is, and the check refuses `supersedes` outside a Nachtrag or for a `schluessel` the rule set has not.
