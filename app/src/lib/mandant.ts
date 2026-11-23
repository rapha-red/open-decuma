// How the screens group a Mandant. Presentation only: which topics and facts a kind shows.
import { pending, type Schemas } from './api'

export type MandantInfo = Schemas['MandantInfo']
export type Stand = Schemas['StammdatenAmTag']
export type Bereitschaft = {
  meldung: string
  bereit: boolean
  fehlend: { feld: string; text: string }[]
  naechster_schritt: string | null
}

/** GmbH and UG; Personengesellschaft; a natürliche Person with a Betrieb (selbstständig); without one (Privat). */
export type Gruppe = 'firma' | 'gesellschaft' | 'selbst' | 'privat'

// ponytail: a natürliche Person counts as Privat while it has no Betrieb; a field for the kind
// of a natürliche Person replaces this once the Mandant stores it.
export const gruppe = (m: Pick<MandantInfo, 'mandantenart' | 'betriebe'>): Gruppe =>
  m.mandantenart === 'juristische_person' ? 'firma' : m.mandantenart === 'personengesellschaft' ? 'gesellschaft' : m.betriebe.length ? 'selbst' : 'privat'

export type Thema = 'ust' | 'wirtschaftsjahr' | 'firma' | 'register' | 'personen' | 'betriebe'

export const THEMEN: Record<Gruppe, Thema[]> = {
  firma: ['ust', 'wirtschaftsjahr', 'firma', 'register'],
  gesellschaft: ['ust', 'wirtschaftsjahr', 'firma', 'register'],
  selbst: ['ust', 'personen', 'betriebe'],
  privat: ['personen', 'betriebe'],
}

/** The sheet in which a master datum is entered. */
export function themaVon(feld: string, g: Gruppe): Thema {
  if (['voranmeldungszeitraum', 'besteuerungsart', 'kleinunternehmer'].includes(feld)) return 'ust'
  if (feld.startsWith('wirtschaftsjahr')) return 'wirtschaftsjahr'
  if (feld.startsWith('register')) return 'register'
  if (feld === 'betriebe') return 'betriebe'
  return g === 'privat' || g === 'selbst' ? 'personen' : 'firma'
}

const iso = (d: Date) => `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, '0')}-${String(d.getDate()).padStart(2, '0')}`
export const heute = () => iso(new Date())
export const vortag = (tag: string) => {
  const d = new Date(tag + 'T12:00:00')
  d.setDate(d.getDate() - 1)
  return iso(d)
}

/** Per filing what is missing in the master data, and the one next step. */
// TEMPORARY catch until mandant.bereitschaft exists on the instance.
export const bereitschaft = (): Promise<Bereitschaft[]> => pending('queries', 'mandant.bereitschaft').catch(() => [])
