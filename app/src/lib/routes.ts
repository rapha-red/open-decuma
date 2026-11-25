// The route table of the app. A route that is not here says so and links to the Startseite.
// `:x` matches one segment; the screen decides which values it knows.
export const ROUTES = [
  '/anmelden',
  '/anmelden/code',
  '/anmelden/passwort',
  '/anmelden/passwort/neu',
  '/registrieren',
  '/registrieren/bestaetigen',
  '/einrichtung',
  '/einrichtung/zweiter-faktor',
  '/einladung',
  '/einladung/anmelden',
  '/einladung/registrieren',
  '/benachrichtigungen',
  '/start',
  '/startseite',
  '/startseite/scannen',
  '/startseite/erledigen',
  '/startseite/erledigen/:id',
  '/startseite/scannen/:id',
  '/eingang',
  '/eingang/einstellungen',
  '/eingang/import',
  '/ausgaben/zahlungen',
  '/ausgaben/zahlungen/:id',
  '/ausgaben/lieferanten',
  '/ausgaben/kasse',
  '/ausgaben/kasse/kassensturz',
  '/ausgaben/lieferanten/:id',
  '/einnahmen/rechnungen',
  '/einnahmen/rechnungen/:id',
  '/einnahmen/angebote',
  '/einnahmen/angebote/:id',
  '/einnahmen/wiederkehrend',
  '/einnahmen/wiederkehrend/:id',
  '/einnahmen/mahnungen',
  '/einnahmen/mahnungen/:id',
  '/einnahmen/kunden',
  '/einnahmen/kunden/:id',
  '/einnahmen/produkte',
  '/einnahmen/produkte/:id',
  '/eingang/:id',
  '/belege',
  '/belege/:id',
  '/privat/est',
  '/privat/est/:schritt',
  '/privat/est/anlagen/:anlage',
  '/belege/alle',
  '/belege/alle/:id',
  '/belege/ohne-buchung',
  '/belege/ohne-buchung/:id',
  '/auswertungen/journal',
  '/auswertungen/journal/:nr',
  '/auswertungen/kontenplan',
  '/auswertungen/offene-posten',
  '/auswertungen/offene-posten/:id',
  '/auswertungen/kontenplan/:konto',
  // The reports and their drill-down chain (Konto, bu-<nr>, beleg; ks-<id> before a Konto).
  '/auswertungen/:tab',
  '/auswertungen/:tab/:a',
  '/auswertungen/:tab/:a/:b',
  '/auswertungen/:tab/:a/:b/:c',
  '/auswertungen/:tab/:a/:b/:c/:d',
  '/suche',
  '/suche/:text',
  '/verlauf',
  '/verlauf/:seq',
  '/steuern/fristen',
  '/steuern/meldungen',
  '/steuern/meldungen/extern',
  '/steuern/einstellungen',
  '/steuern/jahresabschluss',
  '/steuern/jahresabschluss/:jahr',
  '/steuern/jahresabschluss/:jahr/:schritt',
  // the drill-down of Bilanz and GuV: Konto, bu-<nr>, beleg
  '/steuern/jahresabschluss/:jahr/:schritt/:a',
  '/steuern/jahresabschluss/:jahr/:schritt/:a/:b',
  '/steuern/jahresabschluss/:jahr/:schritt/:a/:b/:c',
  '/steuern/:meldung',
  '/steuern/:meldung/buchung/:id',
  '/steuern/:meldung/freigabe',
  '/steuern/:meldung/freigabe/druck',
  '/mehr',
  '/konto/unternehmen',
  '/konto/unternehmen/:thema',
  '/konto/unternehmen/mandanten/neu',
  '/konto/team',
  '/konto/team/:id',
  '/konto/automatisierung',
  '/konto/automatisierung/regeln/:id',
  '/konto/automatisierung/regeln/:id/ruecknahme',
  '/konto/automatisierung/freigaberichtlinie',
  '/konto/automatisierung/schnittstellen/:tab',
  '/konto/automatisierung/schnittstellen/schluessel/neu',
  '/konto/automatisierung/schnittstellen/webhooks/neu',
  '/konto/du',
  '/konto/du/:thema',
] as const

export const REDIRECTS: Record<string, string> = {
  '/': '/startseite',
  '/belege': '/belege/alle',
  '/auswertungen': '/auswertungen/uebersicht',
  // Zahlungen keep the prototype route; they are a tab of the Eingang while Ausgaben does not exist.
  '/ausgaben': '/ausgaben/zahlungen',
  '/einnahmen': '/einnahmen/rechnungen',
  '/steuern': '/steuern/fristen',
  '/konto': '/konto/unternehmen',
  '/konto/automatisierung/schnittstellen': '/konto/automatisierung/schnittstellen/schluessel',
}

/** Routes without the shell: sign-in, registration and the onboarding. */
export const BARE = ['anmelden', 'registrieren', 'einrichtung', 'start', 'einladung']
/** The Freigabe of a Meldung and its print view are full screens without the shell, after sign-in. */
export const vollbild = (s: string[]) => (s[0] === 'steuern' && s[2] === 'freigabe') || (s[0] === 'privat' && s[1] === 'est' && !['ergebnis', 'anlagen'].includes(s[2] ?? ''))
/** Routes that need no session. */
export const PUBLIC = ['anmelden', 'registrieren', 'einrichtung', 'einladung']

export function known(path: string) {
  const s = path.split('/')
  return ROUTES.some((r) => {
    const p = r.split('/')
    return p.length === s.length && p.every((x, i) => x.startsWith(':') || x === s[i])
  })
}
