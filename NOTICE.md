# Third-party material

OpenDecuma is AGPL-3.0 (`LICENSE`), except `openapi/` and `sdk/`, which are Apache-2.0 (ADR 0002). These files carry material of third parties under their own terms:

| Files | Material | Terms |
|---|---|---|
| `regelwerk/abschluss-ebilanz-2025-01-01.toml` (element names and structure), `regelwerk/abschluss-ebilanz_bezeichnung-2025-01-01.toml` (German labels) | Edited extract of the E-Bilanz taxonomy 6.9 (HGB taxonomy de-gaap-ci-2025-04-01), (c) XBRL Deutschland e.V. - see http://www.xbrl.de; converted to TOML, names and labels unchanged | XBRL Deutschland e.V. Disclaimer (http://www.xbrl.de/taxonomies/2025-04-01/XBRL-de_Disclaimer.pdf), not the repository licence; each file keeps the original notice (`decuma regelwerk-pruefen` refuses taxonomy data without it) |
| `crates/decuma-buchhaltung/assets/LiberationSans-Regular.ttf` | Liberation Sans Regular (Liberation Fonts 2.x, unmodified), embedded in generated PDFs; (c) 2010 Google Corporation, (c) 2012 Red Hat, Inc. | SIL Open Font License 1.1 (`crates/decuma-buchhaltung/assets/LICENSE-LiberationSans.txt`) |
