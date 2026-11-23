// The route table of the app. A route that is not here says so and links to the Startseite.
// `:x` matches one segment; the screen decides which values it knows.
export const ROUTES = [
  '/anmelden',
  '/anmelden/code',
  '/anmelden/passwort',
  '/anmelden/passwort/neu',
  '/registrieren',
  '/registrieren/bestaetigen',
  '/start',
  '/startseite',
  '/mehr',
  '/konto/unternehmen',
  '/konto/unternehmen/:thema',
  '/konto/unternehmen/mandanten/neu',
  '/konto/automatisierung/schnittstellen/schluessel',
  '/konto/automatisierung/schnittstellen/schluessel/neu',
  '/konto/du',
  '/konto/du/:thema',
] as const

export const REDIRECTS: Record<string, string> = {
  '/': '/startseite',
  '/konto': '/konto/unternehmen',
  '/konto/automatisierung': '/konto/automatisierung/schnittstellen/schluessel',
  '/konto/automatisierung/schnittstellen': '/konto/automatisierung/schnittstellen/schluessel',
}

/** Routes without the shell: sign-in, registration and the onboarding. */
export const BARE = ['anmelden', 'registrieren', 'start']
/** Routes that need no session. */
export const PUBLIC = ['anmelden', 'registrieren']

export function known(path: string) {
  const s = path.split('/')
  return ROUTES.some((r) => {
    const p = r.split('/')
    return p.length === s.length && p.every((x, i) => x.startsWith(':') || x === s[i])
  })
}
