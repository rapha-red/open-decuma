// Einlieferung of Belege from the scanning view: every page is stored through the file route,
// then `beleg.deliver` turns the pages of one Beleg into a Beleg and its Vorgang. Each Beleg
// gets a result card; a refusal (type, size) stays on its card and nothing else is sent for it.
// A picture below the quality limits (ADR 0053) is not delivered: its card says "Bitte neu
// aufnehmen" with why, and offers to store it unread.
import { command, hochladen, type Schemas, type Warnung } from './api'
import { t } from './i18n.svelte'

/** Accepted types; the instance decides and refuses anything else with `validation`. */
export const ARTEN = 'application/pdf,image/jpeg,image/png,image/webp,image/heic,.heic'

export type Einlieferung = Schemas['EingangEingeliefert']
export type Karte = {
  id: number
  name: string
  seiten: number
  stand: 'hochladen' | 'erhalten' | 'fehler' | 'neu_aufnehmen'
  error?: unknown
  /** Why the pictures are below the quality limits, one sentence. */
  grund?: string
  /** The stored pages, kept while the card waits for "Trotzdem ablegen". */
  hashes?: string[]
  verworfen?: boolean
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
    let grund: string | undefined
    for (const [i, f] of seiten.entries()) {
      const a = await hochladen(f)
      hashes.push(a.hash)
      if (!grund && a.quality && !a.quality.accepted) grund = seiten.length > 1 ? t('k3.seite', { n: i + 1, grund: a.quality.reason ?? '' }) : (a.quality.reason ?? '')
    }
    if (grund) {
      k.grund = grund
      k.hashes = hashes
      k.stand = 'neu_aufnehmen'
      return
    }
    await einliefern(k, hashes, false)
  } catch (e) {
    k.error = e
    k.stand = 'fehler'
  }
}

async function einliefern(k: Karte, hashes: string[], skip: boolean) {
  const r = await command('beleg.deliver', { pages: hashes, channel: 'app', skip_quality_check: skip || undefined }, { idempotencyKey: crypto.randomUUID() })
  k.ergebnis = r
  k.warnungen = r.warnings
  k.stand = 'erhalten'
}

/** "Trotzdem ablegen": the pictures below the limits become a Beleg unread, typed by hand. */
export async function trotzdem(k: Karte) {
  try {
    await einliefern(k, k.hashes ?? [], true)
  } catch (e) {
    k.error = e
    k.stand = 'fehler'
  }
}
