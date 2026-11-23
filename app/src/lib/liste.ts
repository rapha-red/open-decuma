// The list queries share one parameter schema (Listenabfrage) and one answer (Liste), so the
// table and an API caller get the same rows; the CSV export is the same query with a format.
import { pending } from './api'
import type { ListParams, Page } from './Table.svelte'

export type ListName = 'mandant.liste' | 'api_schluessel.liste' | 'sitzung.liste'
type Liste<T> = { zeilen: T[]; gesamt: number; alle: number; seite: number; pro_seite: number; csv: string | null }

export function abfrage(p: Partial<ListParams>, format?: 'csv') {
  return {
    text: p.q,
    von: p.von,
    bis: p.bis,
    filter: p.filter && Object.keys(p.filter).length ? Object.fromEntries(Object.entries(p.filter).map(([k, v]) => [k, [v]])) : undefined,
    sortierung: p.sort,
    seite: p.seite,
    pro_seite: p.pro,
    format,
  }
}

export async function liste<T>(name: ListName, p: Partial<ListParams>): Promise<Page<T>> {
  // TEMPORARY until the list queries take the shared parameters: the plain array, unfiltered.
  const alt = await pending('queries', name, {}).catch(() => null)
  if (Array.isArray(alt)) return { rows: alt, gesamt: alt.length, gefiltert: alt.length }
  const r: Liste<T> = await pending('queries', name, abfrage(p))
  return { rows: r.zeilen, gesamt: r.alle, gefiltert: r.gesamt }
}

/** Every row of the list as the instance builds the CSV, saved as a file. */
export async function csv(name: ListName, p: ListParams, datei: string) {
  const r: Liste<unknown> = await pending('queries', name, abfrage({ ...p, seite: undefined, pro: undefined }, 'csv'))
  speichern(new Blob([r.csv ?? ''], { type: 'text/csv' }), datei)
}

export function speichern(blob: Blob, datei: string) {
  const a = document.createElement('a')
  a.href = URL.createObjectURL(blob)
  a.download = datei
  a.click()
  setTimeout(() => URL.revokeObjectURL(a.href), 1000)
}
