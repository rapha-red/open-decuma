// What the Books 2 screens share: the shapes of Bankumsatz, Abgleich and Offener Posten as the
// list queries answer them (the generated types name only the generic Liste).
import type { Schemas } from './api'

export type Bankkonto = Schemas['Bankkonto']
export type Bankprofil = Schemas['Bankprofil']
export type Profil = Schemas['Profil']
export type Abgleich = Schemas['Abgleich']
export type Kandidat = Schemas['Kandidat']
export type Posten = Schemas['OffenerPosten']
export type Umsatzzeile = Schemas['Bankumsatz'] & { zustand: string; zugeordnet: string; passt: boolean; vorgang_id: string | null }
export type Umsatzsummen = { summe_eingang: string; summe_ausgang: string; summe_offen: string }
export type Postensummen = { summe_forderungen: string; summe_verbindlichkeiten: string; altersklassen: { klasse: string; anzahl: number; summe: string }[] }

export const UMSATZ_ZUSTAENDE = ['offen', 'zugeordnet', 'rueckfrage'] as const
export const ALTERSKLASSEN = ['bis_30', '31_60', '61_90', 'ueber_90'] as const
