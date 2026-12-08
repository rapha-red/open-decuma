// The Einkommensteuererklärung of a household (Privat 1): the one Erklärung the screens read and
// write through the Commands of the contract (https://decuma.de/en/docs/developers/app-contract, "Privat 1"). Every figure is
// the instance's; the screens compute nothing about tax.
import { command, query, Problem, mandantHeader, type Schemas, type Warnung } from './api'
import { lang } from './i18n.svelte'
import { cent, dezimal } from './buch'

export type Erklaerung = Schemas['PrivatErklaerung']
export type Angabe = Schemas['AngabeInfo']
export type Rechnung = Schemas['EstRechnung']
export type EstMeldung = Schemas['EstMeldung']
export type EstBlatt = Schemas['EstEingabeblatt']

/** The one Veranlagungsjahr with rule data and forms. */
export const JAHR = 2025

export const SCHRITTE = ['personen', 'arbeit', 'wege', 'arbeitsmittel', 'vorsorge', 'kinder', 'spenden', 'haushalt', 'agb', 'kapital', 'pruefung'] as const
export type Schritt = (typeof SCHRITTE)[number]
export const ERGEBNIS = '#/privat/est/ergebnis'
export const pfad = (s: string) => '#/privat/est/' + s
/** The steps the step bar shows: those the situation leaves (#65), and the current one. */
export const schritteVon = (e: Erklaerung | null, aktuell?: string) => SCHRITTE.filter((x) => !(e?.hidden_sections ?? []).includes(x) || x === aktuell)
/** Whether the step bar ticks this step. */
export const erledigt = (e: Erklaerung | null, x: string) => !!e?.abschnitte.find((a) => a.abschnitt === x)?.done

export const est = $state({ e: null as Erklaerung | null, error: null as unknown, warnungen: [] as Warnung[], mandant: '' })

/** Reads the Erklärung of the year; creates it on the first visit (`tax_return.create` is idempotent). */
export async function laden(): Promise<Erklaerung | null> {
  if (est.mandant !== mandantHeader.id) Object.assign(est, { e: null, error: null, warnungen: [], mandant: mandantHeader.id })
  try {
    est.e = await query('tax_return.get', { year: JAHR })
  } catch (x) {
    if (x instanceof Problem && x.code === 'validation') {
      try {
        await command('tax_return.create', { year: JAHR }, { idempotencyKey: `erklaerung-${JAHR}` })
        est.e = await query('tax_return.get', { year: JAHR })
        est.error = null
      } catch (y) {
        est.error = y
      }
    } else est.error = x
  }
  return est.e
}

/** Runs a Command and reads the Erklärung again; the warnings of the Command stay visible. */
export async function tun<T>(f: () => Promise<T & { warnings?: Warnung[] }>): Promise<T | null> {
  est.error = null
  try {
    const r = await f()
    est.warnungen = r?.warnings ?? []
    await laden()
    return r
  } catch (x) {
    est.error = x
    return null
  }
}

export const zwei = (e: Erklaerung | null) => (e?.persons.length ?? 0) === 2
export const vorname = (n: string) => n.split(' ')[0]

/** The Angaben of a kind, for one Person or the household; `aufwand` also by its `art`. */
export function angaben(e: Erklaerung, art: string, bezug: string | null = null, aufwand?: string): Angabe[] {
  return e.angaben.filter((a) => a.kind === art && (a.bezug ?? null) === bezug && (!aufwand || (a.werte as { art?: string }).art === aufwand))
}

/** Writes one field of an Angabe (creating it when absent): the record as it is, with the change. */
// Writes run one after the other: each builds on the record as the previous write left it.
let kette: Promise<unknown> = Promise.resolve()
export function setze(art: string, bezug: string | null, patch: Record<string, unknown>, aufwand?: string, beleg?: string) {
  const r = kette.then(() => schreiben(art, bezug, patch, aufwand, beleg))
  kette = r.catch(() => null)
  return r
}
function schreiben(art: string, bezug: string | null, patch: Record<string, unknown>, aufwand?: string, beleg?: string) {
  const e = est.e
  if (!e) return Promise.resolve(null)
  const a = angaben(e, art, bezug, aufwand)[0]
  const basis = art === 'lohnsteuerbescheinigung' ? { bruttoarbeitslohn: '0' } : art === 'aufwand' ? { art: aufwand, betrag: '0' } : {}
  const werte = { ...basis, ...((a?.werte as object) ?? {}), ...patch }
  const beleg_ids = [...(a?.beleg_ids ?? []), ...(beleg ? [beleg] : [])]
  return tun(() => command('input.set', { year: JAHR, ...(a ? { id: a.id } : {}), kind: art, ...(bezug ? { bezug } : {}), werte, beleg_ids }))
}

/** The master record of a kind: a Person's by `bezug`, a Kind's by `id`, the marriage by its kind alone. */
export const stamm = (e: Erklaerung | null, kind: string, bezug?: string, id?: string) =>
  e?.stamm.find((s) => s.kind === kind && (id ? s.id === id : !bezug || s.bezug === bezug))
/** Writes fields of a master record (creating it when absent): the record as it is, with the change. */
export function stammSetze(kind: string, patch: Record<string, unknown>, bezug?: string, id?: string) {
  const r = kette.then(() => {
    const s = stamm(est.e, kind, bezug, id)
    const werte = { ...((s?.werte as object) ?? {}), ...patch }
    return tun(() => command('private.set_master_record', { kind, ...(bezug ? { bezug } : {}), ...(s ? { id: s.id } : {}), werte }))
  })
  kette = r.catch(() => null)
  return r
}

/** A value of an Angabe field as typed text (German or English decimal), or '' when absent. */
export function feld(a: Angabe | undefined, k: string): string {
  const v = (a?.werte as Record<string, unknown> | undefined)?.[k]
  if (v === undefined || v === null) return ''
  if (typeof v === 'number' || typeof v === 'boolean') return String(v)
  const c = cent(String(v))
  return c === null ? String(v) : lang() === 'de' ? dezimal(c).replace('.', ',') : dezimal(c)
}
/** Typed amount to the decimal string of the API ("1234.50"); '' is 0. */
export const betrag = (s: string) => dezimal(Math.max(0, cent(s) ?? 0))
/** An amount of the instance for reading ("1.234,56 €"); the engine may send more than two decimals. */
export const eur = (v: string | number | null | undefined) =>
  v === null || v === undefined || v === '' ? '' : new Intl.NumberFormat(lang() === 'de' ? 'de-DE' : 'en-GB', { style: 'currency', currency: 'EUR' }).format(Number(v))

/** The computation of the chosen way: the joint one, or the first single one (one Person). */
export function gewaehlt(e: Erklaerung): Rechnung | null {
  return e.selected === 'zusammenveranlagung' ? (e.result.zusammen ?? null) : e.selected === 'einzelveranlagung' ? (e.result.einzeln[0] ?? null) : null
}

/** A knowledge-base document as a link: its public address and a readable title (strings `kb.*`). */
export { kbUrl } from './kb'
export const KB = {
  zv: 'einkommensteuer/zusammenveranlagung.md',
  n: 'einkommensteuer/anlage-n-arbeitnehmer.md',
  sa: 'einkommensteuer/sonderausgaben-vorsorge-kinder.md',
  ueberblick: 'einkommensteuer/ueberblick-und-veranlagung.md',
  beispiel: 'einkommensteuer/beispiel-muster-haushalt-2025.md',
  v: 'einkommensteuer/anlage-v-vermietung.md',
  r: 'einkommensteuer/anlage-r-renten.md',
  sg: 'einkommensteuer/anlage-s-g-aus-euer.md',
  kap: 'einkommensteuer/anlage-kap.md',
} as const
export type KbDok = keyof typeof KB
export const kbKey = (path: string) => (Object.entries(KB).find(([, p]) => p === path.replace(/^kb\//, ''))?.[0] ?? null) as KbDok | null

/** The sources of each step of the interview. */
export const QUELLEN: Record<Schritt, KbDok[]> = { personen: ['zv'], arbeit: ['n'], wege: ['n'], arbeitsmittel: ['n'], vorsorge: ['n', 'sa'], kinder: ['sa'], spenden: ['sa', 'ueberblick'], haushalt: ['sa'], agb: ['sa'], kapital: ['kap'], pruefung: ['ueberblick', 'beispiel'] }

/** "Im Detail" or "Einfach", remembered for the session; the Profi-Ansicht turns detail on while no choice was made. */
export function imDetail(profi: boolean): boolean {
  try {
    const v = sessionStorage.getItem('decuma.est.ansicht')
    if (v) return v === 'detail'
  } catch {
    /* no storage: the default */
  }
  return profi
}
export function setDetail(on: boolean) {
  try {
    sessionStorage.setItem('decuma.est.ansicht', on ? 'detail' : 'einfach')
  } catch {
    /* remembered for this page only */
  }
}

/** The Meldungen of the Erklärung (one, or one per Person with Einzelveranlagung of spouses). */
export const meldungenLesen = (e: Erklaerung): Promise<EstMeldung[]> => Promise.all(e.meldungen.map((m) => query('est.get_filing', { meldung: m.meldung })))

/** "Nächster Schritt" at every state: the instance's step until the Freigabe, then the Meldungen. */
export function naechster(e: Erklaerung, ms: EstMeldung[], t: (k: never, v?: Record<string, string | number>) => string): { text: string; href: string; action: string; attn: boolean } {
  const tt = t as unknown as (k: string, v?: Record<string, string | number>) => string
  const frei = ms.find((m) => m.state === 'freigegeben')
  if (ms.length && ms.every((m) => m.state === 'uebermittelt')) return { text: tt('es.n.fertig'), href: ERGEBNIS, action: tt('es.ergebnis.open'), attn: false }
  if (frei) return { text: tt('es.n.ticket'), href: `#/steuern/${frei.meldung}/freigabe`, action: tt('es.n.ticket.knopf'), attn: true }
  const s = e.einfach.next_step
  const href = s.href.startsWith('#') ? s.href : '#' + s.href
  if (s.code === 'abschnitt') {
    const a = href.split('/').pop() ?? ''
    return { text: tt(a === 'pruefung' ? 'es.n.pruefung' : 'es.n.abschnitt', { abschnitt: tt('es.s.' + a) }), href, action: tt('es.weiter.machen'), attn: false }
  }
  const zweite = ms.find((m) => m.state !== 'uebermittelt' && m.state !== 'freigegeben')
  if (s.code === 'freigeben') return { text: s.text, href: zweite ? `#/steuern/${zweite.meldung}/freigabe` : href, action: tt('es.n.freigeben'), attn: false }
  return { text: s.text, href, action: tt('es.oeffnen'), attn: false }
}

/** Where a Rückfrage of the instance is answered: the section of the interview or the Anlage. */
export const ANTWORT: Record<string, string> = {
  mehrere_arbeitgeber_zeitgleich: pfad('arbeit'),
  vorsorge_zuschuss_frage: pfad('vorsorge'),
  kinderbetreuung_alter: pfad('kinder'),
  kinderbetreuung_ohne_kind: pfad('kinder'),
  fahrten_rhythmus: '#/privat/est/anlagen/v',
  gewerbesteuer_hinzurechnungen: '#/privat/est/anlagen/g',
  gewerbeertrag_fehlt: '#/privat/est/anlagen/g',
  rente_steuerfreier_teil_fehlt: '#/privat/est/anlagen/r',
  steuerfreier_teil_ersatzweise: '#/privat/est/anlagen/r',
}
/** The points of the engine (not the own to-dos of the interview), each with where to answer it. */
export const fragen = (e: Erklaerung) =>
  e.offene_punkte.filter((p) => !['abschnitt_offen', 'beleg_fehlt', 'hinweis_offen'].includes(p.code)).map((p) => ({ ...p, href: ANTWORT[p.code] ?? (p.abschnitt ? pfad(p.abschnitt) : null) }))
/** Is a point of this code open? */
/** The open point `code`; with `person` only one of that Person or of the whole household. */
export const punkt = (e: Erklaerung | null, code: string, person?: string) => e?.offene_punkte.find((p) => p.code === code && (person === undefined || p.person == null || p.person === person))
export const offen = (e: Erklaerung | null, code: string, person?: string) => !!punkt(e, code, person)
/** A sentence of the instance without its paragraph in brackets: the simple view names no paragraph. */
export const ohneNorm = (s: string) => s.replace(/\s*\((§|§§)[^)]*\)/g, '')
