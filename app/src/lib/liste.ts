// The list queries share one parameter schema (Listenabfrage) and one answer (Liste), so the
// table and an API caller get the same rows; the CSV export is the same query with a format.
import { query, nachBetrieb, type Schemas } from './api'
import type { ListParams, Page } from './Table.svelte'

export type ListName = 'team.liste' | 'regel.liste' | 'webhook.zustellungen' | 'ereignis.liste' | 'benachrichtigung.liste' | 'bestaetigung.liste' | 'mandant.liste' | 'api_schluessel.liste' | 'sitzung.liste' | 'eingang.liste' | 'belege.liste' | 'journal.liste' | 'bankumsatz.liste' | 'offene_posten.liste' | 'geschaeftspartner.liste' | 'produkt.liste' | 'rechnung.liste' | 'angebot.liste' | 'serie.liste' | 'mahnung.liste' | 'verlauf.liste' | 'kostenstelle.liste' | 'fixkosten.liste' | 'eingangsrechnung.liste'
type Liste<T> = { zeilen: T[]; gesamt: number; alle: number; seite: number; pro_seite: number; csv: string | null }

export function abfrage(p: Partial<ListParams>, format?: 'csv' | 'xlsx' | 'pdf'): Schemas['Listenabfrage'] {
  return {
    text: p.q,
    von: p.von,
    bis: p.bis,
    filter: p.filter && Object.keys(p.filter).length ? Object.fromEntries(Object.entries(p.filter).map(([k, v]) => [k, Array.isArray(v) ? v : [v]])) : undefined,
    sortierung: p.sort,
    seite: p.seite,
    pro_seite: p.pro,
    format,
  }
}

export async function liste<T>(name: ListName, p: Partial<ListParams>): Promise<Page<T>> {
  const r = (await query(name, abfrage(p))) as unknown as Liste<T>
  let alle = r.alle
  // In one Betrieb of several, "all" means the Betrieb's rows (asked once more when filters narrow them).
  if (nachBetrieb(name)) {
    const eng = p.q || p.von || p.bis || (p.filter && Object.keys(p.filter).length)
    alle = eng ? ((await query(name, { pro_seite: 1 })) as unknown as Liste<T>).gesamt : r.gesamt
  }
  return { rows: r.zeilen, gesamt: alle, gefiltert: r.gesamt, roh: r }
}

/** Every row of the list as the instance builds the CSV, saved as a file. */
export async function csv(name: ListName, p: ListParams, datei: string) {
  const r = (await query(name, abfrage({ ...p, seite: undefined, pro: undefined }, 'csv'))) as unknown as Liste<unknown>
  speichern(new Blob([r.csv ?? ''], { type: 'text/csv' }), datei)
}

/** Every row of the list as Excel or PDF, produced by the instance (the same file an agent gets). */
export async function datei(name: ListName, p: ListParams, format: 'xlsx' | 'pdf') {
  const r = (await query(name, abfrage({ ...p, seite: undefined, pro: undefined }, format))) as unknown as { datei?: { dateiname: string; medientyp: string; inhalt: string } | null }
  if (r.datei) speichern(new Blob([Uint8Array.from(atob(r.datei.inhalt), (c) => c.charCodeAt(0))], { type: r.datei.medientyp }), r.datei.dateiname)
}

export function speichern(blob: Blob, datei: string) {
  const a = document.createElement('a')
  a.href = URL.createObjectURL(blob)
  a.download = datei
  a.click()
  setTimeout(() => URL.revokeObjectURL(a.href), 1000)
}
