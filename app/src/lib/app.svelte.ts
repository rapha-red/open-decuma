// What the shell knows about the signed-in person: the Account, its Mandanten, the active one,
// and what the installation offers (feature flags, legal links, mail delivery, registration).
import { query, mandantHeader, Problem, type Schemas } from './api'
import { liste } from './liste'
import { setLang, type Lang } from './i18n.svelte'
import { go, route } from './router.svelte'
import { heuteLaden } from './mandant'

export type Account = Schemas['AccountInfo']
export type MandantKurz = Schemas['MandantKurz']

export const app = $state({
  account: null as Account | null,
  mandanten: [] as MandantKurz[],
  mandant: null as MandantKurz | null,
  flags: {} as Record<string, boolean>,
  /** Legal links, how mail leaves the installation, the registration policy, whether any Account exists. */
  links: {} as Partial<Schemas['Installation']>,
  /** The active Mandant in full (kind, Betriebe), loaded on every switch. */
  info: null as Schemas['MandantInfo'] | null,
  /** Profi-Ansicht: account numbers and Steuerschlüssel, remembered per Account. */
  profi: false,
  /** The caller's Zugriff on the active Mandant: Inhaber or team member with its rights. */
  meiner: null as Schemas['Meiner'] | null,
  /** The Kanzlei view: the Mandanten where the person holds a Zugriff, with what waits there. */
  kanzlei: [] as Schemas['KanzleiZeile'][],
})

/** A team member without "Verwalten" works in the books only; Konto keeps the tab Du. */
export const verwaltet = () => !app.meiner || app.meiner.art === 'inhaber' || !!app.meiner.rechte.verwalten
export const inhaber = () => !app.meiner || app.meiner.art === 'inhaber'
export const berater = () => app.meiner?.art === 'berater'
/** May give the Freigabe: the Inhaber, or a team member with the switch on; a Berater never (D-282). */
export const darfFreigeben = () => !app.meiner || app.meiner.art === 'inhaber' || (app.meiner.art !== 'berater' && !!app.meiner.rechte.freigabe)
/** The Kanzlei exists for a person who is Berater of at least one Mandant (D-282). */
export const kanzleiDa = () => app.kanzlei.some((z) => z.art === 'berater')
export async function kanzleiLaden() {
  app.kanzlei = await query('kanzlei.liste', {}).catch(() => [])
}

/** A Mandant "Privat" (a household, natürliche Person) collects Belege, prepares its
 * Einkommensteuererklärung and has no Journal; the books of its Betriebe are the year-end ticket. */
export const privat = () => !!app.info && app.info.mandantenart === 'natuerliche_person'

export function setProfi(on: boolean) {
  app.profi = on
  try {
    localStorage.setItem(`decuma.profi.${app.account?.account_id}`, on ? '1' : '0')
  } catch {
    /* remembered for this page only */
  }
}

/** The one helper that decides whether a capability behind a feature flag is shown. */
export const flag = (name: string) => app.flags[name] === true

export async function installation() {
  const flags = await query('installation.flags', {}).catch(() => [])
  app.flags = Object.fromEntries(flags.map((f) => [f.name, f.on]))
  app.links = await query('installation.links', {}).catch(() => ({}))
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
    query('account.lesen', {}),
    liste<MandantKurz>('mandant.liste', { pro: 500 }).then((l) => l.rows),
    heuteLaden(),
  ])
  app.account = account
  if (account.sprache) setLang(account.sprache)
  try {
    app.profi = localStorage.getItem(`decuma.profi.${account.account_id}`) === '1'
  } catch {
    /* off */
  }
  app.mandanten = mandanten
  kanzleiLaden()
  const keep = mandanten.find((m) => m.mandant_id === (app.mandant?.mandant_id ?? remembered()))
  waehlen(keep ?? mandanten[0] ?? null)
}

export function waehlen(m: MandantKurz | null) {
  app.mandant = m
  mandantHeader.id = m?.mandant_id ?? ''
  app.info = null
  app.meiner = null
  if (m) query('mandant.lesen', {}).then((i) => app.mandant?.mandant_id === i.mandant_id && (app.info = i), () => {})
  if (m) query('zugriff.meiner', {}).then((z) => app.mandant?.mandant_id === m.mandant_id && (app.meiner = z), () => {})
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
}

export const istProblem = (e: unknown): e is Problem => e instanceof Problem

/** Open Vorgänge of the Eingang (amber while a Rückfrage waits). */
export const zaehler = $state({ eingang: 0, erledigen: 0, rueckfrage: false, glocke: 0 })

/** The count on the bell: unread notifications of the caller. */
export async function glocke() {
  if (!app.mandant) return
  const z = await query('benachrichtigung.zaehler', {}).catch(() => null)
  if (z) zaehler.glocke = z.ungelesen
}

export async function zaehlen() {
  if (!app.mandant || privat()) return
  const z = await query('eingang.zaehler', {}).catch(() => null)
  if (!z) return
  zaehler.eingang = z.offen
  zaehler.erledigen = z.offen
  zaehler.rueckfrage = z.rueckfragen > 0
}
