// Einlieferung of Belege from the scanning view: the pages are stored through the file route,
// then one Command per Beleg refers to them. Each document gets a result card.
import type { Warnung } from './api'

/** Accepted types; the instance decides and refuses anything else with `validation`. */
export const ARTEN = 'application/pdf,image/jpeg,image/png,image/webp,image/heic,.heic'

export type Karte = {
  id: number
  name: string
  stand: 'hochladen' | 'erhalten' | 'fehler'
  error?: unknown
  vorgang_id?: string
  beleg_id?: string
  warnungen?: Warnung[]
}

let n = 0

export async function einreichen(belege: File[][], karte: (k: Karte) => void) {
  for (const seiten of belege) {
    const k: Karte = { id: ++n, name: seiten[0].name, stand: 'hochladen' }
    karte(k)
  }
}
