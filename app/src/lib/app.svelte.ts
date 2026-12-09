// What the shell knows about the signed-in person: the Account, its Mandanten, the active one,
// and what the installation offers (feature flags, legal links, mail delivery, registration).
import { query, aufruf, mandantHeader, aktiverBetrieb, Problem, type Schemas } from './api'
import { liste } from './liste'
import { setLang, type Lang } from './i18n.svelte'
import { go, route } from './router.svelte'
import { heuteLaden, gruppe } from './mandant'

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
  /** The Betrieb whose books the screens show, when the Mandant has several (R-F-09); remembered
   * per Mandant. Queries and Commands that take betrieb_id get it (api.ts); without it the
   * instance reads the main Betrieb. */
  betrieb: null as string | null,
  /** Profi-Ansicht: account numbers and Steuerschlüssel, remembered per Account. */
  profi: false,
  /** The caller's Zugriff on the active Mandant: Inhaber or team member with its rights. */
  meiner: null as Schemas['Meiner'] | null,
  /** Whether the installation's policy lets the caller run `bank_connection.start` on the active
   * Mandant (`access.commands`): otherwise no way into the bank picker. */
  bankStart: false,
  /** What the installation told the app has arrived (flags, links, the pages of an extension). */
  installiert: false,
  /** Pages a build with more crates adds to the app (`installation.links.erweiterung`). */
  seiten: [] as Seite[],
  /** The counts beside the extension's `navigation` entries, by `pfad`. */
  seitenZaehler: {} as Record<string, number>,
})

/** A page of an extension: a Konto tab (`konto/<name>`, the Inhaber's), a public page without
 * sign-in (`oeffentlich`, shown bare with a link under the sign-in screens), the Startseite's field
 * (`startseite`: the module renders `/startseite` in place of the field of search and commands, and
 * every route under `pfad`, e.g. `startseite/c`, in place of the tab; the tabs stay the app's) or an
 * entry of the navigation (`navigation`: in the sidebar after Startseite, on the phone under Mehr;
 * with `unten` below Konto). */
export type Seite = {
  pfad: string
  ort: 'konto' | 'oeffentlich' | 'startseite' | 'navigation'
  titel: { de: string; en: string }
  tip?: { de: string; en: string }
  /** `navigation`: the entry's icon, a name of the app's icon set or the path data of a 24 x 24
   * stroked icon. */
  icon?: string
  /** `navigation`: the entry stands below Konto in the sidebar and in the Konto group of Mehr on
   * the phone (an area of the Account rather than of the Mandant's books), for every Mandant. */
  unten?: boolean
  /** `navigation`: the count beside the entry (0 shows none); asked on every route change, a throw
   * or rejection shows none. */
  zaehler?: (k: { call: ErweiterungKontext['call'] }) => number | Promise<number>
  /** Whether the app shows the page to this caller (e.g. only to whom its queries answer); asked
   * when the extension loads, after sign-in and after sign-out. Without it the page is shown; a
   * throw or rejection hides it. Asked again on every switch of the Mandant, with its header set.
   * The server still decides what the page's calls may do. */
  visible?: (k: { angemeldet: boolean; call: ErweiterungKontext['call'] }) => boolean | Promise<boolean>
}
/** The ES module of an extension. `zeigen` renders the page of `pfad` into `el` and returns its
 * clean-up; it is called again when the route or the language changes. */
export type Erweiterung = {
  seiten: Seite[]
  zeigen: (el: HTMLElement, k: ErweiterungKontext) => void | (() => void)
  /** A block inside an open screen (`ErweiterungEinschub`): `ort` names the place, `daten` what the
   * screen shows; `frei(false)` holds the screen's step back until the block is done. */
  einschub?: (el: HTMLElement, k: ErweiterungKontext & { ort: string; daten: Record<string, unknown>; frei: (ok: boolean) => void }) => void | (() => void)
}
export type ErweiterungKontext = {
  /** The route, e.g. `/konto/tarif/verbrauch`. */
  pfad: string
  query: Record<string, string>
  lang: 'de' | 'en'
  angemeldet: boolean
  mandant: MandantKurz | null
  inhaber: boolean
  call: (kind: 'commands' | 'queries', name: string, payload: unknown) => Promise<any>
  go: (path: string) => void
}
export const erweiterung: { modul: Erweiterung | null } = { modul: null }
/** The extension page that owns this route, if any. */
export const seiteVon = (path: string) => app.seiten.find((p) => path === '/' + p.pfad || path.startsWith('/' + p.pfad + '/'))

/** A team member without "Verwalten" works in the books only; Konto keeps the tab Du. */
export const verwaltet = () => !app.meiner || app.meiner.kind === 'inhaber' || !!app.meiner.permissions.verwalten
export const inhaber = () => !app.meiner || app.meiner.kind === 'inhaber'
/** An area of the app not offered here: on the open Mandant as the server narrows it for you,
 * else the installation's list. */
export const nichtAngeboten = (area: string) => (app.meiner?.not_offered ?? app.links.nicht_angeboten ?? []).includes(area)
export const berater = () => app.meiner?.kind === 'berater'
/** May give the Freigabe: the Inhaber, or a team member with the switch on; a Berater never. */
export const darfFreigeben = () => !app.meiner || app.meiner.kind === 'inhaber' || (app.meiner.kind !== 'berater' && !!app.meiner.permissions.release)
/** "Alle Mandanten" is there for whoever has more than one Mandant or a Berater Zugriff; they land
 * there after sign-in, everyone else on the Startseite. */
export const alleMandanten = () => app.mandanten.length > 1 || app.mandanten.some((m) => m.access === 'berater')
export const startPfad = () => (alleMandanten() ? '/kanzlei' : '/startseite')

/** A Mandant "Privat" (a household) collects Belege and prepares its Einkommensteuererklärung; a
 * Betrieb it adds shows on its Startseite. A Selbstständige (Freiberufler, Gewerbe) keeps books and
 * gets the shell of a business. */
export const privat = () => !!app.info && gruppe(app.info) === 'privat'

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
  if (app.links.erweiterung) {
    try {
      erweiterung.modul = (await import(/* @vite-ignore */ app.links.erweiterung)).default as Erweiterung
      await seitenPruefen()
    } catch (e) {
      console.error('extension', e)
    }
  }
  app.installiert = true
}

function merken(key: string): string | null {
  try {
    return localStorage.getItem(key)
  } catch {
    return null
  }
}
const remembered = () => merken('decuma.mandant')

function betriebSetzen(id: string | null) {
  app.betrieb = id
  aktiverBetrieb.id = id ?? ''
}

/** Reads the active Mandant in full (again after its master data changed) and picks the Betrieb
 * of a Mandant with several: the remembered one, else the main one (the first). */
export async function infoLaden() {
  const i = await query('mandant.get', {})
  if (app.mandant?.mandant_id !== i.mandant_id) return i
  app.info = i
  const ids = i.betriebe.map((b) => b.id)
  const gemerkt = merken(`decuma.betrieb.${i.mandant_id}`)
  betriebSetzen(ids.length < 2 ? null : ids.includes(gemerkt ?? '') ? gemerkt : ids[0])
  return i
}

/** Switches the Betrieb of a Mandant with several; the screens are rebuilt with its books. */
export function betriebWechseln(id: string) {
  if (!app.info?.betriebe.some((b) => b.id === id)) return
  betriebSetzen(id)
  try {
    localStorage.setItem(`decuma.betrieb.${app.info.mandant_id}`, id)
  } catch {
    /* remembered for this page only */
  }
}

/** The pages of the extension this caller sees (`Seite.visible`). */
let pruefung = 0
async function seitenPruefen() {
  const n = ++pruefung
  const alle = erweiterung.modul?.seiten ?? []
  const k = { angemeldet: !!app.account, call: aufruf }
  const ok = await Promise.all(alle.map((p) => (p.visible ? Promise.resolve().then(() => p.visible!(k)).then(Boolean, () => false) : true)))
  // the last check wins: a sign-in and the loading of the extension may overlap
  if (n === pruefung) app.seiten = alle.filter((_, i) => ok[i])
}

/** The counts of the extension's `navigation` entries (`Seite.zaehler`). */
export async function seitenZaehlen() {
  const mit = app.seiten.filter((p) => p.ort === 'navigation' && p.zaehler)
  const n = await Promise.all(mit.map((p) => Promise.resolve().then(() => p.zaehler!({ call: aufruf })).then(Number, () => 0)))
  app.seitenZaehler = Object.fromEntries(mit.map((p, i) => [p.pfad, n[i] || 0]))
}
/** The extension page in place of the Startseite's field, if any. */
export const startseiteSeite = () => app.seiten.find((p) => p.ort === 'startseite')

/** Loads the Account and its Mandanten; throws the refusal when there is no session. */
export async function laden() {
  const [account, mandanten] = await Promise.all([
    query('account.get', {}),
    liste<MandantKurz>('mandant.list', { pro: 500 }).then((l) => l.rows),
    heuteLaden(),
  ])
  app.account = account
  if (account.language) setLang(account.language)
  try {
    app.profi = localStorage.getItem(`decuma.profi.${account.account_id}`) === '1'
  } catch {
    /* off */
  }
  app.mandanten = mandanten
  // The flags as they apply to this person (a hosted build switches some on for admins only).
  query('access.flags', {}).then((f) => (app.flags = Object.fromEntries(f.map((x) => [x.name, x.on]))), () => {})
  const keep = mandanten.find((m) => m.mandant_id === (app.mandant?.mandant_id ?? remembered()))
  waehlen(keep ?? mandanten[0] ?? null)
}

export function waehlen(m: MandantKurz | null) {
  app.mandant = m
  mandantHeader.id = m?.mandant_id ?? ''
  app.info = null
  app.meiner = null
  app.bankStart = false
  betriebSetzen(null)
  if (m) infoLaden().catch(() => {})
  if (m) query('access.mine', {}).then((z) => app.mandant?.mandant_id === m.mandant_id && (app.meiner = z), () => {})
  if (m) query('access.commands', { areas: ['bank'] }).then((l) => app.mandant?.mandant_id === m.mandant_id && (app.bankStart = l.includes('bank_connection.start')), () => {})
  // which extension pages this caller sees may depend on the Mandant (its plan, a right)
  seitenPruefen()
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
  // The counts were the last person's; the next one starts from nothing.
  Object.assign(zaehler, { eingang: 0, erledigen: 0, rueckfrage: false, glocke: 0 })
}

export const istProblem = (e: unknown): e is Problem => e instanceof Problem

/** Open Vorgänge of the Eingang (amber while a Rückfrage waits). */
export const zaehler = $state({ eingang: 0, erledigen: 0, rueckfrage: false, glocke: 0 })

/** The count on the bell: unread notifications of the caller. */
export async function glocke() {
  if (!app.mandant) return
  const z = await query('notification.count', {}).catch(() => null)
  if (z) zaehler.glocke = z.unread
}

export async function zaehlen() {
  if (!app.mandant || privat()) return
  const z = await query('inbox.count', {}).catch(() => null)
  if (!z) return
  zaehler.eingang = z.offen
  zaehler.erledigen = z.offen
  zaehler.rueckfrage = z.questions > 0
}

/** The onboarding is not done: no Mandant yet, or no name of the person (the Startseite greets by
 * it). Until it is, every screen of the app leads to it; only the Konto and public pages stay open. */
export const onboardingOffen = () => !!app.account && (!app.mandanten.length || !app.account.display_name?.trim())
