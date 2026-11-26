// Shared bits of the Lohn screens: the right "Sieht Lohn", the types of the payroll queries and the
// labels of a month and an Anmeldungszeitraum.
import type { Schemas, QueryResult } from './api'
import { app } from './app.svelte'
import { lang } from './i18n.svelte'
import { heute } from './mandant'

/** "Sieht Lohn" (D-267): the Inhaber always, a team member or Berater only with the switch; nobody
 * where the installation does not offer payroll (`installation.links` nicht_angeboten). */
export const siehtLohn = () =>
  !app.links.nicht_angeboten?.includes('lohn') && (!app.meiner || app.meiner.kind === 'inhaber' || !!app.meiner.permissions.lohn)

export type Arbeitnehmer = Schemas['ArbeitnehmerZeile']
export type Stand = Schemas['Stand']
export type Anmeldung = QueryResult<'lohnsteuer_anmeldung.get'>

/** The yearly reports for the SV-Meldeportal: under Jahresende, not under Meldungen. */
export const JAHRESMELDUNGEN: Schemas['SvMeldungsart'][] = ['jahresmeldung', 'uv_jahresmeldung', 'lohnnachweis']

/** The newest state of an Arbeitnehmer. */
export const aktuell = (a: Arbeitnehmer) => a.staende[a.staende.length - 1].stand

const loc = () => (lang() === 'de' ? 'de-DE' : 'en-GB')

/** "Januar 2026" from "2026-01". */
export const monatName = (ym: string) => new Intl.DateTimeFormat(loc(), { month: 'long', year: 'numeric' }).format(new Date(+ym.slice(0, 4), +ym.slice(5, 7) - 1, 1))

/** The label of an Anmeldungszeitraum: "Januar 2026", "1. Quartal 2026" / "Q1 2026", "2026". */
export function zeitraumName(z: string) {
  if (/^\d{4}-\d{2}$/.test(z)) return monatName(z)
  const q = z.match(/^(\d{4})-Q([1-4])$/)
  if (q) return lang() === 'de' ? `${q[2]}. Quartal ${q[1]}` : `Q${q[2]} ${q[1]}`
  return z
}

/** The month of today (YYYY-MM). */
export const dieserMonat = () => heute().slice(0, 7)

/** The month next to a month (YYYY-MM). */
export function naechster(ym: string, n: number) {
  const d = new Date(+ym.slice(0, 4), +ym.slice(5, 7) - 1 + n, 1)
  return `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, '0')}`
}

/** The last day of a month (YYYY-MM-DD). */
export function monatsende(ym: string) {
  const d = new Date(+ym.slice(0, 4), +ym.slice(5, 7), 0)
  return `${ym}-${String(d.getDate()).padStart(2, '0')}`
}
