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
  '/eingang/bereinigen',
  '/ausgaben/uebersicht',
  '/ausgaben/eingangsrechnungen',
  '/ausgaben/eingangsrechnungen/:id',
  '/ausgaben/zahlungen',
  '/ausgaben/zahlungen/:id',
  '/ausgaben/lieferanten',
  '/ausgaben/kasse',
  '/ausgaben/kasse/kassensturz',
  '/ausgaben/wiederkehrend',
  '/ausgaben/lieferanten/:id',
  '/einnahmen/uebersicht',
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
  '/privat/est/bescheid/:id',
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
  '/steuern/verwaltung',
  '/steuern/verwaltung/post',
  '/steuern/verwaltung/post/:id',
  '/steuern/verwaltung/post/:id/einspruch',
  '/steuern/verwaltung/zahlungen',
  '/steuern/verwaltung/ausschuettung',
  '/steuern/verwaltung/gruendung',
  '/steuern/verwaltung/abschluss',
  '/steuern/verwaltung/ausschuettung/:id',
  '/steuern/verwaltung/antraege',
  '/steuern/verwaltung/antraege/dfv',
  '/steuern/verwaltung/antraege/frist',
  '/steuern/verwaltung/antraege/vz',
  '/steuern/verwaltung/antraege/bank',
  '/steuern/verwaltung/antraege/adresse',
  '/steuern/verwaltung/antraege/nachricht',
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
  '/steuern/:meldung/pruefvermerk',
  '/steuern/:meldung/freigabe/druck',
  '/mehr',
  '/kanzlei',
  '/konto/unternehmen',
  '/konto/unternehmen/:thema',
  '/konto/unternehmen/mandanten/neu',
  '/konto/unternehmen/umstieg',
  '/konto/unternehmen/umstieg/:schritt',
  '/konto/team',
  '/konto/team/:id',
  '/konto/automatisierung',
  '/konto/automatisierung/regeln/:id',
  '/konto/automatisierung/regeln/:id/ruecknahme',
  '/konto/automatisierung/freigaberichtlinie',
  '/konto/automatisierung/schnittstellen/:tab',
  '/konto/automatisierung/schnittstellen/schluessel/neu',
  '/konto/automatisierung/schnittstellen/agent/neu',
  '/konto/automatisierung/schnittstellen/webhooks/neu',
  '/konto/automatisierung/schnittstellen/bankkonto/verbinden',
  '/konto/automatisierung/schnittstellen/bankkonto/doppelt/:id',
  '/lohn/:tab',
  '/lohn/:tab/:id',
  '/konto/du',
  '/konto/du/:thema',
  '/verbinden',
  // where a bank sends the account holder back (ADR 0058; the server serves the app at /bank/callback)
  '/bank/callback',
] as const

export const REDIRECTS: Record<string, string> = {
  '/': '/startseite',
  '/belege': '/belege/alle',
  '/auswertungen': '/auswertungen/uebersicht',
  '/ausgaben': '/ausgaben/uebersicht',
  '/einnahmen': '/einnahmen/uebersicht',
  '/steuern': '/steuern/fristen',
  '/konto': '/konto/unternehmen',
  '/lohn': '/lohn/beschaeftigte',
  '/konto/automatisierung/schnittstellen': '/konto/automatisierung/schnittstellen/schluessel',
}

/** Old route trees and where they live now; what follows the old prefix is kept (D-426: Bank moved to Schnittstellen > Bankkonto). */
const UMZUEGE: [string, string][] = [['/konto/automatisierung/schnittstellen/bankkonto', '/konto/automatisierung/schnittstellen/bankkonto']]

/** Where a route redirects to, or undefined. */
export function umleitung(path: string): string | undefined {
  if (REDIRECTS[path]) return REDIRECTS[path]
  const u = UMZUEGE.find(([alt]) => path === alt || path.startsWith(alt + '/'))
  return u && u[1] + path.slice(u[0].length)
}

/** Routes without the shell: sign-in, registration and the onboarding. */
export const BARE = ['anmelden', 'registrieren', 'einrichtung', 'start', 'einladung', 'verbinden', 'bank']
/** The Freigabe of a Meldung and its print view are full screens without the shell, after sign-in. */
export const vollbild = (s: string[]) => (s[0] === 'steuern' && s[2] === 'freigabe') || (s[0] === 'privat' && s[1] === 'est' && !['ergebnis', 'anlagen', 'bescheid'].includes(s[2] ?? ''))
/** Routes that need no session. */
export const PUBLIC = ['anmelden', 'registrieren', 'einrichtung', 'einladung']

// Pure on purpose: the Playwright specs import ROUTES, so no Svelte rune module may be reached from here.
export function known(path: string) {
  const s = path.split('/')
  return ROUTES.some((r) => {
    const p = r.split('/')
    return p.length === s.length && p.every((x, i) => x.startsWith(':') || x === s[i])
  })
}
