# Yearly returns: cases not supported

The cases the yearly returns (ADR 0043, #132) leave out, how the product answers each, and the knowledge base document that would open it. A case here is never computed silently: it is refused with its next step, announced, or not offered.

| Case | What the product does | kb document |
|---|---|---|
| Feststellungserklärung of a Personengesellschaft | Announcement only at `#/steuern/feststellung-<jahr>` ("kommt bald"): what it will cover, what works today; no figure, no Meldung | `jahresabschluss/feststellungserklaerung-personengesellschaft.md` (overview; partners, profit shares and special accounts need a deeper document) |
| Handelsbilanz differs from the Steuerbilanz | The E-Bilanz of the year is refused with the next step (reconciliation elsewhere); no Überleitungswerte, no separate tax balance sheet | `jahresabschluss/anlagenverzeichnis-und-afa.md` (Handelsbilanz und Steuerbilanz), `jahresabschluss/e-bilanz-taxonomie.md` |
| Betriebsstätten in more than one Gemeinde | The Gewerbesteuererklärung is refused (no Zerlegung); filed by hand and recorded as filed elsewhere | `jahresabschluss/gewerbesteuer-erklaerung.md` |
| Organschaft, foreign income, partnership interests, Zinsschranke above its exemption | Not offered: the Körperschaftsteuer scheme has the lines of a GmbH without them | `jahresabschluss/koerperschaftsteuer-erklaerung.md` |
| Lines of the official forms other than those of the rule data `abschluss formularzeilen` | The input sheet follows the scheme and shows no line there (`ohne_formularzeilen`); Anlage GK Zeile 82 not in a year with credited Kapitalertragsteuer | `jahresabschluss/koerperschaftsteuer-erklaerung.md`, `jahresabschluss/gewerbesteuer-erklaerung.md` |
| A Konto with a balance and no row of the E-Bilanz mapping (a Posten without catch-all position) | The E-Bilanz is refused with the next step "Konto zuordnen" | `jahresabschluss/e-bilanz-kontenzuordnung-und-ergebnisverwendung.md` (Regel 6) |
| A balance on a Posten not permitted in the tax balance sheet (Aktiva A. I. 1., D., E., Passiva E.) | The E-Bilanz is refused with the next step of a tax balance sheet that differs (another program, recorded as filed elsewhere) | `jahresabschluss/e-bilanz-kontenzuordnung-und-ergebnisverwendung.md` (Regel 3) |
