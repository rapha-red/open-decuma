// Einlieferung of Belege from the scanning view: every page is stored through the file route,
// then `beleg.einliefern` turns the pages of one Beleg into a Beleg and its Vorgang. Each Beleg
// gets a result card; a refusal (type, size) stays on its card and nothing else is sent for it.
import { command, hochladen, type Schemas, type Warnung } from './api'

/** Accepted types; the instance decides and refuses anything else with `validation`. */
export const ARTEN = 'application/pdf,image/jpeg,image/png,image/webp,image/heic,.heic'

export type Einlieferung = Schemas['EingangEingeliefert']
export type Karte = {
  id: number
  name: string
  seiten: number
  stand: 'hochladen' | 'erhalten' | 'fehler'
  error?: unknown
  ergebnis?: Einlieferung
  warnungen?: Warnung[]
  /** Set once the card was booked, with the Buchung for "Rückgängig". */
  gebucht?: string | null
}

let n = 0
export const neueKarte = (name: string, seiten: number): Karte => ({ id: ++n, name, seiten, stand: 'hochladen' })

/** Stores the pages and delivers one Beleg; the card shows each step. */
export async function liefern(k: Karte, seiten: File[]) {
  try {
    const hashes: string[] = []
    for (const f of seiten) hashes.push((await hochladen(f)).hash)
    const r = await command('beleg.einliefern', { seiten: hashes, kanal: 'app' }, { idempotencyKey: crypto.randomUUID() })
    k.ergebnis = r
    k.warnungen = r.warnungen
    k.stand = 'erhalten'
  } catch (e) {
    k.error = e
    k.stand = 'fehler'
  }
}
