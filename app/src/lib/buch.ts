// What the Books screens share: amounts as decimal strings, the Kategorien of the day, files of
// a Beleg, and the return path of a sheet (closing goes back to where it was opened from).
import { datei, query, Problem, type Schemas } from './api'
import { lang } from './i18n.svelte'
import { speichern } from './liste'
import { route, href } from './router.svelte'
import { heute } from './mandant'
import { canonicalNumber } from './number'

export type Feld<T> = { wert: T; zustand: 'gelesen' | 'bitte_pruefen' }
export type Vorgang = Schemas['Vorgang']
export type Beleg = Schemas['Beleg']
export type Belegdaten = Schemas['Belegdaten']
export type Buchung = Schemas['Buchung']
export type Kategorie = Schemas['Kategorie']
export type Bezahlt = 'noch_offen' | 'bank' | 'bar' | 'privat_ausgelegt'
export const BEZAHLT: Bezahlt[] = ['noch_offen', 'bank', 'bar', 'privat_ausgelegt']

/** The refusal asks for the day the invoice was received: the instance names the field
 *  `rechnung_erhalten_am` in its text; the app then shows that field and nothing of its own. */
// The refusal names the day of receipt: in German in plain words, in English by its field.
/** The refusal asks for the day of the supply (the Beleg names none) with the Belegdatum as the proposal. */
const fragtLeistung = (e: unknown) => e instanceof Problem && /keinen Tag der Leistung|no day of the supply/.test(`${e.detail}`)
/** The day it proposes, if any. */
export const tagVorschlag = (e: unknown) => (fragtLeistung(e) ? (e as Problem).retry_payload?.belegdaten?.leistungsdatum : undefined)
/** A period on the invoice, goods or a service: the row the refusal asks about. */
export const fragtArt = (e: unknown) => (e instanceof Problem && /Ware oder Dienstleistung|goods or a service/.test(`${e.detail}`) ? Number(/(?:Zeile|line) (\d+)/i.exec(`${e.detail}`)?.[1] ?? 1) - 1 : undefined)
/** A section over the turn of the year: are there exempt turnovers, and how much of the tax is deducted? */
export const fragtSteuerfrei = (e: unknown) => e instanceof Problem && /steuerfreie Umsätze ohne Vorsteuerabzug gebucht|tax-free turnovers without the deduction/.test(`${e.detail}`)
export const fragtAnteil = (e: unknown) => e instanceof Problem && /wie viel der Steuer auf diese Leistung|how much of the tax of this service/.test(`${e.detail}`)
/** The case of an expense booked before its invoice, when the refusal asks whether this is the invoice. */
export const zahlungFolgt = (e: unknown) => (e instanceof Problem && /deren Rechnung folgt|whose invoice follows/.test(`${e.detail}`) ? e.retry_payload?.case_id : undefined)
/** The refusal asks for the period of a Beleg paid before its supply in a later month. */
export const fragtVorab = (e: unknown) => e instanceof Problem && /vor der Leistung am|before the supply on/.test(`${e.detail}`)
export const fragtErhalten = (e: unknown) => e instanceof Problem && /rechnung_erhalten_am|Rechnung erhalten am/.test(`${e.detail} ${e.next_step ?? ''}`)

/** Cents of an amount, from the API ("119.00") or typed in the UI language ("119,00", "1.234,56");
 *  null when it is no amount. */
export function cent(v: string | null | undefined): number | null {
  if (v == null) return null
  const s = typedNumber(String(v))
  if (!/^-?\d+(\.\d{1,2})?$/.test(s)) return null
  const neg = s.startsWith('-')
  const [g, f = ''] = s.replace('-', '').split('.')
  const c = Number(g) * 100 + Number((f + '00').slice(0, 2))
  return neg ? -c : c
}
/** A number typed in the UI language in the API's canonical form ("1.234,56" -> "1234.56");
 *  every amount and number field goes through it (lib/number.ts). */
export const typedNumber = (x: string) => canonicalNumber(x, lang() === 'de' ? 'de' : 'en')
/** A canonical number of the API ("400.00") as the UI language writes it ("400,00"), for a field to edit. */
export const shownNumber = (x: string | number) => (lang() === 'de' ? String(x).replace('.', ',') : String(x))
/** Cents as the decimal string of the API. */
export const dezimal = (c: number) => (c < 0 ? '-' : '') + `${Math.floor(Math.abs(c) / 100)}.${String(Math.abs(c) % 100).padStart(2, '0')}`
/** Tax of a net amount at a rate in percent, to the cent, half away from zero (kaufmännisch). */
export function steuerVon(netto: number, satz: string): number {
  const p = cent(satz)
  if (p === null) return 0
  // netto (cents) * rate (hundredths of a percent) / 10000, rounded half up on integers.
  const x = netto * p
  return Math.sign(x) * Math.floor((Math.abs(x) + 5000) / 10000)
}
/** Net of a gross amount at a rate in percent, to the cent. */
export function nettoVon(brutto: number, satz: string): number {
  const p = cent(satz) ?? 0
  const x = brutto * 10000
  const d = 10000 + p
  return Math.sign(x) * Math.floor((Math.abs(x) * 2 + d) / (2 * d))
}

/** An amount for reading: "1.234,56 €", or "1.234,56 USD" in another currency. */
export function geld(v: string | number | null | undefined, waehrung?: string | null): string {
  const c = typeof v === 'number' ? v : cent(v)
  if (c === null) return ''
  const s = dezimal(c)
  const [g, f] = s.replace('-', '').split('.')
  const de = lang() === 'de'
  const gruppiert = g.replace(/\B(?=(\d{3})+(?!\d))/g, de ? '.' : ',')
  return `${c < 0 ? '-' : ''}${gruppiert}${de ? ',' : '.'}${f}\u00a0${waehrung && waehrung !== 'EUR' ? waehrung : '€'}`
}
/** An amount for a field: "1234,56" in German, "1234.56" in English. */
export const eingabe = (c: number | null) => (c === null ? '' : lang() === 'de' ? dezimal(c).replace('.', ',') : dezimal(c))

/** The Kategorien valid on a day, cached per day. */
const kat = new Map<string, Promise<Kategorie[]>>()
export function kategorien(datum = heute()): Promise<Kategorie[]> {
  if (!kat.has(datum)) kat.set(datum, query('category.list', { date: datum }).then((r) => r.entries))
  return kat.get(datum)!
}

/** The original file of a page, saved under its hash. */
export async function original(seite: { hash: string; media_type: string }, name: string) {
  const ext = seite.media_type.split('/')[1]?.replace('jpeg', 'jpg') ?? 'bin'
  speichern(await datei(`/v1/files/${seite.hash}`), `${name}.${ext}`)
}
/** Opens a page in a new tab: the file route needs the app's headers, so the tab gets the fetched file. */
export async function ansehen(seite: { hash: string }) {
  const a = document.createElement('a')
  a.href = URL.createObjectURL(await datei(`/v1/files/${seite.hash}`))
  a.target = '_blank'
  a.rel = 'noopener'
  a.click()
  setTimeout(() => URL.revokeObjectURL(a.href), 60_000)
}
/** A page as a data URL for an <img>, since the instance allows no blob: images; null for a PDF. */
export async function bild(seite: { hash: string; media_type: string }): Promise<string | null> {
  if (!seite.media_type.startsWith('image/') || seite.media_type === 'image/heic') return null
  const b = await datei(`/v1/files/${seite.hash}`)
  return new Promise((ok) => {
    const r = new FileReader()
    r.onload = () => ok(r.result as string)
    r.onerror = () => ok(null)
    r.readAsDataURL(b)
  })
}

/** Opens a detail below the current place: the place (with its filters) is where it closes to. */
export const dorthin = (path: string) => href(path, { von: location.hash.slice(1) })
/** Where a sheet closes to: the place it was opened from, else its own list with its filters. */
export function zurueck(liste: string): string {
  // `von` is also the start of a report period (a date); only a path is a way back.
  if (route.query.von?.startsWith('/')) return '#' + route.query.von
  return href(liste, { ...route.query, von: undefined })
}

/** An IBAN in groups of four, as printed (DIN 5008). */
export const ibanText = (iban: string) => iban.replace(/\s/g, '').replace(/(.{4})(?=.)/g, '$1 ')
