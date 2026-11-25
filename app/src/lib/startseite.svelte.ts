// State the Startseite tabs share: the Bestätigungen of the Regeln (they sit in "Zu erledigen"
// grouped by Regel and wording, so the tab count equals the rows) and files dropped on the field
// of the Startseite, which the scanning view takes over.
import { query, type Schemas } from './api'
import { zaehler } from './app.svelte'

export type Bestaetigung = Schemas['Bestaetigung']
export type Gruppe = { schluessel: string; regel_id: string; regel_name: string; satz: string; command: string; liste: Bestaetigung[] }

export const bestaetigungen = $state<{ liste: Bestaetigung[]; geladen: boolean }>({ liste: [], geladen: false })

export async function bestaetigungenLaden() {
  const r = await query('bestaetigung.liste', { filter: { zustand: ['offen'] }, pro_seite: 100 })
  bestaetigungen.liste = r.zeilen
  bestaetigungen.geladen = true
}

/** One group per Regel and wording: twelve identical questions are one row with a count. */
export function gruppiert(liste: Bestaetigung[]): Gruppe[] {
  const m = new Map<string, Gruppe>()
  for (const b of liste) {
    const k = `${b.regel_id}|${b.command}|${b.satz}`
    const g = m.get(k) ?? { schluessel: k, regel_id: b.regel_id, regel_name: b.regel_name, satz: b.satz, command: b.command, liste: [] }
    g.liste.push(b)
    m.set(k, g)
  }
  return [...m.values()]
}

/** What the tab "Zu erledigen" counts: open Vorgänge plus the groups of Bestätigungen. */
export const offenGesamt = () => zaehler.erledigen + gruppiert(bestaetigungen.liste).length

/** Files dropped on the command field; the scanning view takes them over once. */
export const ablage: { dateien: File[] } = { dateien: [] }

/** The instance names its objects by their own routes; these are the screens of the app. */
export const sucheZiel = (h: string) => h.replace(/^#\/journal\//, '#/auswertungen/journal/').replace(/^#\/belege\/(?!alle\/|ohne-buchung\/)/, '#/belege/alle/')
