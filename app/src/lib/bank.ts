// What the Books 2 screens share: the shapes of Bankumsatz, Abgleich and Offener Posten as the
// list queries answer them (the generated types name only the generic Liste).
import type { Schemas } from './api'

export type Bankkonto = Schemas['Bankkonto']
export type Bankprofil = Schemas['Bankprofil']
export type Profil = Schemas['Profil']
export type Abgleich = Schemas['Abgleich']
export type Kandidat = Schemas['Kandidat']
export type Posten = Schemas['OffenerPosten']
export type Umsatzzeile = Schemas['Bankumsatz'] & { state: string; assigned: string; matches: boolean; case_id: string | null }
export type Umsatzsummen = { total_incoming: string; total_outgoing: string; total_open: string }
export type Postensummen = { summe_forderungen: string; summe_verbindlichkeiten: string; altersklassen: { klasse: string; count: number; total: string }[] }

export const UMSATZ_ZUSTAENDE = ['offen', 'zugeordnet', 'rueckfrage'] as const
export const ALTERSKLASSEN = ['bis_30', '31_60', '61_90', 'ueber_90'] as const
