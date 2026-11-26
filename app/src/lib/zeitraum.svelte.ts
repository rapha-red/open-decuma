// The period of the Auswertungen: one for every report, part of the URL (`?zr=&von=&bis=`, the
// comparison `&vvon=&vbis=`, without the Abschlussbuchungen `&oa=1`) and kept while moving between reports. Without `von` and `bis` the
// instance takes the Voranmeldungszeitraum that contains today.
import { query } from './api'
import { route } from './router.svelte'
import { heute } from './mandant'

export type Preset = 'vz' | 'wj' | 'vj' | 'monat' | 'eigen'
export const PRESETS: Preset[] = ['vz', 'wj', 'vj', 'monat', 'eigen']
const KEYS = ['zr', 'von', 'bis', 'vvon', 'vbis', 'oa'] as const

/** The month the Wirtschaftsjahr begins in, from the master data of today (null: not known yet). */
const wj = $state<{ monat: number | null }>({ monat: null })
export function wjLaden() {
  query('stammdaten.gueltig', { datum: heute() }).then(
    (s) => (wj.monat = (s as { wirtschaftsjahr_beginn_monat?: number | null }).wirtschaftsjahr_beginn_monat ?? 1),
    () => (wj.monat = 1),
  )
}

const iso = (y: number, m: number, d: number) => {
  const x = new Date(Date.UTC(y, m - 1, d))
  return x.toISOString().slice(0, 10)
}
/** First day of the Wirtschaftsjahr that contains `tag`. */
function wjBeginn(tag: string) {
  const b = wj.monat ?? 1
  const [y, m] = tag.split('-').map(Number)
  return iso(m >= b ? y : y - 1, b, 1)
}
export const monatsEnde = (ym: string) => iso(+ym.slice(0, 4), +ym.slice(5, 7) + 1, 0)

/** The period of a preset as `von` and `bis`; the Voranmeldungszeitraum is the instance's default. */
export function spanne(p: Preset, monat?: string): { von?: string; bis?: string } {
  const h = heute()
  if (p === 'wj') return { von: wjBeginn(h), bis: h }
  if (p === 'vj') {
    const b = wjBeginn(h)
    const v = wjBeginn(iso(+b.slice(0, 4), +b.slice(5, 7), 0))
    return { von: v, bis: iso(+b.slice(0, 4), +b.slice(5, 7), 0) }
  }
  if (p === 'monat') {
    const ym = monat ?? h.slice(0, 7)
    return { von: ym + '-01', bis: monatsEnde(ym) }
  }
  if (p === 'eigen') return { von: route.query.von || h.slice(0, 8) + '01', bis: route.query.bis || h }
  return {}
}

/** The last period shown, so a tab without one in its URL (Journal and back) gets it again. */
let zuletzt: Record<string, string> = {}

/** The period part of the current URL. */
export function periode(): Record<string, string> {
  const q = route.query
  const p = Object.fromEntries(KEYS.filter((k) => q[k]).map((k) => [k, q[k]]))
  if (Object.keys(p).length) zuletzt = p
  return p
}
export const gemerkt = () => zuletzt
export const preset = (): Preset => (PRESETS.includes(route.query.zr as Preset) ? (route.query.zr as Preset) : route.query.von ? 'eigen' : 'vz')

/** The Berichtsabfrage of the URL period. */
export function abfrage(extra: Record<string, unknown> = {}) {
  const q = route.query
  return {
    von: q.von || undefined,
    bis: q.bis || undefined,
    ...(q.vvon && q.vbis ? { vergleich_von: q.vvon, vergleich_bis: q.vbis } : {}),
    ...(q.oa ? { ohne_abschlussbuchungen: true } : {}),
    ...extra,
  }
}
