# ADR 0063: Two more places for an extension: the Startseite's field and the navigation

Status: accepted (2026-12-06), built. Extends the extension module of the app (`installation.links.erweiterung`, ADR 0023).

## Context

A build with more crates adds its pages to the app through one ES module (`Erweiterung`): Konto tabs (`ort: konto`), public pages (`ort: oeffentlich`) and blocks inside a screen (`einschub`). A build that brings its own way of working on the Startseite (for example a field of its own in place of search and commands) or a whole section of its own had no place: it could neither replace the field of the Startseite nor add an entry to the navigation. The open build itself ships no such feature (ADR 0049); the places stay empty there.

## Decision

- **`ort: startseite`.** The module renders `/startseite` in place of the field of search and commands (`Befehlsfeld`), and every route under the page's `pfad` (e.g. `startseite/c/...`) in place of the tab's content. The tabs (Scannen, Zu erledigen), the Nächster Schritt, the row Zu erledigen and the Fristen stay the app's; the first tab carries the page's `titel` in place of "Suche und Befehle". At most one such page counts (the first).
- **The composer slot (amended 2026-12-09, #34).** The Startseite has no tabs any more: a top line (Nächster Schritt, next tax Frist, Zu erledigen with its count), a greeting, the composer (search and commands, a "+" menu, three quick actions) and at most three task cards; Scannen and Zu erledigen are pages below it. The `startseite` page renders in place of the composer, the rest stays the app's; every route under its `pfad` is the module's whole page below the shell's top bar (no top line there), so a conversation can dock its own input. The page's `titel` no longer names a tab for a company.
- **A household's home (amended 2026-12-07).** For a household (Mandant "Privat") the `startseite` page is the whole home: the module renders `/startseite` and the routes under its `pfad` in the middle column and draws its own list of conversations (a column on wide screens, behind a button below 1100 px); the app shows the panel of the Einkommensteuererklärung beside it (progress, estimate, Frist, what is missing; below 1100 px a bar above the page that shows the estimate and opens the panel), names the first navigation entry by the page's `titel` and keeps no tabs there. Without such a page the household's home is the panel with "Angaben prüfen".
- **`ort: navigation`.** An entry in the sidebar after Startseite and, on the phone, under Mehr > Auf einen Blick, with `titel`, optional `tip`, `icon` (a name of the app's icon set or the path data of a 24 x 24 stroked icon) and optional `zaehler(k)`, a count asked on every route change (a throw shows none). The route `/<pfad>` and every route under it is the module's page inside the signed-in shell. Not for a household (Mandant "Privat").
- **Same contract as before.** `zeigen(el, k)` renders, `visible(k)` decides per caller (a feature flag, a right); the server decides what the page's calls may do. Without an extension, or when `visible` says no, the app is as before.
- An open route is never taken over: the app's own screens win over a page of the same path.

## Consequences

- The open build shows no chat and no placeholder; a self-hoster brings a UI of their own through the same places as any other build.
- The Playwright spec `erweiterung.spec.ts` covers both places with a stand-in module (the composer slot mounts it in place of the composer), and the app without one.
