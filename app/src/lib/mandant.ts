// How the screens group a Mandant. Presentation only: which topics and facts a kind shows.
import { query, type Schemas } from './api'
import type { Key } from './strings'

export type MandantInfo = Schemas['MandantInfo']
export type Stand = Schemas['StammdatenAmTag']
export type Bereitschaft = Schemas['Bereitschaft']

/** GmbH and UG; Personengesellschaft; a natürliche Person with a Betrieb (selbstständig); without one (Privat). */
export type Gruppe = 'firma' | 'gesellschaft' | 'selbst' | 'privat'

// A natürliche Person is Privat when it is a household (it keeps the private shell with a Betrieb,
// as in the prototype); without the stated kind (older Mandanten), while it has no Betrieb.
export const gruppe = (m: Pick<MandantInfo, 'mandantenart' | 'betriebe' | 'haushalt'>): Gruppe =>
  m.mandantenart === 'juristische_person' ? 'firma' : m.mandantenart === 'personengesellschaft' ? 'gesellschaft' : (m.haushalt ?? !m.betriebe.length) ? 'privat' : 'selbst'

export type Thema = 'rechtsform' | 'ust' | 'wirtschaftsjahr' | 'firma' | 'register' | 'personen' | 'betriebe' | 'gesellschafter'
export type Rechtsform = NonNullable<MandantInfo['rechtsform']>

/** The Rechtsformen that can be chosen (D-154) by Mandantenart: juristische Person, Personengesellschaft. */
export const FORMEN: Record<'firma' | 'gesellschaft', Rechtsform[]> = {
  firma: ['gmbh', 'ug'],
  gesellschaft: ['gbr', 'partg'],
}

/** Why the Gewinnermittlung is what it is, per Rechtsform; a natürliche Person has none (strings/rechtsform.ts). */
export const gewinnWarum = (rf: Rechtsform | null | undefined): Key =>
  !rf ? 'gewinn.warum.person' : rf === 'gmbh' || rf === 'ug' ? 'gewinn.warum.kapital' : rf === 'ohg' || rf === 'kg' || rf === 'gmbh_co_kg' ? 'gewinn.warum.handel' : rf === 'gbr' ? 'gewinn.warum.gbr' : rf === 'partg' || rf === 'partg_mbb' ? 'gewinn.warum.partg' : rf === 'ag' || rf === 'eg' || rf === 'ev' ? `gewinn.warum.${rf}` : 'gewinn.warum.allgemein'

export const THEMEN: Record<Gruppe, Thema[]> = {
  firma: ['rechtsform', 'ust', 'wirtschaftsjahr', 'firma', 'register'],
  gesellschaft: ['rechtsform', 'ust', 'wirtschaftsjahr', 'firma', 'register', 'gesellschafter'],
  selbst: ['ust', 'personen', 'betriebe'],
  privat: ['personen', 'betriebe'],
}

/** The topics of a Mandant. A household with a Betrieb is an Unternehmer and answers the
 * Umsatzsteuer questions too: they are the Person's, over all its Betriebe (§ 2 Abs. 1 UStG; kb
 * legal/unternehmer-mehrere-betriebe.md). */
export const themen = (m: Pick<MandantInfo, 'mandantenart' | 'betriebe' | 'haushalt'>): Thema[] => {
  const g = gruppe(m)
  return g === 'privat' && m.betriebe.length ? ['ust', ...THEMEN.privat] : THEMEN[g]
}

/** The sheet in which a master datum is entered. */
export function themaVon(feld: string, g: Gruppe): Thema {
  if (['voranmeldungszeitraum', 'besteuerungsart', 'kleinunternehmer'].includes(feld)) return 'ust'
  if (feld.startsWith('wirtschaftsjahr')) return 'wirtschaftsjahr'
  if (feld.startsWith('register')) return 'register'
  if (feld === 'betriebe') return 'betriebe'
  if (feld === 'rechtsform') return 'rechtsform'
  return g === 'privat' || g === 'selbst' ? 'personen' : 'firma'
}

const iso = (d: Date) => `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, '0')}-${String(d.getDate()).padStart(2, '0')}`
/** Today of the instance (as ctx.heute: its clock in the installation's time zone), read with the
 * session; the browser's day serves only before that. ponytail: read once per sign-in or reload, a
 * tab left open past midnight keeps yesterday until then. */
let instanzHeute: string | null = null
export const heute = () => instanzHeute ?? iso(new Date())
export async function heuteLaden() {
  const h: { today?: string } = await fetch('/health').then((r) => r.json(), () => ({}))
  if (h.today) instanzHeute = h.today
}
/** Per filing what is missing in the master data, and the one next step. */
export const bereitschaft = (): Promise<Bereitschaft[]> => query('mandant.readiness', {})
