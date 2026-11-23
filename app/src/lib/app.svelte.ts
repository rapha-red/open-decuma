// What the shell knows about the signed-in person: the Account, its Mandanten, the active one,
// and what the installation offers (feature flags, legal links).
import { query, pending, mandantHeader, Problem, type Schemas } from './api'
import { liste } from './liste'
import { setLang, type Lang } from './i18n.svelte'
import { go, route } from './router.svelte'

export type Account = {
  account_id: string
  email: string
  anzeigename: string | null
  sprache: Lang | null
  email_bestaetigt: boolean
  zweiter_faktor_aktiv: boolean
}
export type MandantKurz = Schemas['MandantKurz']

export const app = $state({
  account: null as Account | null,
  mandanten: [] as MandantKurz[],
  mandant: null as MandantKurz | null,
  flags: {} as Record<string, boolean>,
  links: {} as { agb?: string | null; datenschutz?: string | null; impressum?: string | null },
})

/** The one helper that decides whether a capability behind a feature flag is shown. */
export const flag = (name: string) => app.flags[name] === true

export async function installation() {
  const flags = await query('installation.flags', {}).catch(() => [])
  app.flags = Object.fromEntries(flags.map((f) => [f.name, f.on]))
  app.links = await pending('queries', 'installation.links').catch(() => ({}))
}

function remembered(): string | null {
  try {
    return localStorage.getItem('decuma.mandant')
  } catch {
    return null
  }
}

/** Loads the Account and its Mandanten; throws the refusal when there is no session. */
export async function laden() {
  const [account, mandanten] = await Promise.all([
    // TEMPORARY until account.lesen exists on the instance.
    (pending('queries', 'account.lesen') as Promise<Account>).catch((e) =>
      e.code === 'unknown_command' ? { account_id: '', email: '', anzeigename: null, sprache: null, email_bestaetigt: true, zweiter_faktor_aktiv: false } : Promise.reject(e),
    ),
    liste<MandantKurz>('mandant.liste', { pro: 500 }).then((l) => l.rows),
  ])
  app.account = account
  if (account.sprache) setLang(account.sprache)
  app.mandanten = mandanten
  const keep = mandanten.find((m) => m.mandant_id === (app.mandant?.mandant_id ?? remembered()))
  waehlen(keep ?? mandanten[0] ?? null)
}

export function waehlen(m: MandantKurz | null) {
  app.mandant = m
  mandantHeader.id = m?.mandant_id ?? ''
  try {
    if (m) localStorage.setItem('decuma.mandant', m.mandant_id)
  } catch {
    /* remembered for this page only */
  }
}

/** Switches the Mandant. Keeps the section where that makes sense; a sheet of the Mandant left
 * behind does not apply to the next one, so it closes. */
export function wechseln(mandantId: string) {
  if (mandantId === 'neu') return go('/konto/unternehmen/mandanten/neu')
  const m = app.mandanten.find((x) => x.mandant_id === mandantId)
  if (!m || m.mandant_id === app.mandant?.mandant_id) return
  waehlen(m)
  const p = route.path.split('/')
  if (p[1] === 'konto' && p[2] === 'unternehmen' && p.length > 3) go('/konto/unternehmen')
}

export function abgemeldet() {
  app.account = null
  app.mandanten = []
  waehlen(null)
  sessionStorage.removeItem('decuma.tmp')
}

export const istProblem = (e: unknown): e is Problem => e instanceof Problem
